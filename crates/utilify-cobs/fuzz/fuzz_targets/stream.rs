//! Streaming decoders on arbitrary input with fuzzer-chosen options, limit
//! and chunking: `Decoder::push`, `FrameDecoder::feed` and `FrameReader`
//! give the same frames and errors, never panic, and never hold more than
//! the frame limit.
#![no_main]

mod common;

use std::io::Read;

use libfuzzer_sys::fuzz_target;
use utilify_cobs::{Decoder, ErrorKind, Event, FrameDecoder, FrameReader, Result};

type Outcome = core::result::Result<Vec<u8>, (ErrorKind, Option<usize>)>;

fn outcome(r: Result<Vec<u8>>) -> Outcome {
    r.map_err(|e| match e.kind() {
        ErrorKind::FrameTooLong { .. } => (e.kind(), None),
        k => (k, e.position()),
    })
}

struct Chunked<'a> {
    data: &'a [u8],
    sizes: &'a [usize],
    i: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.sizes[self.i % self.sizes.len()]
            .min(buf.len())
            .min(self.data.len());
        self.i += 1;
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }
    let opts = common::options(data[0]).max_frame_len(usize::from(data[1]) * 3);
    let sizes = common::chunks(&data[2..data.len().min(6)]);
    let input = &data[2..];

    let mut by_push = Vec::new();
    let mut dec = Decoder::new(opts);
    let mut frame = Vec::new();
    let mut steps: Vec<Result<Event>> = input.iter().map(|&b| dec.push(b)).collect();
    steps.push(dec.finish());
    for r in steps {
        match r {
            Ok(Event::Pending) => {}
            Ok(Event::Byte(b)) => {
                frame.push(b);
                assert!(frame.len() <= opts.get_max_frame_len());
            }
            Ok(Event::FrameEnd { trailing }) => {
                frame.extend(trailing);
                assert!(frame.len() <= opts.get_max_frame_len());
                by_push.push(Ok(std::mem::take(&mut frame)));
            }
            Err(e) => {
                frame.clear();
                by_push.push(outcome(Err(e)));
            }
        }
    }

    let mut by_feed = Vec::new();
    let mut fd = FrameDecoder::new(vec![0u8; opts.get_max_frame_len()], opts);
    let mut rest = input;
    let mut i = 0;
    while !rest.is_empty() {
        let n = sizes[i % sizes.len()].min(rest.len());
        i += 1;
        let mut chunk = &rest[..n];
        rest = &rest[n..];
        while !chunk.is_empty() {
            let (used, r) = fd.feed(chunk);
            chunk = &chunk[used..];
            if let Some(r) = r {
                by_feed.push(outcome(r.map(<[u8]>::to_vec)));
            }
        }
    }
    match fd.finish() {
        Ok(Some(f)) => by_feed.push(Ok(f.to_vec())),
        Ok(None) => {}
        Err(e) => by_feed.push(outcome(Err(e))),
    }
    assert_eq!(by_push, by_feed);

    let mut by_reader = Vec::new();
    let mut r = FrameReader::new(
        Chunked {
            data: input,
            sizes: &sizes,
            i: 0,
        },
        opts,
    );
    loop {
        match r.read_frame() {
            Ok(Some(f)) => by_reader.push(Ok(f.to_vec())),
            Ok(None) => break,
            Err(e) => by_reader.push(outcome(Err(e))),
        }
    }
    assert_eq!(by_push, by_reader);
});
