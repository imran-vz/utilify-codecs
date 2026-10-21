//! The incremental `Encoder` / `Decoder` and the `std::io` adapters agree
//! with the one-shot functions for every way of splitting the input.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use std::io::{self, Read, Write};

use proptest::prelude::*;
use utilify_quoted_printable::{
    DecodeOptions, Decoder, DecoderReader, EncodeOptions, Encoder, EncoderWriter, Error, ErrorKind,
    LineEnding, Mode, decode_with, encode_with,
};

fn encode_chunked(input: &[u8], options: &EncodeOptions, sizes: &[usize]) -> String {
    let mut encoder = Encoder::new(*options);
    let mut out = String::new();
    let mut rest = input;
    let mut sizes = sizes.iter().cycle();
    while !rest.is_empty() {
        let n = sizes.next().copied().unwrap_or(1).clamp(1, rest.len());
        encoder.encode_chunk(&rest[..n], &mut out);
        rest = &rest[n..];
    }
    encoder.finish(&mut out);
    out
}

fn decode_chunked(
    input: &[u8],
    options: &DecodeOptions,
    sizes: &[usize],
) -> Result<Vec<u8>, Error> {
    let mut decoder = Decoder::new(*options);
    let mut out = Vec::new();
    let mut rest = input;
    let mut sizes = sizes.iter().cycle();
    while !rest.is_empty() {
        let n = sizes.next().copied().unwrap_or(1).clamp(1, rest.len());
        decoder.decode_chunk(&rest[..n], &mut out)?;
        rest = &rest[n..];
    }
    decoder.finish(&mut out)?;
    Ok(out)
}

const DECODE_OPTIONS: [DecodeOptions; 4] = [
    DecodeOptions::STRICT,
    DecodeOptions::LENIENT,
    DecodeOptions::STRICT.line_ending(LineEnding::Lf),
    DecodeOptions::LENIENT.max_whitespace_segments(2),
];

/// Tricky inputs: escapes, soft breaks with padding, CR/LF split points.
const SAMPLES: &[&[u8]] = &[
    b"caf=E9 =3D=\r\n 3",
    b"a = \t\r\nb",
    b"a  \t\r\nb \t",
    b"ab=",
    b"ab= ",
    b"ab=4",
    b"==41",
    b"a==\r\nb",
    b"a== x",
    b"=4 \r\n",
    b"=4=\r\n",
    b"a\r\r\n",
    b"a \r b\r",
    b"a\nb=\nc\rd",
    b"x=3d=Ab",
    b"50% =off",
    b"= =",
    b"=\t=\r\n",
];

#[test]
fn every_split_point_matches() {
    for &sample in SAMPLES {
        for options in &DECODE_OPTIONS {
            let whole = decode_with(sample, options);
            for split in 0..=sample.len() {
                let mut decoder = Decoder::new(*options);
                let mut out = Vec::new();
                let result = decoder
                    .decode_chunk(&sample[..split], &mut out)
                    .and_then(|()| decoder.decode_chunk(&sample[split..], &mut out))
                    .and_then(|()| decoder.finish(&mut out))
                    .map(|()| out);
                assert_eq!(result, whole, "{sample:?} split at {split}, {options:?}");
            }
            assert_eq!(decode_chunked(sample, options, &[1]), whole);
        }
        for options in [
            EncodeOptions::RFC2045,
            EncodeOptions::RFC2045.mode(Mode::Binary).line_length(6),
        ] {
            let whole = encode_with(sample, &options);
            for split in 0..=sample.len() {
                let mut encoder = Encoder::new(options);
                let mut out = String::new();
                encoder.encode_chunk(&sample[..split], &mut out);
                encoder.encode_chunk(&sample[split..], &mut out);
                encoder.finish(&mut out);
                assert_eq!(out, whole, "{sample:?} split at {split}");
            }
        }
    }
}

#[test]
fn errors_carry_stream_positions() {
    let mut decoder = Decoder::new(DecodeOptions::STRICT);
    let mut out = Vec::new();
    decoder.decode_chunk(b"good line\r\n", &mut out).unwrap();
    assert_eq!(decoder.position(), 11);
    let error = decoder.decode_chunk(b"bad =zz", &mut out).unwrap_err();
    assert_eq!(error, Error::InvalidEscape { position: 15 });
    assert_eq!(error.kind(), ErrorKind::InvalidEscape);
    assert_eq!(error.position(), 15);
    // The failed call left `out` as it was.
    assert_eq!(out, b"good line\r\n");
    // Sticky.
    assert_eq!(decoder.decode_chunk(b"ok", &mut out), Err(error));
    assert_eq!(decoder.finish(&mut out), Err(error));
}

#[test]
fn decoder_and_encoder_reset_after_finish() {
    let mut decoder = Decoder::default();
    let mut out = Vec::new();
    decoder.decode_chunk(b"a=", &mut out).unwrap();
    decoder.decode_chunk(b"\r\n", &mut out).unwrap();
    decoder.finish(&mut out).unwrap();
    assert_eq!(decoder.position(), 0);
    decoder.decode_chunk(b"=zz", &mut out).unwrap_err();
    let mut encoder = Encoder::default();
    let mut text = String::new();
    encoder.encode_chunk(b"a ", &mut text);
    encoder.finish(&mut text);
    encoder.encode_chunk(b"b", &mut text);
    encoder.finish(&mut text);
    assert_eq!(text, "a=20b");
}

/// A writer that accepts at most `max` bytes per call and is interrupted
/// every other call.
struct Trickle {
    data: Vec<u8>,
    max: usize,
    calls: usize,
}

impl Write for Trickle {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls % 2 == 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(self.max);
        self.data.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A reader that returns at most `max` bytes per call.
struct Drip<'a> {
    data: &'a [u8],
    max: usize,
}

impl Read for Drip<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.max).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn sample_text(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| match i % 97 {
            0 => b'\n',
            1 => b'\r',
            2 => b' ',
            n => (n as u8).wrapping_mul(37),
        })
        .collect()
}

#[test]
fn encoder_writer_matches_slice_encoder() {
    let input = sample_text(50_000);
    for options in [
        EncodeOptions::RFC2045,
        EncodeOptions::RFC2045.mode(Mode::Binary),
        EncodeOptions::RFC2045
            .line_ending(LineEnding::Lf)
            .line_length(20),
    ] {
        let mut writer = EncoderWriter::with_options(
            Trickle {
                data: Vec::new(),
                max: 7,
                calls: 0,
            },
            options,
        );
        for chunk in input.chunks(333) {
            let mut chunk = chunk;
            while !chunk.is_empty() {
                match writer.write(chunk) {
                    Ok(n) => chunk = &chunk[n..],
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => panic!("{e}"),
                }
            }
        }
        loop {
            match writer.finish() {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => panic!("{e}"),
            }
        }
        assert!(writer.write(b"x").is_err(), "write after finish");
        assert_eq!(writer.options(), &options);
        let written = writer.into_inner().data;
        assert_eq!(written, encode_with(&input, &options).as_bytes());
    }
}

#[test]
fn decoder_reader_matches_slice_decoder() {
    let input = sample_text(50_000);
    let encoded = encode_with(&input, &EncodeOptions::RFC2045);
    for options in DECODE_OPTIONS {
        let mut reader = DecoderReader::with_options(
            Drip {
                data: encoded.as_bytes(),
                max: 5,
            },
            options,
        );
        let mut decoded = Vec::new();
        let mut buf = [0u8; 3];
        loop {
            let n = reader.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            decoded.extend_from_slice(&buf[..n]);
        }
        assert_eq!(decoded, decode_with(encoded.as_bytes(), &options).unwrap());
        assert_eq!(reader.read(&mut buf).unwrap(), 0, "stays at end");
    }
}

#[test]
fn decoder_reader_reports_errors_after_partial_output() {
    let mut reader = DecoderReader::new(&b"ok\r\nthen =zz more"[..]);
    let mut decoded = Vec::new();
    let error = reader.read_to_end(&mut decoded).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(decoded, b"ok\r\nthen ");
    let inner = error.get_ref().and_then(|e| e.downcast_ref::<Error>());
    assert_eq!(inner, Some(&Error::InvalidEscape { position: 9 }));
    // Stays failed.
    assert!(reader.read(&mut [0; 4]).is_err());
}

#[test]
fn io_errors_pass_through() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("disk on fire"))
        }
    }
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("disk on fire"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let error = DecoderReader::new(Broken).read(&mut [0; 4]).unwrap_err();
    assert_eq!(error.to_string(), "disk on fire");
    let mut writer = EncoderWriter::new(Broken);
    writer.write_all(b"abc").unwrap(); // buffered
    let error = writer.finish().unwrap_err();
    assert_eq!(error.to_string(), "disk on fire");
    struct Zero;
    impl Write for Zero {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = EncoderWriter::new(Zero);
    writer.write_all(b"ab").unwrap();
    assert_eq!(
        writer.finish().unwrap_err().kind(),
        io::ErrorKind::WriteZero
    );
}

/// White space is held run-length encoded, so long padding keeps its
/// meaning in both modes; only a run alternating SPACE/TAB more often than
/// the limit fails, explicitly.
#[test]
fn white_space_runs() {
    let mut input = b"text".to_vec();
    input.extend(std::iter::repeat_n(b' ', 1_000_000));
    input.extend_from_slice(b"\r\nnext");
    assert_eq!(
        decode_with(&input, &DecodeOptions::STRICT).unwrap(),
        b"text\r\nnext"
    );
    assert_eq!(
        decode_with(&input, &DecodeOptions::LENIENT).unwrap(),
        b"text\r\nnext"
    );
    // Review case: a soft break followed by 1,025 spaces of padding.
    let mut padded = b"a=".to_vec();
    padded.extend(std::iter::repeat_n(b' ', 1025));
    padded.extend_from_slice(b"\r\nb");
    for options in [DecodeOptions::STRICT, DecodeOptions::LENIENT] {
        assert_eq!(decode_with(&padded, &options).unwrap(), b"ab");
    }
    // White space that is data is never lost, whatever its length.
    let mut data = b"a".to_vec();
    data.extend(std::iter::repeat_n(b'\t', 5000));
    data.extend_from_slice(b"  b");
    assert_eq!(decode_with(&data, &DecodeOptions::LENIENT).unwrap(), data);
    // Alternation beyond the limit: an explicit error, in both chunkings.
    let options = DecodeOptions::LENIENT.max_whitespace_segments(3);
    assert_eq!(decode_with(b"a \t \r\n", &options).unwrap(), b"a\r\n");
    assert_eq!(
        decode_with(b"a \t \tb", &options),
        Err(Error::WhitespaceLimit {
            position: 4,
            limit: 3
        })
    );
    assert_eq!(
        decode_chunked(b"a \t \tb", &options, &[1]),
        Err(Error::WhitespaceLimit {
            position: 4,
            limit: 3
        })
    );
    assert_eq!(
        DecodeOptions::LENIENT
            .max_whitespace_segments(0)
            .get_max_whitespace_segments(),
        1
    );
    // Strict ignores the limit (it stores at most 76 octets' worth).
    assert_eq!(
        decode_with(
            &b" \t".repeat(50),
            &DecodeOptions::STRICT.max_whitespace_segments(1)
        )
        .unwrap(),
        b""
    );
    // A run past column 76 followed by data is an overlong line.
    let mut long = b"a".to_vec();
    long.extend(std::iter::repeat_n(b'\t', 100));
    long.push(b'b');
    assert_eq!(
        decode_with(&long, &DecodeOptions::STRICT),
        Err(Error::LineTooLong {
            position: 0,
            length: 102
        })
    );
}

/// On error, the caller's buffer is left as it was.
#[test]
fn errors_leave_buffers_unchanged() {
    use utilify_quoted_printable::{Strictness, decode_into, decode_q_into};
    let mut out = b"keep".to_vec();
    assert!(decode_into(b"lots of data =zz", &DecodeOptions::STRICT, &mut out).is_err());
    assert_eq!(out, b"keep");
    assert!(decode_q_into(b"abc=zz", Strictness::Strict, &mut out).is_err());
    assert_eq!(out, b"keep");
    let mut decoder = Decoder::new(DecodeOptions::STRICT);
    decoder.decode_chunk(b"ok ", &mut out).unwrap();
    assert!(decoder.decode_chunk(b"more =zz", &mut out).is_err());
    assert_eq!(out, b"keepok"); // the space may still be padding
    let mut decoder = Decoder::new(DecodeOptions::STRICT);
    decoder.decode_chunk(b"x=4", &mut out).unwrap();
    assert_eq!(out, b"keepokx");
    assert!(decoder.finish(&mut out).is_err());
    assert_eq!(out, b"keepokx");
}

/// A writer whose writes fail until it is "repaired".
struct Flaky {
    data: Vec<u8>,
    broken: bool,
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.broken {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
        }
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A failed `write` accepts nothing; a failed `finish` (an error of the
/// wrapped writer) can be retried and then writes everything.
#[test]
fn writer_contracts() {
    let mut writer = EncoderWriter::new(Flaky {
        data: Vec::new(),
        broken: false,
    });
    assert_eq!(writer.write(b"abc").unwrap(), 3); // encoded, pending
    writer.get_mut().broken = true;
    assert!(writer.write(b"def").is_err()); // nothing accepted
    writer.get_mut().broken = false;
    assert_eq!(writer.write(b"def ").unwrap(), 4);
    writer.get_mut().broken = true;
    assert_eq!(
        writer.finish().unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(
        writer.finish().unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    writer.get_mut().broken = false;
    writer.finish().unwrap();
    writer.finish().unwrap();
    assert_eq!(writer.get_ref().data, b"abcdef=20");
}

/// A long run of white space that turns out to be data is handed out in
/// bounded pieces, never expanded into one buffer.
#[test]
fn reader_releases_long_runs_in_pieces() {
    let mut input = vec![b' '; 4 << 20];
    input.push(b'x');
    let mut reader = DecoderReader::with_options(&input[..], DecodeOptions::LENIENT);
    let mut total = 0;
    let mut buf = [0u8; 1000];
    loop {
        let n = reader.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        total += n;
    }
    assert_eq!(total, input.len());
}

fn qp_bytes() -> impl Strategy<Value = Vec<u8>> {
    let byte = prop_oneof![
        3 => any::<u8>(),
        6 => prop::sample::select(b"aZ09 \t\r\n=._?\"!,Ff".to_vec()),
    ];
    prop::collection::vec(byte, 0..300)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn chunked_decode_matches(
        input in qp_bytes(),
        sizes in prop::collection::vec(1usize..20, 1..8),
        lenient in any::<bool>(),
        ws in 0usize..6,
    ) {
        let options = if lenient {
            DecodeOptions::LENIENT.max_whitespace_segments(ws)
        } else {
            DecodeOptions::STRICT
        };
        prop_assert_eq!(
            decode_chunked(&input, &options, &sizes),
            decode_with(&input, &options)
        );
    }

    #[test]
    fn chunked_encode_matches(
        input in qp_bytes(),
        sizes in prop::collection::vec(1usize..20, 1..8),
        binary in any::<bool>(),
        len in 4usize..90,
    ) {
        let mode = if binary { Mode::Binary } else { Mode::Text };
        let options = EncodeOptions::RFC2045.mode(mode).line_length(len);
        prop_assert_eq!(
            encode_chunked(&input, &options, &sizes),
            encode_with(&input, &options)
        );
    }

    /// The streaming decoder never holds more than its limits.
    #[test]
    fn decoder_reader_round_trip(input in qp_bytes()) {
        let encoded = encode_with(&input, &EncodeOptions::RFC2045.mode(Mode::Binary));
        let mut decoded = Vec::new();
        DecoderReader::new(encoded.as_bytes()).read_to_end(&mut decoded).unwrap();
        prop_assert_eq!(decoded, input);
    }
}
