//! Readers and the codec agree with `decode_prefix` on a stream of
//! objects, however the input is split, and never panic.
#![no_main]
use std::io::Read;

use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use tokio_util::codec::Decoder;
use utilify_msgpack::{DecodeOptions, Value, ValueReader, codec::ValueCodec};

/// Reads at most `n` bytes per call.
struct Chunks<'a>(&'a [u8], usize);

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = buf.len().min(self.1).min(self.0.len());
        buf[..k].copy_from_slice(&self.0[..k]);
        self.0 = &self.0[k..];
        Ok(k)
    }
}

fuzz_target!(|input: &[u8]| {
    let Some((&split, data)) = input.split_first() else {
        return;
    };
    let opts = DecodeOptions::new().max_message_len(1 << 16).max_depth(256);
    // The expected objects, by repeated decode_prefix.
    let mut expected: Vec<Value> = Vec::new();
    let mut rest = data;
    let mut failed = false;
    while !rest.is_empty() {
        match opts.decode_prefix(rest) {
            Ok((v, used)) if used <= 1 << 16 => {
                expected.push(v);
                rest = &rest[used..];
            }
            _ => {
                failed = true;
                break;
            }
        }
    }
    // A sync reader with small reads.
    let mut r = ValueReader::with_options(Chunks(data, usize::from(split % 7) + 1), opts);
    let mut got = Vec::new();
    let mut reader_failed = false;
    loop {
        match r.read_value() {
            Ok(Some(v)) => got.push(v),
            Ok(None) => break,
            Err(_) => {
                reader_failed = true;
                break;
            }
        }
    }
    assert_eq!(got, expected);
    assert_eq!(reader_failed, failed);
    // The codec, fed in two parts.
    let cut = usize::from(split).min(data.len());
    let mut codec = ValueCodec::with_options(opts, Default::default());
    let mut buf = BytesMut::from(&data[..cut]);
    let mut got = Vec::new();
    let mut codec_failed = false;
    'outer: for part in [&data[cut..], &[][..]] {
        loop {
            match codec.decode(&mut buf) {
                Ok(Some(v)) => got.push(v),
                Ok(None) => break,
                Err(_) => {
                    codec_failed = true;
                    break 'outer;
                }
            }
        }
        buf.extend_from_slice(part);
    }
    if !codec_failed && codec.decode_eof(&mut buf).is_err() {
        codec_failed = true;
    }
    assert_eq!(got, expected);
    assert_eq!(codec_failed, failed);
});
