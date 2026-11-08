//! Separator strings: arbitrary input read with separator strings taken
//! from the input gives the same records and errors in one slice and in
//! 1-byte and 7-byte chunks; records built from the input, written with
//! those strings, read back unchanged.
#![no_main]

use std::io::Read;

use libfuzzer_sys::fuzz_target;
use utilify_csv::{ByteRecord, QuoteStyle, ReadOptions, Reader, SliceReader, WriteOptions};

struct Chunks<'a>(&'a [u8], usize);

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.1.min(buf.len()).min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

fn slice(data: &[u8], opts: &ReadOptions) -> (Vec<ByteRecord>, Option<utilify_csv::Error>) {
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

fn chunked(
    data: &[u8],
    opts: &ReadOptions,
    size: usize,
) -> (Vec<ByteRecord>, Option<utilify_csv::Error>) {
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
    // mode, delimiter length, terminator length, then the strings.
    let [mode, dl, tl, rest @ ..] = data else {
        return;
    };
    let (dl, tl) = (usize::from(dl % 5), usize::from(tl % 5));
    if rest.len() < dl + tl {
        return;
    }
    let (d, rest) = rest.split_at(dl);
    let (t, input) = rest.split_at(tl);
    let (d, t) = (String::from_utf8_lossy(d), String::from_utf8_lossy(t));
    let r = ReadOptions::RFC4180
        .delimiter_str(&d)
        .terminator_str(&t)
        .flexible(mode & 1 != 0)
        .lenient_quotes(mode & 2 != 0)
        .allow_control_chars(mode & 4 != 0)
        .comment((mode & 8 != 0).then_some('#'))
        .has_headers(false)
        .max_record_len(64);
    if r.validate().is_err() {
        return;
    }
    let whole = slice(input, &r);
    assert_eq!(whole, chunked(input, &r, 1));
    assert_eq!(whole, chunked(input, &r, 7));

    // Writing: byte 0x00 separates records, 0x01 fields.
    let text = String::from_utf8_lossy(input);
    let records: Vec<Vec<String>> = text
        .split('\u{0}')
        .map(|r| r.split('\u{1}').map(str::to_owned).collect())
        .collect();
    let w = WriteOptions::RFC4180
        .delimiter_str(&d)
        .line_ending_str(&t)
        .allow_control_chars(true)
        .flexible(true)
        .quote_lone_empty_field(mode & 0x10 != 0)
        .final_line_ending(mode & 0x20 != 0)
        .quote_style(if mode & 0x40 != 0 {
            QuoteStyle::Never
        } else {
            QuoteStyle::Necessary
        });
    if w.validate().is_err() {
        return;
    }
    let back = ReadOptions::RFC4180
        .delimiter_str(&d)
        .terminator_str(&t)
        .allow_control_chars(true)
        .flexible(true);
    if back.validate().is_err() {
        return;
    }
    match w.write(&records) {
        Ok(out) => assert_eq!(back.read(&out).expect("reads back"), records),
        Err(e) => assert_eq!(e.kind(), &utilify_csv::ErrorKind::NeedsQuotes),
    }
});
