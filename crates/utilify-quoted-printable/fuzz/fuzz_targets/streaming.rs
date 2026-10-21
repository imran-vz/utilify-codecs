//! The incremental encoder/decoder and the `std::io` adapters agree with
//! the slice functions for arbitrary chunkings. The first bytes pick the
//! options and the chunk sizes.
#![no_main]

use std::io::{Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_quoted_printable::{
    DecodeOptions, Decoder, DecoderReader, EncodeOptions, Encoder, EncoderWriter, LineEnding, Mode,
    decode_with, encode_with,
};

fuzz_target!(|data: &[u8]| {
    let [a, b, c, data @ ..] = data else {
        return;
    };
    let sizes = [
        usize::from(a % 7) + 1,
        usize::from(b % 13) + 1,
        usize::from(c % 3) + 1,
    ];
    let decode_options = match a % 4 {
        0 => DecodeOptions::STRICT,
        1 => DecodeOptions::LENIENT,
        2 => DecodeOptions::STRICT.line_ending(LineEnding::Lf),
        _ => DecodeOptions::LENIENT.max_whitespace_segments(usize::from(b % 5)),
    };
    let encode_options = EncodeOptions::RFC2045
        .mode(if c % 2 == 0 { Mode::Text } else { Mode::Binary })
        .line_length(4 + usize::from(b % 80));

    let chunks = || {
        let mut rest = data;
        let mut i = 0;
        std::iter::from_fn(move || {
            if rest.is_empty() {
                return None;
            }
            let n = sizes[i % sizes.len()].min(rest.len());
            i += 1;
            let (chunk, tail) = rest.split_at(n);
            rest = tail;
            Some(chunk)
        })
    };

    // Decoder.
    let expected = decode_with(data, &decode_options);
    let mut decoder = Decoder::new(decode_options);
    let mut out = Vec::new();
    let mut result = Ok(());
    for chunk in chunks() {
        result = decoder.decode_chunk(chunk, &mut out);
        if result.is_err() {
            break;
        }
    }
    let result = result.and_then(|()| decoder.finish(&mut out)).map(|()| out);
    assert_eq!(result, expected);

    // DecoderReader.
    let mut reader = DecoderReader::with_options(data, decode_options);
    let mut read = Vec::new();
    let mut buf = vec![0u8; sizes[0]];
    let read_result = loop {
        match reader.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => read.extend_from_slice(&buf[..n]),
            Err(e) => break Err(e),
        }
    };
    match &expected {
        Ok(octets) => {
            assert!(read_result.is_ok());
            assert_eq!(&read, octets);
        }
        Err(error) => {
            let e = read_result.expect_err("reader must fail too");
            assert_eq!(e.get_ref().and_then(|e| e.downcast_ref()), Some(error));
        }
    }

    // Encoder and EncoderWriter.
    let expected = encode_with(data, &encode_options);
    let mut encoder = Encoder::new(encode_options);
    let mut out = String::new();
    let mut writer = EncoderWriter::with_options(Vec::new(), encode_options);
    for chunk in chunks() {
        encoder.encode_chunk(chunk, &mut out);
        writer.write_all(chunk).expect("Vec never fails");
    }
    encoder.finish(&mut out);
    writer.finish().expect("Vec never fails");
    assert_eq!(out, expected);
    assert_eq!(writer.into_inner(), expected.as_bytes());
});
