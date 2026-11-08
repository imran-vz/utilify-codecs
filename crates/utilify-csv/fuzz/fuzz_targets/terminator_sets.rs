//! Terminator sets: arbitrary input read with a terminator set taken from
//! the input gives the same records and errors in one slice and in 1-byte
//! and 7-byte chunks, and a set of CR, LF and a character absent from the
//! input reads as `Terminator::Any`.
#![no_main]

use std::io::Read;

use libfuzzer_sys::fuzz_target;
use utilify_csv::{ByteRecord, ReadOptions, Reader, SliceReader, Terminator};

struct Chunks<'a>(&'a [u8], usize);

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.1.min(buf.len()).min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

type Outcome = (Vec<ByteRecord>, Option<utilify_csv::Error>);

fn slice(data: &[u8], opts: &ReadOptions) -> Outcome {
    let mut r = SliceReader::new(data, opts).expect("valid options");
    let mut out = Vec::new();
    loop {
        let mut rec = ByteRecord::new();
        match r.read_byte_record(&mut rec) {
            Ok(true) => out.push(rec),
            Ok(false) => return (out, None),
            Err(e) => return (out, Some(e)),
        }
    }
}

fn chunked(data: &[u8], opts: &ReadOptions, size: usize) -> Outcome {
    let mut r = Reader::new(Chunks(data, size), opts).expect("valid options");
    let mut out = Vec::new();
    loop {
        let mut rec = ByteRecord::new();
        match r.read_byte_record(&mut rec) {
            Ok(true) => out.push(rec),
            Ok(false) => return (out, None),
            Err(e) => return (out, Some(e)),
        }
    }
}

fuzz_target!(|data: &[u8]| {
    // mode, length of the set's text, then the set: members separated by
    // 0x00 (one-character members are characters of the set).
    let [mode, len, rest @ ..] = data else {
        return;
    };
    let len = usize::from(len % 24);
    if rest.len() < len {
        return;
    }
    let (spec, input) = rest.split_at(len);
    let spec = String::from_utf8_lossy(spec);
    let terms: Vec<&str> = spec.split('\0').collect();
    let r = ReadOptions::RFC4180
        .delimiter_str(if mode & 0x40 != 0 { "::" } else { "," })
        .terminator_strs(&terms)
        .flexible(mode & 1 != 0)
        .lenient_quotes(mode & 2 != 0)
        .allow_control_chars(mode & 4 != 0)
        .comment((mode & 8 != 0).then_some('#'))
        .skip_empty_lines(mode & 0x10 != 0)
        .has_headers(false)
        .max_record_len(64);
    if r.validate().is_ok() {
        let whole = slice(input, &r);
        assert_eq!(whole, chunked(input, &r, 1));
        assert_eq!(whole, chunked(input, &r, 7));
    }

    if !input.contains(&0x1E) {
        let any = ReadOptions::RFC4180
            .terminator(Terminator::Any)
            .flexible(mode & 1 != 0)
            .lenient_quotes(mode & 2 != 0)
            .comment((mode & 8 != 0).then_some('#'))
            .has_headers(false)
            .max_record_len(64);
        let set = any.clone().terminators(&['\r', '\n', '\u{1e}']);
        assert_eq!(slice(input, &set), slice(input, &any));
    }
});
