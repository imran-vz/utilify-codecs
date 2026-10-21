//! `EncoderWriter` / `DecoderReader` agree with the slice APIs.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::io::{Read, Write};

use common::{BAD_INPUTS, Chunked, ChunkedSink, PRESETS, Repeat, sample};
use utilify_base85::{DecoderReader, EncoderWriter, Error, ErrorKind, Options};

fn encode_stream(
    opts: Options,
    data: &[u8],
    write_chunk: usize,
    sink_chunk: usize,
) -> std::io::Result<Vec<u8>> {
    let mut w = EncoderWriter::new(ChunkedSink::new(sink_chunk), opts).unwrap();
    for c in data.chunks(write_chunk.max(1)) {
        w.write_all(c)?;
    }
    w.flush()?;
    Ok(w.finish()?.data)
}

fn decode_stream(
    opts: Options,
    text: &[u8],
    in_chunk: usize,
    buf: usize,
) -> Result<Vec<u8>, Error> {
    let mut r = DecoderReader::new(Chunked::new(text, in_chunk), opts)?;
    let mut out = Vec::new();
    let mut b = vec![0u8; buf];
    loop {
        match r.read(&mut b) {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend_from_slice(&b[..n]),
            Err(e) => return Err(Error::try_from(e).unwrap()),
        }
    }
}

#[test]
fn encoder_matches_slices() {
    for opts in PRESETS {
        for n in [0, 1, 3, 4, 5, 17, 100, 4099] {
            let data = sample(n);
            let expected = opts.encode(&data);
            for (wc, sc) in [(1, 1), (3, 2), (7, 1000), (5000, 5000)] {
                match &expected {
                    Ok(s) => assert_eq!(encode_stream(opts, &data, wc, sc).unwrap(), s.as_bytes()),
                    Err(e) => {
                        let err = encode_stream(opts, &data, wc, sc).unwrap_err();
                        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
                        assert_eq!(Error::try_from(err).unwrap(), *e);
                    }
                }
            }
        }
    }
}

#[test]
fn decoder_matches_slices() {
    for opts in PRESETS {
        for n in [0, 1, 3, 4, 5, 17, 100, 5000] {
            let data = sample(n);
            let Ok(text) = opts.encode(&data) else {
                continue;
            };
            for (ic, bs) in [(1, 1), (2, 3), (7, 5), (4096, 4096), (10_000, 1)] {
                assert_eq!(decode_stream(opts, text.as_bytes(), ic, bs).unwrap(), data);
            }
        }
        for bad in BAD_INPUTS {
            let expected = opts.decode(bad);
            for (ic, bs) in [(1, 1), (3, 2), (100, 100)] {
                assert_eq!(
                    decode_stream(opts, bad, ic, bs),
                    expected,
                    "{opts:?} {bad:?}"
                );
            }
        }
    }
}

#[test]
fn decoder_error_is_sticky_and_io_kind() {
    let mut r = DecoderReader::new(&b"!!!!!v"[..], Options::ASCII85_BARE).unwrap();
    let mut buf = [0u8; 16];
    assert_eq!(r.read(&mut buf).unwrap(), 4);
    let e = r.read(&mut buf).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    let e2 = r.read(&mut buf).unwrap_err();
    assert_eq!(Error::try_from(e).unwrap(), Error::try_from(e2).unwrap());
    let mut v = Vec::new();
    assert!(r.read_to_end(&mut v).is_err());
}

/// Bounded memory: a stream of `z`s expands 4x into the caller's buffer
/// without buffering the output.
#[test]
fn zero_shorthand_stream_is_bounded() {
    let n = 1 << 20;
    let mut r = DecoderReader::new(
        Repeat {
            byte: b'z',
            left: n,
        },
        Options::ASCII85_BARE,
    )
    .unwrap();
    let mut buf = [0u8; 7];
    let mut total = 0usize;
    loop {
        let k = r.read(&mut buf).unwrap();
        if k == 0 {
            break;
        }
        assert!(buf[..k].iter().all(|&b| b == 0));
        total += k;
    }
    assert_eq!(total, 4 * n);
}

#[test]
fn drop_finishes_best_effort() {
    let mut out = Vec::new();
    {
        let mut w = EncoderWriter::new(&mut out, Options::ADOBE).unwrap();
        w.write_all(b"Hello").unwrap();
    }
    assert_eq!(out, b"<~87cURDZ~>");
    let mut out = Vec::new();
    {
        let mut w = EncoderWriter::new(&mut out, Options::Z85).unwrap();
        w.write_all(b"abc").unwrap();
        assert!(w.get_ref().is_some());
        assert!(w.get_mut().is_some());
    }
    // The strict length error is ignored on drop; nothing was complete.
    assert_eq!(out, b"");
}

#[test]
fn invalid_options_rejected_up_front() {
    let bad = Options::ASCII85_BARE.zero_group(Some(b'a'));
    assert_eq!(
        EncoderWriter::new(Vec::new(), bad).unwrap_err().kind(),
        ErrorKind::ShorthandInAlphabet { byte: b'a' }
    );
    assert!(DecoderReader::new(&b""[..], bad).is_err());
}

#[test]
fn reader_accessors() {
    let data = b"z";
    let mut r = DecoderReader::new(&data[..], Options::ASCII85_BARE).unwrap();
    assert_eq!(r.get_ref().len(), 1);
    let _ = r.get_mut();
    let mut out = Vec::new();
    r.read_to_end(&mut out).unwrap();
    assert_eq!(out, [0; 4]);
    assert!(r.into_inner().is_empty());
}

/// Streams run in constant stack on a 512 KiB thread.
#[test]
fn streams_on_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let data = sample(1 << 20);
            let text = encode_stream(Options::BTOA.line_width(76), &data, 8191, 4096).unwrap();
            assert_eq!(
                decode_stream(Options::BTOA, &text, 4096, 8192).unwrap(),
                data
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

/// A failed finalisation keeps failing with the same error.
#[test]
fn finish_error_is_terminal() {
    let mut w = EncoderWriter::new(Vec::new(), Options::Z85).unwrap();
    w.write_all(b"abc").unwrap();
    let e1 = Error::try_from(w.try_finish().unwrap_err()).unwrap();
    let e2 = Error::try_from(w.try_finish().unwrap_err()).unwrap();
    assert_eq!(e1, e2);
    assert_eq!(e1.kind(), ErrorKind::InvalidInputLength { len: 3 });
    assert!(w.write(b"d").is_err());
    let e3 = Error::try_from(w.finish().unwrap_err()).unwrap();
    assert_eq!(e3, e1);
    let mut w = EncoderWriter::new(Vec::new(), Options::ADOBE).unwrap();
    w.write_all(b"Hello").unwrap();
    w.try_finish().unwrap();
    w.try_finish().unwrap();
    assert_eq!(w.finish().unwrap(), b"<~87cURDZ~>");
}
