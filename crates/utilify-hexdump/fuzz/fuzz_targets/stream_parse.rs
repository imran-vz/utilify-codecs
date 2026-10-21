#![no_main]
//! `DumpReader` over a reader returning short reads agrees with in-memory
//! parsing: the same bytes or the same error, except that a stream reports
//! the output limit at the line that crosses it, before later errors. With
//! a small line limit, the stream fails with `LineTooLong` at the first
//! line longer than it (terminator excluded) unless an earlier line fails.
use std::io::{self, BufReader, Read};

use libfuzzer_sys::fuzz_target;
use utilify_hexdump::{DumpReader, Error, ErrorKind, ParseOptions};

#[path = "common.rs"]
mod common;

/// Hands out at most `step` bytes per read.
struct Short<'a> {
    data: &'a [u8],
    step: usize,
}

impl Read for Short<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.step.min(buf.len()).min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        Ok(k)
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&[sel, step, lim], rest)) = data.split_first_chunk::<3>() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let layout = common::preset(sel);
    let opts = ParseOptions::new()
        .max_len(1 << 16)
        // In-memory parsing has no line limit.
        .max_line_len(if lim & 0x80 != 0 {
            (lim & 0x7f) as usize
        } else {
            text.len() + 1
        })
        .verify_chars(sel & 1 == 0)
        .any_start_offset(sel & 2 != 0)
        .require_final_offset(step & 0x80 != 0);
    let batch = layout.parse_with(&text, &opts);
    let src = Short {
        data: text.as_bytes(),
        step: 1 + (step & 0x3f) as usize,
    };
    let cap = 1 + (step >> 3) as usize;
    let mut r = DumpReader::new(BufReader::with_capacity(cap, src), layout, opts).unwrap();
    let mut out = Vec::new();
    let stream = r.read_to_end(&mut out).map_err(Error::from);
    // The first line over the limit: its number and byte offset.
    let mut long = None;
    let mut at = 0u64;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let body = line
            .strip_suffix('\n')
            .map_or(line, |l| l.strip_suffix('\r').unwrap_or(l));
        if body.len() > opts.max_line_len {
            long = Some((i + 1, at));
            break;
        }
        at += line.len() as u64;
    }
    let earlier = |e: &Error| match long {
        Some((n, _)) => e.line().is_some_and(|l| l < n),
        None => true,
    };
    match (batch, stream) {
        (Err(b), Err(s)) if earlier(&b) && b == s => {}
        (Err(b), Err(s)) if earlier(&b) && s.kind() == ErrorKind::TooLarge => {
            assert!(s.line() < b.line())
        }
        (b, Err(s)) if long.is_some() && b.as_ref().err().is_none_or(|b| !earlier(b)) => {
            let (n, at) = long.unwrap_or_default();
            if s.kind() == ErrorKind::TooLarge {
                assert!(s.line() < Some(n), "{s:?}");
            } else {
                assert_eq!(
                    (s.kind(), s.line(), s.column(), s.offset()),
                    (ErrorKind::LineTooLong, Some(n), Some(1), Some(at))
                );
            }
        }
        (Ok(p), Ok(_)) if long.is_none() => assert_eq!(p.data, out),
        (b, s) => panic!("batch {b:?}\nstream {s:?}"),
    }
});
