//! `CobsCodec` on arbitrary input with fuzzer-chosen options, limit and
//! chunking agrees with `FrameReader`, never panics, and keeps its read
//! buffer bounded by the frame limit.
#![no_main]

mod common;

use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use tokio_util::codec::Decoder as _;
use utilify_cobs::{CobsCodec, ErrorKind, FrameReader, Result};

type Outcome = core::result::Result<Vec<u8>, ErrorKind>;

fn outcome(r: Result<Vec<u8>>) -> Outcome {
    r.map_err(|e| e.kind())
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }
    let opts = common::options(data[0]).max_frame_len(usize::from(data[1]) * 3);
    let sizes = common::chunks(&data[2..data.len().min(6)]);
    let input = &data[2..];
    let max = opts.get_max_frame_len();

    let mut codec = CobsCodec::new(opts);
    let mut buf = BytesMut::new();
    let mut got = Vec::new();
    let mut rest = input;
    let mut i = 0;
    while !rest.is_empty() {
        let n = sizes[i % sizes.len()].min(rest.len());
        i += 1;
        buf.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
        loop {
            match codec.decode(&mut buf) {
                Ok(Some(f)) => {
                    assert!(f.len() <= max);
                    got.push(Ok(f.to_vec()));
                }
                Ok(None) => break,
                Err(e) => got.push(outcome(Err(e))),
            }
        }
        assert!(buf.len() <= max + max / 254 + 3);
    }
    loop {
        match codec.decode_eof(&mut buf) {
            Ok(Some(f)) => got.push(Ok(f.to_vec())),
            Ok(None) => break,
            Err(e) => got.push(outcome(Err(e))),
        }
    }

    let want: Vec<Outcome> = FrameReader::new(input, opts).map(|r| outcome(r)).collect();
    assert_eq!(got, want);
});
