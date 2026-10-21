//! `DecoderReader` / `EncoderWriter` with fuzzer-chosen chunking agree with
//! the slice APIs (same output, same error and position).
#![no_main]

mod common;

use std::io::{self, Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_base45::{DecoderReader, EncoderWriter, Error};

struct Chunked<'a> {
    data: &'a [u8],
    sizes: &'a [u8],
    i: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = self
            .sizes
            .get(self.i % self.sizes.len().max(1))
            .copied()
            .unwrap_or(7);
        self.i += 1;
        let n = self.data.len().min(usize::from(size).max(1)).min(buf.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&nsizes, data)) = data.split_first() else {
        return;
    };
    let nsizes = usize::from(nsizes % 8).min(data.len());
    let (sizes, data) = data.split_at(nsizes);
    let Some((opts, input)) = common::options(data) else {
        return;
    };

    let expected = opts.decode(input);
    let mut r = DecoderReader::with_options(
        Chunked {
            data: input,
            sizes,
            i: 0,
        },
        opts,
    );
    let mut out = Vec::new();
    let got = match r.read_to_end(&mut out) {
        Ok(_) => Ok(out),
        Err(e) => Err(*e
            .get_ref()
            .and_then(|e| e.downcast_ref::<Error>())
            .expect("decoding error")),
    };
    assert_eq!(got, expected);

    let mut w = EncoderWriter::with_options(Vec::new(), opts);
    let mut rest = input;
    let mut k = 0;
    while !rest.is_empty() {
        let size = sizes.get(k % sizes.len().max(1)).copied().unwrap_or(5);
        k += 1;
        let n = rest.len().min(usize::from(size).max(1));
        w.write_all(&rest[..n]).expect("Vec write");
        rest = &rest[n..];
    }
    let text = w.finish().expect("Vec write");
    assert_eq!(text, opts.encode(input).as_bytes());
});
