//! Streaming: the sans-IO [`Dumper`] / [`DumpParser`], the `std::io`
//! adapters and the lazy displays give the same results as the in-memory
//! functions, whatever the write and read sizes; errors carry consistent
//! byte offsets; the byte-driven plain-hex decoder agrees with the first
//! release's char-based one.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::{self, BufRead, BufReader, Read, Write};

use proptest::prelude::*;
use support::strategies::{custom, data, delimiter, preset};
use support::{Flatten, check_offset, old_hex};
use utilify_hexdump::hex::{self, DecoderReader, Delimiter, EncodeOptions, EncoderWriter};
use utilify_hexdump::{
    DumpParser, DumpReader, DumpWriter, Dumper, Error, ErrorKind, Hexdump, Layout, ParseOptions,
    Parsed, Radix, Squeeze,
};

/// A reader handing out at most `sizes[i]` bytes on its `i`-th read
/// (cycling), and an `Interrupted` error now and then.
struct Trickle<'a> {
    data: &'a [u8],
    sizes: Vec<usize>,
    i: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.i += 1;
        if self.i % 7 == 3 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let k = self.sizes[self.i % self.sizes.len()]
            .min(buf.len())
            .min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        Ok(k)
    }
}

/// A writer accepting at most `sizes[i]` bytes per write (cycling), with
/// an `Interrupted` error now and then.
struct Narrow {
    out: Vec<u8>,
    sizes: Vec<usize>,
    i: usize,
}

impl Write for Narrow {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.i += 1;
        if self.i % 5 == 2 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let k = self.sizes[self.i % self.sizes.len()].min(buf.len());
        self.out.extend_from_slice(&buf[..k]);
        Ok(k)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn trickle<'a>(data: &'a [u8], sizes: &[usize], cap: usize) -> BufReader<Trickle<'a>> {
    BufReader::with_capacity(
        cap.max(1),
        Trickle {
            data,
            sizes: sizes.to_vec(),
            i: 0,
        },
    )
}

/// Reads everything with reads of `chunk` bytes, retrying `Interrupted`.
fn read_all(mut r: impl Read, chunk: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut buf = vec![0; chunk.max(1)];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Writes `d` in pieces of the given sizes (cycling).
fn write_split(w: &mut impl Write, d: &[u8], splits: &[usize]) {
    let mut rest = d;
    let mut i = 0;
    while !rest.is_empty() {
        let k = splits[i % splits.len()].min(rest.len());
        w.write_all(&rest[..k]).unwrap();
        rest = &rest[k..];
        i += 1;
    }
}

/// The result of reading `text` through a [`DumpReader`] agrees with
/// in-memory parsing: the same bytes, or the same error; except that a
/// stream reports the output limit at the line that crosses it, before
/// errors on later lines.
fn check_reader(layout: &Layout, text: &str, opts: &ParseOptions, sizes: &[usize], cap: usize) {
    let batch = layout.parse_with(text, opts);
    let r = DumpReader::new(trickle(text.as_bytes(), sizes, cap), layout.clone(), *opts).unwrap();
    let stream = read_all(r, sizes[0]);
    match (&batch, &stream) {
        (Ok(p), Ok(d)) => assert_eq!(&p.data, d),
        (Err(b), Err(s)) if b == s => check_offset(text, s),
        (Err(b), Err(s)) if s.kind() == ErrorKind::TooLarge => {
            assert!(s.line() < b.line(), "{b:?} {s:?} {text:?}");
            check_offset(text, s);
        }
        _ => panic!("{layout:?}\n{text:?}\nbatch {batch:?}\nstream {stream:?}"),
    }
    if let Err(e) = &batch {
        check_offset(text, e);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(384))]

    /// Dumper, DumpWriter, Hexdump and write_io all match `format_at`.
    #[test]
    fn formatters_match_format_at(
        layout in prop_oneof![preset(), custom()],
        d in data(),
        start in prop_oneof![Just(0u64), any::<u32>().prop_map(u64::from), (0u64..64).prop_map(|k| u64::MAX - k)],
        splits in prop::collection::vec(1usize..40, 1..6),
        sizes in prop::collection::vec(1usize..50, 1..6),
    ) {
        let want = layout.format_at(&d, start).unwrap();

        let mut dm = Dumper::new(layout.clone()).unwrap().with_start(start);
        let mut got = String::new();
        let mut rest = &d[..];
        let mut i = 0;
        while !rest.is_empty() {
            let k = splits[i % splits.len()].min(rest.len());
            dm.write(&rest[..k], &mut got).unwrap();
            prop_assert_eq!(dm.offset(), start.wrapping_add((d.len() - rest.len() + k) as u64));
            rest = &rest[k..];
            i += 1;
        }
        dm.finish(&mut got).unwrap();
        prop_assert_eq!(&got, &want);

        let mut w = DumpWriter::new(Narrow { out: Vec::new(), sizes: sizes.clone(), i: 0 }, layout.clone()).unwrap()
            .with_start(start);
        write_split(&mut w, &d, &splits);
        let out = w.finish().unwrap().out;
        prop_assert_eq!(String::from_utf8(out).unwrap(), want.clone());

        // Finishing on drop.
        let mut sink = Vec::new();
        {
            let mut w = DumpWriter::new(&mut sink, layout.clone()).unwrap().with_start(start);
            write_split(&mut w, &d, &splits);
        }
        prop_assert_eq!(String::from_utf8(sink).unwrap(), want.clone());

        let hd = Hexdump::new(&d).with_layout(&layout).unwrap().with_start(start);
        prop_assert_eq!(hd.to_string(), want.clone());
        let mut io_out = Vec::new();
        hd.write_io(&mut io_out).unwrap();
        prop_assert_eq!(String::from_utf8(io_out).unwrap(), want.clone());

        let mut into = String::from("x");
        layout.format_into(&d, start, &mut into).unwrap();
        prop_assert_eq!(&into[1..], &want[..]);
    }

    /// DumpReader agrees with `parse_with` on dumps as made and mutated,
    /// for any read and buffer sizes.
    #[test]
    fn reader_matches_parse(
        layout in preset(),
        d in data(),
        edits in prop::collection::vec((any::<prop::sample::Index>(), prop_oneof![Just(' '), Just('*'), Just('\n'), Just('0'), Just('f'), any::<char>()]), 0..3),
        strict in any::<bool>(),
        any_start in any::<bool>(),
        // Far above any unmutated dump here (at most a few hundred bytes),
        // but bounded: an edited offset after `*` can claim gigabytes.
        max_len in prop_oneof![Just(1usize << 20), 0usize..400],
        sizes in prop::collection::vec(1usize..64, 1..6),
        cap in 1usize..80,
    ) {
        let mut chars: Vec<char> = layout.format(&d).unwrap().chars().collect();
        for (i, c) in edits {
            if chars.is_empty() {
                chars.push(c);
                continue;
            }
            let k = i.index(chars.len());
            chars[k] = c;
        }
        let text: String = chars.into_iter().collect();
        let base = if strict { ParseOptions::strict() } else { ParseOptions::new() };
        let opts = base.any_start_offset(any_start).max_len(max_len);
        check_reader(&layout, &text, &opts, &sizes, cap);
    }

    /// Readers on arbitrary hex-like text.
    #[test]
    fn reader_matches_parse_on_noise(
        s in "[0-9a-f :|*\\n\\r.]{0,300}",
        layout in preset(),
        sizes in prop::collection::vec(1usize..32, 1..4),
    ) {
        check_reader(&layout, &s, &ParseOptions::new(), &sizes, 7);
    }

    /// EncoderWriter matches `encode`; DecoderReader matches `decode`,
    /// errors included (byte offsets too).
    #[test]
    fn hex_streams_match(
        d in prop::collection::vec(any::<u8>(), 0..300),
        delim in delimiter(),
        bpl in 0usize..20,
        upper: bool,
        splits in prop::collection::vec(1usize..40, 1..6),
        sizes in prop::collection::vec(1usize..16, 1..6),
        edits in prop::collection::vec((any::<prop::sample::Index>(), any::<char>()), 0..2),
        given in any::<bool>(),
    ) {
        let opts = EncodeOptions::new(delim).bytes_per_line(bpl).uppercase(upper);
        let want = hex::encode(&d, &opts);
        let mut w = EncoderWriter::new(Narrow { out: Vec::new(), sizes: sizes.clone(), i: 0 }, opts);
        write_split(&mut w, &d, &splits);
        prop_assert_eq!(String::from_utf8(w.finish().unwrap().out).unwrap(), want.clone());

        let mut chars: Vec<char> = want.chars().collect();
        for (i, c) in edits {
            if !chars.is_empty() {
                let k = i.index(chars.len());
                chars[k] = c;
            }
        }
        let text: String = chars.into_iter().collect();
        let delim = given.then_some(delim);
        let batch = hex::decode(&text, delim);
        let stream = read_all(DecoderReader::new(trickle(text.as_bytes(), &sizes, 3), delim), sizes[0]);
        prop_assert_eq!(&batch, &stream);
        if let Err(e) = &batch {
            check_offset(&text, e);
        }
        // The slice decoder too.
        let mut buf = vec![0; text.len() / 2];
        let sliced = hex::decode_to_slice(&text, delim, &mut buf).map(|n| buf[..n].to_vec());
        prop_assert_eq!(&sliced, &batch);
    }

    /// The byte-driven decoder agrees with the first release's.
    #[test]
    fn hex_decoder_matches_old(
        s in prop_oneof!["[0-9a-fA-F :,;%xX\\\\\\n\\r]{0,40}", "\\PC{0,20}"],
        delim in prop::option::of(delimiter()),
    ) {
        prop_assert_eq!(hex::decode(&s, delim).flat(), old_hex::decode(&s, delim));
    }

    /// Every error of the in-memory parsers has a byte offset that agrees
    /// with its line and column.
    #[test]
    fn error_offsets_agree(s in "[0-9a-f :|*\\n\\r\\t.é]{0,200}", layout in preset()) {
        for r in [layout.parse_with(&s, &ParseOptions::new()), layout.parse_with(&s, &ParseOptions::strict())] {
            if let Err(e) = r {
                check_offset(&s, &e);
            }
        }
        if let Err(e) = hex::decode(&s, None) {
            check_offset(&s, &e);
        }
    }
}

#[test]
fn dump_parser_line_api() {
    let data: Vec<u8> = [vec![7u8; 64], b"tail".to_vec()].concat();
    let l = Layout::hexdump_canonical();
    let text = l.format(&data).unwrap();
    let mut p = DumpParser::new(l.clone(), ParseOptions::new()).unwrap();
    let mut out = Vec::new();
    let mut repeats = 0;
    for line in text.split_inclusive('\n') {
        let pl = p.parse_line(line).unwrap();
        if let Some((rep, n)) = pl.repeat() {
            repeats += 1;
            assert_eq!(
                pl.len(),
                rep.len() as u128 * n as u128 + pl.data().len() as u128
            );
            for _ in 0..n {
                out.extend_from_slice(rep);
            }
        }
        out.extend_from_slice(pl.data());
    }
    p.finish().unwrap();
    assert_eq!((out, repeats), (data, 1));
    assert_eq!(p.decoded_len(), 68);
    assert_eq!(p.start(), Some(0));
    // An empty line is ignored; an interior `\n` is an error; errors stick.
    let mut p = DumpParser::new(l.clone(), ParseOptions::new()).unwrap();
    assert!(p.parse_line("").unwrap().is_empty());
    let e = p.parse_line("0000\n0000").unwrap_err();
    assert_eq!(
        (e.kind(), e.line(), e.column()),
        (
            ErrorKind::UnexpectedChar {
                expected: None,
                found: Some('\n')
            },
            Some(1),
            Some(5)
        )
    );
    assert_eq!(p.parse_line("00000000\n").unwrap_err(), e);
    assert_eq!(p.finish().unwrap_err(), e);
    // The output limit is checked at the line that crosses it.
    let mut p = DumpParser::new(l.clone(), ParseOptions::new().max_len(20)).unwrap();
    let mut lines = text.split_inclusive('\n');
    p.parse_line(lines.next().unwrap()).unwrap();
    p.parse_line(lines.next().unwrap()).unwrap();
    let e = p.parse_line(lines.next().unwrap()).unwrap_err();
    assert_eq!((e.kind(), e.line()), (ErrorKind::TooLarge, Some(3)));
}

/// A `*` standing for a gigabyte streams in constant memory, and the limit
/// is the caller's choice.
#[test]
fn reader_expands_repeats_lazily() {
    let line = "00000000  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00  |................|\n";
    let text = format!("{line}*\n40000000\n");
    let l = Layout::hexdump_canonical();
    let r = DumpReader::new(text.as_bytes(), l.clone(), ParseOptions::new()).unwrap();
    let e = Error::from(io::copy(&mut { r }, &mut io::sink()).unwrap_err());
    assert_eq!((e.kind(), e.line()), (ErrorKind::TooLarge, Some(3)));
    let opts = ParseOptions::new().max_len(usize::MAX);
    let mut r = DumpReader::new(text.as_bytes(), l, opts).unwrap();
    let n = io::copy(&mut r, &mut io::sink()).unwrap();
    assert_eq!(n, 1 << 30);
    assert_eq!(r.start(), Some(0));
}

#[test]
fn reader_limits_line_length_and_checks_utf8() {
    let l = Layout::xxd();
    let long = format!("{}\n", "0".repeat(100));
    let opts = ParseOptions::new().max_line_len(64);
    let e = read_all(
        DumpReader::new(long.as_bytes(), l.clone(), opts).unwrap(),
        16,
    )
    .unwrap_err();
    assert_eq!(
        (e.kind(), e.line(), e.offset()),
        (ErrorKind::LineTooLong, Some(1), Some(0))
    );
    let mut bad = Layout::xxd().format(b"hello").unwrap().into_bytes();
    bad.extend_from_slice(b"00000005: \xff\xfe\n");
    let e = read_all(
        DumpReader::new(&bad[..], l.clone(), ParseOptions::new()).unwrap(),
        16,
    )
    .unwrap_err();
    assert_eq!(
        (e.kind(), e.line(), e.column()),
        (ErrorKind::InvalidUtf8, Some(2), Some(11))
    );
    assert_eq!(e.offset(), Some(bad.len() as u64 - 3));
    // The bytes before the error were delivered first.
    let mut r = DumpReader::new(&bad[..], l, ParseOptions::new()).unwrap();
    let mut buf = [0u8; 64];
    assert_eq!(r.read(&mut buf).unwrap(), 5);
    assert_eq!(&buf[..5], b"hello");
    let e1 = r.read(&mut buf).unwrap_err();
    let e2 = r.read(&mut buf).unwrap_err();
    assert_eq!(Error::from(e1), Error::from(e2));
    // Plain hex: invalid UTF-8 and a char split across reads.
    let e = read_all(DecoderReader::new(&b"48 \xff"[..], None), 1).unwrap_err();
    assert_eq!(
        (e.kind(), e.column(), e.offset()),
        (ErrorKind::InvalidUtf8, Some(4), Some(3))
    );
    let text = "48 6é";
    let e = read_all(
        DecoderReader::new(trickle(text.as_bytes(), &[1], 1), None),
        1,
    )
    .unwrap_err();
    assert_eq!(e, hex::decode(text, None).unwrap_err());
    assert_eq!(e.kind(), ErrorKind::InvalidHexDigit { found: Some('é') });
}

/// A line's bytes are checked as UTF-8 as they arrive: characters and
/// invalid sequences split across reads of every size are found at the
/// same column and offset as checking the whole line.
#[test]
fn reader_checks_utf8_split_across_reads() {
    let l = Layout::xxd();
    let first = l.format(b"hi").unwrap();
    let tails: [&[u8]; 8] = [
        b"\x80",
        b"\xe2\x82z",
        b"\xf0\x9f\x98",
        b"\xf0\x9f\x98\r",
        b"\xc0\xaf",
        b"\xed\xa0\x80",
        b"\xf4\x90\x80\x80",
        b"\xe2\x82",
    ];
    for tail in tails {
        for lead in ["", "z", "é€", "😀é"] {
            let mut body = format!("00000002: {lead}").into_bytes();
            body.extend_from_slice(tail);
            let e = std::str::from_utf8(&body).unwrap_err();
            let ok = e.valid_up_to();
            let column = std::str::from_utf8(&body[..ok]).unwrap().chars().count() + 1;
            let at = (first.len() + ok) as u64;
            for end in ["\n", ""] {
                let mut text = first.clone().into_bytes();
                text.extend_from_slice(&body);
                text.extend_from_slice(end.as_bytes());
                for step in 1..=5 {
                    for cap in 1..=4 {
                        let r = DumpReader::new(
                            trickle(&text, &[step], cap),
                            l.clone(),
                            ParseOptions::new(),
                        )
                        .unwrap();
                        let e = read_all(r, 3).unwrap_err();
                        assert_eq!(
                            (e.kind(), e.line(), e.column(), e.offset()),
                            (ErrorKind::InvalidUtf8, Some(2), Some(column), Some(at)),
                            "{tail:?} {lead:?} {end:?} {step} {cap}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn reader_reports_finish_errors_after_the_data() {
    let l = Layout::hexdump_canonical();
    let z = l.format(&[0; 48]).unwrap();
    let cut: String = z.lines().take(2).map(|x| format!("{x}\n")).collect();
    let mut r = DumpReader::new(cut.as_bytes(), l.clone(), ParseOptions::new()).unwrap();
    let mut out = Vec::new();
    let e = Error::from(r.read_to_end(&mut out).unwrap_err());
    assert_eq!(out, [0; 16]);
    assert_eq!(
        (e.kind(), e.line()),
        (ErrorKind::UnterminatedSqueeze, Some(2))
    );
    let strict = ParseOptions::new().require_final_offset(true);
    let text = Layout::hexdump_canonical().format(b"abc").unwrap();
    let no_final = text.lines().next().unwrap();
    let e = read_all(DumpReader::new(no_final.as_bytes(), l, strict).unwrap(), 4).unwrap_err();
    assert_eq!(
        (e.kind(), e.line(), e.offset()),
        (
            ErrorKind::MissingFinalOffset,
            Some(2),
            Some(no_final.len() as u64)
        )
    );
}

#[test]
fn writers_after_finish_and_inner_access() {
    let mut w = DumpWriter::new(Vec::new(), Layout::xxd())
        .unwrap()
        .with_start(16);
    assert_eq!(w.offset(), 16);
    w.write_all(b"abc").unwrap();
    assert_eq!(w.offset(), 19);
    w.flush().unwrap();
    // Nothing complete yet: the line waits for more bytes.
    assert!(w.get_ref().is_empty());
    w.get_mut().extend_from_slice(b"");
    let out = w.finish().unwrap();
    assert_eq!(out, Layout::xxd().format_at(b"abc", 16).unwrap().as_bytes());

    let mut d = Dumper::new(Layout::xxd()).unwrap();
    let mut s = String::new();
    d.finish(&mut s).unwrap();
    assert!(d.is_finished());
    assert!(d.write(b"x", &mut s).is_err());
    assert_eq!(s, "");

    let w = EncoderWriter::new(Vec::new(), EncodeOptions::new(Delimiter::Space));
    assert!(w.get_ref().is_empty());
    let r = DecoderReader::new(&b""[..], None);
    assert!(r.get_ref().is_empty());
    assert!(r.into_inner().is_empty());
}

#[test]
fn xxd_autoskip_streams_with_lookahead() {
    // Runs of zero lines around the three-line threshold, ending with zero
    // lines or not, written one byte at a time.
    let l = Layout::xxd().with_squeeze(Squeeze::XxdNul);
    for zeros in 0..7 {
        for tail in [&b""[..], b"x", &[0; 16]] {
            let mut d = vec![1u8; 16];
            d.extend(std::iter::repeat_n(0, 16 * zeros));
            d.extend_from_slice(tail);
            let mut w = DumpWriter::new(Vec::new(), l.clone()).unwrap();
            write_split(&mut w, &d, &[1]);
            assert_eq!(
                w.finish().unwrap(),
                l.format(&d).unwrap().as_bytes(),
                "{zeros} {tail:?}"
            );
        }
    }
}

#[test]
fn readers_on_bufread_trait_objects() {
    let text = Layout::od(Some(Radix::Octal))
        .format(b"od od od od od od od od")
        .unwrap();
    let inner: Box<dyn BufRead> = Box::new(text.as_bytes());
    let mut r =
        DumpReader::new(inner, Layout::od(Some(Radix::Octal)), ParseOptions::new()).unwrap();
    let mut out = String::new();
    r.read_to_string(&mut out).unwrap();
    assert_eq!(out, "od od od od od od od od");
    let Parsed { data, .. } = Layout::od(Some(Radix::Octal))
        .parse_with(&text, &ParseOptions::new())
        .unwrap();
    assert_eq!(data, out.as_bytes());
}

/// The longest line of `text` without its terminator (`\n` or `\r\n`).
fn longest_body(text: &str) -> usize {
    text.split_inclusive('\n')
        .map(|l| {
            let l = l
                .strip_suffix('\n')
                .map_or(l, |l| l.strip_suffix('\r').unwrap_or(l));
            l.len()
        })
        .max()
        .unwrap_or(0)
}

/// `DumpReader` over a `BufReader` of capacity `cap` (so terminators split
/// across reads).
fn read_capped(text: &str, l: &Layout, opts: ParseOptions, cap: usize) -> Result<Vec<u8>, Error> {
    let r = DumpReader::new(
        BufReader::with_capacity(cap, text.as_bytes()),
        l.clone(),
        opts,
    )
    .unwrap();
    read_all(r, 5)
}

#[test]
fn line_limit_excludes_the_terminator() {
    let d: Vec<u8> = (0..100).collect();
    let lf = Layout::xxd();
    let crlf = Layout::xxd().with_line_ending(utilify_hexdump::LineEnding::CrLf);
    let cases = [
        (lf.clone(), lf.format(&d).unwrap()),
        // `\r\n` on an LF layout (accepted by default).
        (lf.clone(), lf.format(&d).unwrap().replace('\n', "\r\n")),
        (crlf.clone(), crlf.format(&d).unwrap()),
        // Without the final newline.
        (lf.clone(), lf.format(&d).unwrap().trim_end().to_string()),
        (
            crlf.clone(),
            crlf.format(&d).unwrap().trim_end().to_string(),
        ),
    ];
    for (l, text) in cases {
        let max = longest_body(&text);
        let at = ParseOptions::new().max_line_len(max);
        let under = ParseOptions::new().max_line_len(max - 1);
        for cap in [1, 2, 3, 7, 56, 57, 58, 59, 8192] {
            assert_eq!(
                read_capped(&text, &l, at, cap).unwrap(),
                d,
                "{cap} {text:?}"
            );
            let e = read_capped(&text, &l, under, cap).unwrap_err();
            assert_eq!(
                (e.kind(), e.line(), e.offset()),
                (ErrorKind::LineTooLong, Some(1), Some(0)),
                "{cap} {text:?}"
            );
        }
        // The sans-IO parser applies the same limit.
        for (opts, ok) in [(at, true), (under, false)] {
            let mut p = DumpParser::new(l.clone(), opts).unwrap();
            let r = text
                .split_inclusive('\n')
                .try_for_each(|line| p.parse_line(line).map(drop));
            assert_eq!(r.is_ok(), ok, "{text:?}");
        }
    }
}

#[test]
fn line_limit_at_the_default() {
    let max = ParseOptions::DEFAULT_MAX_LINE_LEN;
    let l = Layout::xxd();
    for term in ["\n", "\r\n", ""] {
        for (len, too_long) in [(max, false), (max + 1, true)] {
            // Not a dump line, so the error says whether the limit let it
            // through to the parser.
            let text = format!("{}{term}", "g".repeat(len));
            for cap in [1, 2, 3, max, max + 1, max + 2, 1 << 20] {
                let e = read_capped(&text, &l, ParseOptions::new(), cap).unwrap_err();
                let want = if too_long {
                    ErrorKind::LineTooLong
                } else {
                    ErrorKind::InvalidOffset
                };
                assert_eq!(e.kind(), want, "{len} {term:?} {cap}");
            }
            let mut p = DumpParser::new(l.clone(), ParseOptions::new()).unwrap();
            let e = p.parse_line(&text).unwrap_err();
            assert_eq!(e.kind() == ErrorKind::LineTooLong, too_long);
        }
    }
}

#[test]
fn parser_limits_line_length_before_copying() {
    let l = Layout::xxd();
    let opts = ParseOptions::new().max_line_len(64).max_len(0);
    let mut p = DumpParser::new(l.clone(), opts).unwrap();
    let first = l.format(&[1, 2, 3]).unwrap();
    let first = first.lines().next().unwrap();
    let mut p_ok = DumpParser::new(l.clone(), ParseOptions::new().max_line_len(64)).unwrap();
    assert_eq!(
        p_ok.parse_line(&format!("{first}\n")).unwrap().data(),
        [1, 2, 3]
    );
    let long = format!("{}\r\n", "g".repeat(65));
    let e = p.parse_line(&long).unwrap_err();
    assert_eq!(
        (e.kind(), e.line(), e.column(), e.offset()),
        (ErrorKind::LineTooLong, Some(1), Some(1), Some(0))
    );
    // Sticky, like every other parser error.
    assert_eq!(p.parse_line("00000000: 00").unwrap_err(), e);
    // On a later line: positioned at its start.
    let e = p_ok.parse_line(&long).unwrap_err();
    assert_eq!(
        (e.kind(), e.line(), e.offset()),
        (
            ErrorKind::LineTooLong,
            Some(2),
            Some(first.len() as u64 + 1)
        )
    );
    // In-memory parsing is bounded by the text and ignores the limit.
    let wide = Layout::xxd_with(64, 2, false);
    let d: Vec<u8> = (0..200).collect();
    let text = wide.format(&d).unwrap();
    assert!(longest_body(&text) > 64);
    assert_eq!(
        wide.parse_with(&text, &ParseOptions::new().max_line_len(64))
            .unwrap()
            .data,
        d
    );
}

/// A `fmt::Write` failing on chosen calls.
struct Flaky {
    out: String,
    calls: usize,
    fail_at: usize,
}

impl std::fmt::Write for Flaky {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.calls += 1;
        if self.calls == self.fail_at {
            return Err(std::fmt::Error);
        }
        self.out.push_str(s);
        Ok(())
    }
}

/// After an output error the dump is incomplete; the `Dumper` keeps
/// saying so rather than reporting success with lines dropped.
#[test]
fn dumper_output_errors_are_sticky() {
    for fail_at in 1..=3 {
        let mut d = Dumper::new(Layout::xxd()).unwrap();
        let mut out = Flaky {
            out: String::new(),
            calls: 0,
            fail_at,
        };
        d.write(b"a", &mut out).unwrap();
        assert!(d.finish(&mut out).is_err());
        assert!(
            d.finish(&mut out).is_err(),
            "retry after failing at {fail_at}"
        );
        assert!(d.write(b"b", &mut out).is_err());
    }
    // An error while writing complete lines, too.
    let mut d = Dumper::new(Layout::xxd()).unwrap();
    let mut out = Flaky {
        out: String::new(),
        calls: 0,
        fail_at: 2,
    };
    assert!(d.write(&[7; 40], &mut out).is_err());
    assert!(d.write(b"x", &mut out).is_err());
    assert!(d.finish(&mut out).is_err());
}
