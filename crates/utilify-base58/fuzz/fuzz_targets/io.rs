//! Reader/writer functions: chunked reads with a fuzzed limit agree with the
//! slice APIs, and the limit is enforced exactly.
#![no_main]
use std::io::{self, Read};

use libfuzzer_sys::fuzz_target;
use utilify_base58::{Alphabet, IoErrorKind, Limits};

struct Chunked<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&control, rest)) = data.split_first() else {
        return;
    };
    let chunk = usize::from(control % 16) + 1;
    let limit = if control & 0x80 == 0 {
        usize::MAX
    } else {
        usize::from(control & 0x3f)
    };
    let limits = Limits::new().with_max_input_len(limit);
    let a = Alphabet::BITCOIN;

    let r = a.decode_from_reader(Chunked { data: rest, chunk }, limits);
    if rest.len() > limit {
        let e = r.expect_err("over limit");
        assert_eq!(e.kind(), IoErrorKind::Decode);
    } else {
        match (r, a.decode(rest)) {
            (Ok(v), Ok(w)) => assert_eq!(v, w),
            (Err(e), Err(f)) => assert_eq!(e.decode_error(), Some(&f)),
            (l, r) => panic!("disagree: {l:?} vs {r:?}"),
        }
    }

    let r = a.encode_from_reader(Chunked { data: rest, chunk }, limits);
    if rest.len() > limit {
        assert_eq!(r.expect_err("over limit").kind(), IoErrorKind::Encode);
    } else {
        let text = r.expect("read");
        assert_eq!(text, a.encode(rest));
        let mut back = Vec::new();
        a.decode_to_writer(&text, &mut back).expect("valid");
        assert_eq!(back, rest);
    }
});
