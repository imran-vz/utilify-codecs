#![no_main]
//! The stream adapters agree with the slice APIs for any input, preset and
//! chunking, for both Ok and Err (same error, same offset).

use std::io::{Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_base85::{DecoderReader, EncoderWriter, Error, Options};

const PRESETS: [Options; 8] = [
    Options::ASCII85,
    Options::ASCII85_BARE,
    Options::BTOA,
    Options::Z85,
    Options::Z85_PADDED,
    Options::RFC1924,
    Options::ADOBE.line_width(5),
    Options::ASCII85.skip_invalid(true),
];

struct Chunks<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Chunks<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.chunk.min(out.len()).min(self.data.len());
        out[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fuzz_target!(|input: &[u8]| {
    let Some((&ctl, data)) = input.split_first() else {
        return;
    };
    let opts = PRESETS[usize::from(ctl & 7)];
    let chunk = usize::from(ctl >> 3 & 7) + 1;
    let buf_len = usize::from(ctl >> 6) * 3 + 1;

    // Decoding.
    let slice = opts.decode(data);
    let mut r = DecoderReader::new(Chunks { data, chunk }, opts).expect("valid options");
    let mut got = Vec::new();
    let mut buf = vec![0u8; buf_len];
    let streamed = loop {
        match r.read(&mut buf) {
            Ok(0) => break Ok(got),
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) => break Err(Error::try_from(e).expect("codec error")),
        }
    };
    assert_eq!(streamed, slice);

    // Encoding.
    let expected = opts.encode(data);
    let mut w = EncoderWriter::new(Vec::new(), opts).expect("valid options");
    for c in data.chunks(chunk) {
        w.write_all(c).expect("write to Vec");
    }
    match (w.finish(), expected) {
        (Ok(text), Ok(s)) => assert_eq!(text, s.as_bytes()),
        (Err(e), Err(s)) => assert_eq!(Error::try_from(e).expect("codec error"), s),
        (a, b) => panic!("stream {a:?} vs slice {b:?}"),
    }
});
