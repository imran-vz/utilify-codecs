//! The streaming reader and writer: every reader gives the same records
//! and errors (with the same positions) whatever the chunking, the new
//! state machine agrees with the previous reader on arbitrary input, and
//! the new options (comments, headers, limits, quote styles) behave as
//! documented.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod support {
    pub mod old_reader;
}

use std::io::{self, Read};

use proptest::prelude::*;
use support::old_reader;
use utilify_csv::{
    ByteRecord, Error, ErrorKind, Limit, LineEnding, Position, QuoteStyle, ReadOptions, Reader,
    SliceReader, StringRecord, Terminator, WriteOptions, Writer, read,
};

/// Reads `data` in chunks of the given sizes (cycled), with an occasional
/// `Interrupted`.
struct Chunks<'a> {
    data: &'a [u8],
    sizes: Vec<usize>,
    i: usize,
    interrupted: bool,
}

impl<'a> Chunks<'a> {
    fn new(data: &'a [u8], sizes: &[usize]) -> Self {
        Chunks {
            data,
            sizes: if sizes.is_empty() {
                vec![1]
            } else {
                sizes.to_vec()
            },
            i: 0,
            interrupted: false,
        }
    }
}

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.interrupted && self.i % 3 == 1 {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.interrupted = false;
        let size = self.sizes[self.i % self.sizes.len()].max(1);
        self.i += 1;
        let n = size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Every record (as text) from a reader, stopping at the first error.
fn all_records<R: Read>(mut r: Reader<R>) -> Result<Vec<Vec<String>>, Error> {
    let mut out = Vec::new();
    let mut rec = StringRecord::new();
    while r.read_record(&mut rec)? {
        out.push(rec.iter().map(String::from).collect());
    }
    Ok(out)
}

fn all_byte_records<R: Read>(mut r: Reader<R>) -> Result<Vec<ByteRecord>, Error> {
    let mut out = Vec::new();
    let mut rec = ByteRecord::new();
    while r.read_byte_record(&mut rec)? {
        out.push(rec.clone());
    }
    Ok(out)
}

fn slice_byte_records(data: &[u8], opts: &ReadOptions) -> Result<Vec<ByteRecord>, Error> {
    let mut r = SliceReader::new(data, opts)?;
    let mut out = Vec::new();
    let mut rec = ByteRecord::new();
    while r.read_byte_record(&mut rec)? {
        out.push(rec.clone());
    }
    Ok(out)
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just(','),
            Just(';'),
            Just('"'),
            Just('\''),
            Just('\r'),
            Just('\n'),
            Just(' '),
            Just('\t'),
            Just('#'),
            Just('\u{feff}'),
            Just('\0'),
            Just('é'),
            Just('😀'),
            Just('a'),
            any::<char>(),
        ],
        0..40,
    )
    .prop_map(|c| c.into_iter().collect())
}

fn options() -> impl Strategy<Value = (ReadOptions, old_reader::Opts)> {
    (
        prop_oneof![
            Just(vec![',']),
            Just(vec![';', ',']),
            Just(vec!['\t']),
            Just(vec!['é']),
            Just(vec![]),
        ],
        prop_oneof![
            Just(Some('"')),
            Just(Some('\'')),
            Just(Some('😀')),
            Just(None)
        ],
        0u8..4,
        any::<[bool; 6]>(),
    )
        .prop_map(|(delims, quote, t, flags)| {
            let terminator = match t {
                0 => Terminator::CrLf,
                1 => Terminator::Any,
                2 => Terminator::Char('§'),
                _ => Terminator::Char('\n'),
            };
            let new = ReadOptions::RFC4180
                .delimiters(&delims)
                .quote(quote)
                .terminator(terminator)
                .flexible(flags[0])
                .lenient_quotes(flags[1])
                .allow_control_chars(flags[2])
                .strip_bom(flags[3])
                .ascii_only(flags[4])
                .skip_empty_lines(flags[5]);
            let old = old_reader::Opts {
                delimiters: delims,
                quote,
                terminator: match terminator {
                    Terminator::CrLf => old_reader::Terminator::CrLf,
                    Terminator::Any => old_reader::Terminator::Any,
                    Terminator::Char(c) => old_reader::Terminator::Char(c),
                    _ => unreachable!(),
                },
                flexible: flags[0],
                lenient_quotes: flags[1],
                allow_control_chars: flags[2],
                strip_bom: flags[3],
                ascii_only: flags[4],
                skip_empty_lines: flags[5],
            };
            (new, old)
        })
}

fn kind_name(k: &ErrorKind) -> String {
    let d = format!("{k:?}");
    d.split([' ', '{', '(']).next().unwrap().to_owned()
}

fn kind_found(k: &ErrorKind) -> Option<char> {
    match k {
        ErrorKind::UnexpectedAfterQuote { found } | ErrorKind::InvalidCharacter { found } => {
            Some(*found)
        }
        _ => None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    /// The streaming state machine agrees with the previous look-ahead
    /// reader: the same records, or the same error at the same place.
    #[test]
    fn agrees_with_the_previous_reader(text in text(), (new, old) in options()) {
        prop_assume!(new.validate().is_ok());
        let got = new.read(&text);
        let want = old_reader::read(&old, &text);
        match (got, want) {
            (Ok(a), Ok(b)) => prop_assert_eq!(a, b),
            (Err(e), Err(o)) => {
                let p = e.position().unwrap();
                prop_assert_eq!(kind_name(e.kind()), o.kind, "{:?} vs {:?}", e, o);
                prop_assert_eq!(kind_found(e.kind()), o.found);
                prop_assert_eq!(
                    (p.byte, p.line, p.column, p.record),
                    (o.offset as u64, o.line as u64, o.column as u64, o.record as u64)
                );
            }
            (a, b) => prop_assert!(false, "{:?} vs {:?}", a, b),
        }
    }

    /// Chunk boundaries anywhere (inside CR LF, a doubled quote, a UTF-8
    /// sequence or the BOM) change nothing, for text and byte reads.
    #[test]
    fn chunking_changes_nothing(
        text in text(),
        (opts, _) in options(),
        sizes in prop::collection::vec(1usize..7, 1..4),
    ) {
        prop_assume!(opts.validate().is_ok());
        let opts = opts.has_headers(false);
        let want = opts.read(&text);
        let got = all_records(Reader::new(Chunks::new(text.as_bytes(), &sizes), &opts).unwrap());
        prop_assert_eq!(&got, &want);
        let bytes = all_byte_records(Reader::new(Chunks::new(text.as_bytes(), &sizes), &opts).unwrap());
        prop_assert_eq!(bytes, slice_byte_records(text.as_bytes(), &opts));
    }

    /// Arbitrary bytes: byte reads agree across readers, text reads fail
    /// exactly where the input is not UTF-8 (or agree).
    #[test]
    fn arbitrary_bytes(data in prop::collection::vec(any::<u8>(), 0..64), (opts, _) in options(), sizes in prop::collection::vec(1usize..5, 1..3)) {
        prop_assume!(opts.validate().is_ok());
        let opts = opts.has_headers(false);
        let a = slice_byte_records(&data, &opts);
        let b = all_byte_records(Reader::new(Chunks::new(&data, &sizes), &opts).unwrap());
        prop_assert_eq!(&a, &b);
        let t = opts.read_bytes(&data);
        let c = all_records(Reader::new(Chunks::new(&data, &sizes), &opts).unwrap());
        prop_assert_eq!(&t, &c);
        if let Ok(s) = std::str::from_utf8(&data) {
            prop_assert_eq!(t, opts.read(s));
        }
        // LENIENT byte reads never fail (within the limits).
        prop_assert!(slice_byte_records(&data, &ReadOptions::LENIENT).is_ok());
    }

    /// The streaming writer gives what `write` gives, field by field or by
    /// records, for every quote style.
    #[test]
    fn writer_matches_write(
        recs in prop::collection::vec(prop::collection::vec(text(), 1..4), 0..5),
        style in 0u8..4,
        final_ending in any::<bool>(),
    ) {
        let style = [QuoteStyle::Necessary, QuoteStyle::Always, QuoteStyle::NonNumeric, QuoteStyle::Never][usize::from(style)];
        let opts = WriteOptions::RFC4180
            .allow_control_chars(true)
            .flexible(true)
            .quote_style(style)
            .final_line_ending(final_ending);
        let whole = opts.write(&recs);
        let mut w = Writer::new(Vec::new(), &opts).unwrap();
        let mut streamed = Ok(());
        for r in &recs {
            if let Err(e) = w.write_record(r) {
                streamed = Err(e);
                break;
            }
        }
        let out = w.into_inner();
        match whole {
            Ok(text) => {
                prop_assert!(streamed.is_ok());
                prop_assert_eq!(&String::from_utf8(out.unwrap()).unwrap(), &text);
                // Whatever the style, what is written reads back: Never
                // refuses what it cannot write.
                let back = ReadOptions::RFC4180.allow_control_chars(true).flexible(true).read(&text).unwrap();
                prop_assert_eq!(back, recs);
            }
            Err(e) => {
                prop_assert_eq!(e.kind(), &ErrorKind::NeedsQuotes);
                let streamed = streamed.unwrap_err();
                prop_assert_eq!(streamed.kind(), &ErrorKind::NeedsQuotes);
                // Sticky: the writer reports it again when finishing.
                prop_assert_eq!(out.unwrap_err().into_error(), streamed);
            }
        }
    }
}

#[test]
fn headers_and_records() {
    let input = "name,qty\r\nWidget,3\r\nGadget,4\r\n";
    let mut r = Reader::from_reader(input.as_bytes());
    assert_eq!(r.headers().unwrap().unwrap(), &["name", "qty"]);
    let rows: Vec<StringRecord> = r.records().collect::<Result<_, _>>().unwrap();
    assert_eq!(rows, [["Widget", "3"], ["Gadget", "4"]]);
    assert_eq!(rows[1].position(), Some(Position::new(20, 3, 1, 2, 0)));
    // Without headers, every record is a record.
    let opts = ReadOptions::RFC4180.has_headers(false);
    let mut r = Reader::new(input.as_bytes(), &opts).unwrap();
    assert!(r.headers().unwrap().is_none());
    assert_eq!(r.records().count(), 3);
    // An empty input has no header.
    let mut r = Reader::from_reader(&b""[..]);
    assert!(r.headers().unwrap().is_none());
    assert!(r.byte_records().next().is_none());
    // A header that is not UTF-8: bytes work, text says where.
    let mut r = Reader::from_reader(&b"a,\xff\r\n1,2\r\n"[..]);
    assert_eq!(
        r.byte_headers().unwrap().unwrap().get(1),
        Some(&b"\xff"[..])
    );
    let e = r.headers().unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
    assert_eq!(e.position().unwrap().field, 1);
}

#[test]
fn comments() {
    let opts = ReadOptions::RFC4180.comment(Some('#')).has_headers(false);
    assert_eq!(
        opts.read("#x\r\na,#b\r\n# \"unterminated\r\n#\r\nc,d")
            .unwrap(),
        [["a", "#b"], ["c", "d"]]
    );
    // The comment line is not a record and holds no data: control
    // characters and bare LF are ignored in it.
    assert_eq!(opts.read("#\0\n\r\na,b").unwrap(), [["a", "b"]]);
    let any = opts.clone().terminator(Terminator::Any);
    assert_eq!(any.read("#c\ra\n#d\r\nb").unwrap(), [["a"], ["b"]]);
    // A comment at the end without a terminator.
    assert_eq!(opts.read("a\r\n#end").unwrap(), [["a"]]);
    // Record indexes skip comments.
    let e = opts.read("#c\r\na\r\n\"").unwrap_err();
    assert_eq!(e.position().unwrap().record, 1);
    assert_eq!(e.position().unwrap().line, 3);
    // The comment character cannot be structural.
    for bad in [
        ReadOptions::RFC4180.comment(Some(',')),
        ReadOptions::RFC4180.comment(Some('"')),
        ReadOptions::RFC4180.comment(Some('\n')),
    ] {
        assert!(matches!(
            bad.validate().unwrap_err().kind(),
            ErrorKind::InvalidOptions { .. }
        ));
    }
}

#[test]
fn field_count_errors_are_recoverable() {
    let input = "a,b\r\n1\r\n2,3\r\n";
    let mut r = Reader::new(input.as_bytes(), &ReadOptions::RFC4180.has_headers(false)).unwrap();
    let mut rec = StringRecord::new();
    assert!(r.read_record(&mut rec).unwrap());
    let e = r.read_record(&mut rec).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    );
    assert_eq!(e.position(), Some(Position::new(5, 2, 1, 1, 1)));
    assert!(r.read_record(&mut rec).unwrap());
    assert_eq!(rec, ["2", "3"]);
    assert_eq!(rec.position().unwrap().record, 2);
    assert!(!r.read_record(&mut rec).unwrap());
    // Other errors end the reader.
    let mut r = Reader::new(
        &b"a\"\r\nb\r\n"[..],
        &ReadOptions::RFC4180.has_headers(false),
    )
    .unwrap();
    let e = r.read_record(&mut rec).unwrap_err();
    assert!(r.is_done());
    // Sticky: every later read reports it again; the iterator stops.
    assert_eq!(r.read_record(&mut rec).unwrap_err(), e);
    assert_eq!(r.records().count(), 1);
}

#[test]
fn record_and_field_limits() {
    let opts = ReadOptions::RFC4180.has_headers(false).flexible(true);
    // Exactly at the record limit (terminator included), then one over.
    let text = "abc,d\r\nxy\r\n";
    assert!(opts.clone().max_record_len(7).read(text).is_ok());
    let e = opts.clone().max_record_len(6).read(text).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::LimitExceeded {
            limit: Limit::RecordLen,
            max: 6
        }
    );
    assert_eq!(e.position().unwrap().byte, 6);
    // Fields: a flood of delimiters stops at the limit.
    let flood = ",".repeat(1 << 21);
    let e = opts.read(&flood).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::LimitExceeded {
            limit: Limit::Fields,
            max: 1 << 20
        }
    );
    assert_eq!(e.position().unwrap().byte, (1 << 20) - 1);
    assert_eq!(
        opts.clone().max_fields(3).read("a,b,c").unwrap(),
        [["a", "b", "c"]]
    );
    assert!(opts.clone().max_fields(2).read("a,b,c").is_err());
    // Comment lines and skipped empty lines are not records.
    let skip = opts
        .clone()
        .comment(Some('#'))
        .terminator(Terminator::Any)
        .skip_empty_lines(true)
        .max_record_len(2);
    let long_comment = format!("#{}\n\n\n\na\n", "x".repeat(1000));
    assert_eq!(skip.read(&long_comment).unwrap(), [["a"]]);
    // The streaming reader holds at most one record: a long input of short
    // records reads with a small limit.
    let many = "a,b\r\n".repeat(100_000);
    let r = Reader::new(many.as_bytes(), &opts.clone().max_record_len(5)).unwrap();
    assert_eq!(all_records(r).unwrap().len(), 100_000);
}

#[test]
fn positions_across_chunks() {
    // A CR LF, a UTF-8 sequence and a doubled quote split over 1-byte
    // reads still give the slice reader's positions.
    let text = "\u{feff}é,\"a\"\"b\"\r\n😀,x\"\r\n";
    let opts = ReadOptions::RFC4180.has_headers(false);
    let want = opts.read(text).unwrap_err();
    let got =
        all_records(Reader::new(Chunks::new(text.as_bytes(), &[1]), &opts).unwrap()).unwrap_err();
    assert_eq!(got, want);
    assert_eq!(want.position(), Some(Position::new(20, 2, 4, 1, 1)));
    // Invalid UTF-8 in a text read is reported where it starts.
    let e =
        all_records(Reader::new(Chunks::new(b"ab,c\xe2\x82", &[1]), &opts).unwrap()).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
    assert_eq!(e.position(), Some(Position::new(4, 1, 5, 0, 1)));
    // A byte read keeps it as data.
    let r =
        all_byte_records(Reader::new(Chunks::new(b"ab,c\xe2\x82", &[1]), &opts).unwrap()).unwrap();
    assert_eq!(r[0].get(1), Some(&b"c\xe2\x82"[..]));
}

#[test]
fn io_errors_are_wrapped() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("disk on fire"))
        }
    }
    let mut r = Reader::from_reader(Broken);
    let e = r.read_record(&mut StringRecord::new()).unwrap_err();
    assert!(e.is_io());
    assert_eq!(e.kind(), &ErrorKind::Io(io::ErrorKind::Other));
    use std::error::Error as _;
    assert_eq!(e.source().unwrap().to_string(), "disk on fire");
    let io: io::Error = e.into();
    assert_eq!(io.to_string(), "disk on fire");
    // Other errors become InvalidData.
    let io: io::Error = read("\"").unwrap_err().into();
    assert_eq!(io.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn quote_styles() {
    let w = |style| {
        WriteOptions::RFC4180.quote_style(style).write(&[[
            "1",
            "-2.5e3",
            "",
            "x",
            ".5",
            "1.",
            "+",
            "1e",
            "\u{feff}7",
        ]])
    };
    assert_eq!(
        w(QuoteStyle::Necessary).unwrap(),
        "1,-2.5e3,,x,.5,1.,+,1e,\"\u{feff}7\"\r\n"
    );
    assert_eq!(
        w(QuoteStyle::NonNumeric).unwrap(),
        "1,-2.5e3,\"\",\"x\",.5,1.,\"+\",\"1e\",\"\u{feff}7\"\r\n"
    );
    assert_eq!(
        w(QuoteStyle::Always).unwrap(),
        "\"1\",\"-2.5e3\",\"\",\"x\",\".5\",\"1.\",\"+\",\"1e\",\"\u{feff}7\"\r\n"
    );
    // Never: refused rather than written ambiguously (U+FEFF too).
    let e = w(QuoteStyle::Never).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::NeedsQuotes);
    assert_eq!(e.position().unwrap().field, 8);
    assert_eq!(
        WriteOptions::RFC4180
            .quote_style(QuoteStyle::Never)
            .write(&[["a", "b c"], ["", ""]])
            .unwrap(),
        "a,b c\r\n,\r\n"
    );
    for f in ["a,b", "a\"b", "a\nb", "a\rb"] {
        assert!(
            WriteOptions::RFC4180
                .quote_style(QuoteStyle::Never)
                .write(&[[f]])
                .is_err(),
            "{f:?}"
        );
    }
    // A field starting with U+FEFF is always quoted, so a BOM-stripping
    // reader keeps it: at the start of the output and anywhere else.
    let out = utilify_csv::write(&[["\u{feff}a", "\u{feff}"], ["b", "\u{feff}c"]]).unwrap();
    assert_eq!(
        read(&out).unwrap(),
        [["\u{feff}a", "\u{feff}"], ["b", "\u{feff}c"]]
    );
}

#[test]
fn writer_field_by_field() {
    let mut w = Writer::new(Vec::new(), &WriteOptions::RFC4180.flexible(true)).unwrap();
    // A lone empty field is quoted only once the record ends with it.
    w.write_field("").unwrap();
    w.end_record().unwrap();
    w.write_field("").unwrap();
    w.write_field("").unwrap();
    w.end_record().unwrap();
    assert_eq!(w.into_inner().unwrap(), b"\"\"\r\n,\r\n".to_vec());
    // Field counts: one too many is refused before it is written, and the
    // error is sticky (end_record, flush and into_inner report it too).
    let mut w = Writer::from_writer(Vec::new());
    w.write_record(["a", "b"]).unwrap();
    let e = w.write_record(["1", "2", "3"]).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 3
        }
    );
    assert_eq!(e.position().unwrap().record, 1);
    assert_eq!(w.end_record().unwrap_err(), e);
    assert_eq!(w.flush().unwrap_err(), e);
    assert_eq!(w.into_inner().unwrap_err().into_error(), e);
    // Too few is refused before the record is ended (no line written).
    let mut w = Writer::from_writer(Vec::new());
    w.write_record(["a", "b"]).unwrap();
    let e = w.write_record(["x"]).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    );
    assert_eq!(w.end_record().unwrap_err(), e);
    assert_eq!(w.write_record(["c", "d"]).unwrap_err(), e);
    // Without a final line ending, each ending comes before the next record.
    let opts = WriteOptions::RFC4180
        .final_line_ending(false)
        .line_ending(LineEnding::Lf);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    w.write_record(["a"]).unwrap();
    w.write_record([""]).unwrap();
    assert_eq!(w.into_inner().unwrap(), b"a\n\"\"".to_vec());
    // Bytes that are not UTF-8 pass through.
    let mut w = Writer::from_writer(Vec::new());
    w.write_record([&b"\xff,"[..], b"ok"]).unwrap();
    assert_eq!(w.into_inner().unwrap(), b"\"\xff,\",ok\r\n".to_vec());
    // Options are checked up front.
    assert!(Writer::new(Vec::new(), &WriteOptions::RFC4180.quote(',')).is_err());
}

#[test]
fn writer_streams_in_bounded_memory() {
    /// Counts what it is given, and the largest single write.
    struct Count(usize, usize);
    impl io::Write for Count {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0 += b.len();
            self.1 = self.1.max(b.len());
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut w = Writer::from_writer(Count(0, 0));
    for i in 0..100_000 {
        w.write_record([i.to_string().as_str(), "x"]).unwrap();
    }
    let c = w.into_inner().unwrap();
    assert_eq!(
        c.0,
        100_000 * 4 + 10 + 90 * 2 + 900 * 3 + 9_000 * 4 + 90_000 * 5
    );
    assert!(c.1 < 9 << 10, "a write of {} bytes", c.1);
}

#[test]
fn write_into_and_fmt() {
    let mut s = String::from("> ");
    WriteOptions::RFC4180
        .write_into(&mut s, &[["a", "b"]])
        .unwrap();
    assert_eq!(s, "> a,b\r\n");
    let mut f = String::new();
    WriteOptions::RFC4180
        .write_fmt(&mut f, &[["x,y"], ["z"]])
        .unwrap();
    assert_eq!(f, "\"x,y\"\r\nz\r\n");
}

#[test]
fn records_api() {
    let mut r = ByteRecord::from(vec!["a", "bc", ""]);
    assert_eq!(r.len(), 3);
    assert_eq!(r.iter().rev().collect::<Vec<_>>(), [&b""[..], b"bc", b"a"]);
    r.truncate(1);
    assert_eq!(r, ByteRecord::from(vec!["a"]));
    let s = StringRecord::try_from(ByteRecord::from(vec!["é", "x"])).unwrap();
    assert_eq!(s.as_str(), "éx");
    assert!(StringRecord::try_from(ByteRecord::from(vec![&b"\xff"[..]])).is_err());
    let back: ByteRecord = s.clone().into();
    assert_eq!(back.as_slice(), "éx".as_bytes());
    let collected: StringRecord = ["p", "q"].into_iter().collect();
    assert_eq!(collected, vec!["p", "q"]);
    assert_eq!(format!("{collected:?}"), "StringRecord([\"p\", \"q\"])");
    fn traits<T: Send + Sync + Clone + Eq + std::hash::Hash + Default + std::fmt::Debug>() {}
    traits::<ByteRecord>();
    traits::<StringRecord>();
    fn send<T: Send + Sync>() {}
    send::<Reader<&[u8]>>();
    send::<Writer<Vec<u8>>>();
    send::<SliceReader<'static>>();
    send::<Error>();
}
