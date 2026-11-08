//! Separator strings (`ReadOptions::delimiter_str` / `terminator_str`,
//! `WriteOptions::delimiter_str` / `line_ending_str`), the lone empty
//! field option (`WriteOptions::quote_lone_empty_field`) and ragged
//! writing (`WriteOptions::flexible`).
//!
//! Separator strings are not in RFC 4180; the reading rule tested here is
//! the documented one (`ReadOptions`, "Separator strings"): left to right,
//! a field or record ends where the first complete separator starts.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};

use proptest::prelude::*;
use utilify_csv::{
    ByteRecord, Error, ErrorKind, Limit, LineEnding, QuoteStyle, ReadOptions, Reader, SliceReader,
    Terminator, WriteOptions, Writer,
};

fn strs(rows: &[Vec<String>]) -> Vec<Vec<&str>> {
    rows.iter()
        .map(|r| r.iter().map(String::as_str).collect())
        .collect()
}

fn seps(d: &str, t: &str) -> ReadOptions {
    ReadOptions::RFC4180.delimiter_str(d).terminator_str(t)
}

// ---- reading ------------------------------------------------------------

#[test]
fn string_delimiter_with_crlf() {
    let opts = ReadOptions::RFC4180.delimiter_str("||");
    let rows = opts.read("a||b||c\r\n1||2||3\r\n").unwrap();
    assert_eq!(rows, [["a", "b", "c"], ["1", "2", "3"]]);
    assert_eq!(opts.delimiter_chars(), &[] as &[char]);
    assert_eq!(opts.delimiter_string(), Some("||"));
}

#[test]
fn string_terminator_with_char_delimiter() {
    let opts = ReadOptions::RFC4180.terminator_str(";;");
    let rows = opts.read("a,b;;c,d;;").unwrap();
    assert_eq!(rows, [["a", "b"], ["c", "d"]]);
    // CR and LF are data with a terminator string, as with `Terminator::Char`.
    let rows = opts.read("a\r\nb,c;;").unwrap();
    assert_eq!(rows, [["a\r\nb", "c"]]);
    assert_eq!(opts.terminator_string(), Some(";;"));
}

#[test]
fn both_strings() {
    let opts = seps("||", ";;").flexible(true);
    assert_eq!(
        opts.read("a||b;;c||\"d;;||\"\"e\"\"\";;").unwrap(),
        [["a", "b"], ["c", "d;;||\"e\""]]
    );
    // No final terminator.
    assert_eq!(opts.read("a||b;;c").unwrap(), [vec!["a", "b"], vec!["c"]]);
    // An empty record and empty fields.
    assert_eq!(
        opts.read("||;;;;x;;").unwrap(),
        [vec!["", ""], vec![""], vec!["x"]]
    );
}

#[test]
fn partial_matches_are_data() {
    let opts = ReadOptions::RFC4180.delimiter_str("||").flexible(true);
    assert_eq!(opts.read("a|b||c").unwrap(), [["a|b", "c"]]);
    // Leftmost: `a|||b` is `a` then `|b`.
    assert_eq!(opts.read("a|||b").unwrap(), [["a", "|b"]]);
    assert_eq!(opts.read("a||||b").unwrap(), [["a", "", "b"]]);
    // A partial match at the end of a record and of the input.
    assert_eq!(opts.read("a|\r\nb|").unwrap(), [["a|"], ["b|"]]);
    // A self-overlapping delimiter.
    let xyx = ReadOptions::RFC4180.delimiter_str("xyx");
    assert_eq!(xyx.read("xyxyx").unwrap(), [["", "yx"]]);
    assert_eq!(xyx.read("axyxyxb").unwrap(), [["a", "yxb"]]);
    // Failure links: `<eo` then `<eor>`.
    let eor = ReadOptions::RFC4180
        .delimiters(&[',', ';'])
        .terminator_str("<eor>")
        .flexible(true);
    assert_eq!(
        eor.read("a,b;c<eor>d<eo<eor>").unwrap(),
        [vec!["a", "b", "c"], vec!["d<eo"]]
    );
}

#[test]
fn overlapping_delimiter_and_terminator() {
    // Neither contains the other, but they overlap: the leftmost wins.
    let opts = seps("ab", "bc").flexible(true);
    assert_eq!(opts.read("abc").unwrap(), [["", "c"]]);
    assert_eq!(opts.read("xbcab").unwrap(), [vec!["x"], vec!["", ""]]);
    // Two strings sharing a prefix.
    let opts = seps("<d>", "<t>").flexible(true);
    assert_eq!(
        opts.read("a<d>b<t>c<<d><<t>").unwrap(),
        [vec!["a", "b"], vec!["c<", "<"]]
    );
}

#[test]
fn non_ascii_separators() {
    let opts = seps("→→", "¶\n").flexible(true);
    assert_eq!(
        opts.read("é→→\"ü→→\"¶\nz→¶").unwrap(),
        [vec!["é", "ü→→"], vec!["z→¶"]]
    );
}

#[test]
fn quoted_fields_and_after_quote() {
    let opts = ReadOptions::RFC4180.delimiter_str("||");
    assert_eq!(opts.read("\"a||b\"||\"\"\r\n").unwrap(), [["a||b", ""]]);
    // After a closing quote, a partial separator is an error ...
    let err = opts.read("\"a\"|x||b\r\n").unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::UnexpectedAfterQuote { found: '|' });
    let at = err.position().unwrap();
    assert_eq!((at.byte, at.column, at.field), (3, 4, 0));
    // ... or data with lenient quotes.
    let lenient = opts.clone().lenient_quotes(true);
    assert_eq!(lenient.read("\"a\"|x||b\r\n").unwrap(), [["a|x", "b"]]);
    // A quote inside an unquoted field after a partial separator.
    let err = opts.read("a|\"||b\r\n").unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::QuoteInUnquotedField);
    assert_eq!(err.position().unwrap().byte, 2);
}

#[test]
fn terminator_any_with_string_delimiter() {
    let opts = ReadOptions::RFC4180
        .delimiter_str("::")
        .terminator(Terminator::Any)
        .flexible(true);
    assert_eq!(
        opts.read("a::b\nc:\r\nd::e\r").unwrap(),
        [vec!["a", "b"], vec!["c:"], vec!["d", "e"]]
    );
}

#[test]
fn empty_lines_and_comments() {
    let opts = seps(",,", ";;").flexible(true);
    assert_eq!(
        opts.read("a;;;;b;;").unwrap(),
        [vec!["a"], vec![""], vec!["b"]]
    );
    let skip = opts.clone().skip_empty_lines(true);
    assert_eq!(skip.read("a;;;;b;;").unwrap(), [["a"], ["b"]]);
    // A comment line ends at the first terminator string; separators in
    // it are not data.
    let commented = opts.comment(Some('#'));
    assert_eq!(
        commented.read("#x,,y;z;;a,,b;;#;;c;;").unwrap(),
        [vec!["a", "b"], vec!["c"]]
    );
}

#[test]
fn control_characters_in_separators() {
    let opts = ReadOptions::RFC4180.delimiter_str("\t\t");
    assert_eq!(opts.read("a\t\tb\r\n").unwrap(), [["a", "b"]]);
    // Inside quotes a separator character is structural, so allowed.
    assert_eq!(opts.read("\"a\tb\"\t\tc\r\n").unwrap(), [["a\tb", "c"]]);
    // Unquoted, a lone TAB is field data, which RFC 4180 excludes.
    let err = opts.read("a\tb\t\tc\r\n").unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::InvalidCharacter { found: '\t' });
    assert_eq!(err.position().unwrap().byte, 1);
    let allowed = opts.allow_control_chars(true);
    assert_eq!(allowed.read("a\tb\t\tc\r\n").unwrap(), [["a\tb", "c"]]);
}

#[test]
fn limits_and_positions() {
    let opts = seps("||", ";;").max_fields(2);
    let err = opts.read("a||b||c;;").unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::LimitExceeded {
            limit: Limit::Fields,
            max: 2
        }
    );
    // At the first character of the delimiter that would start field 3.
    assert_eq!(err.position().unwrap().byte, 4);
    // Field counts.
    let err = seps("||", ";;").read("a||b;;c;;").unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    );
    // The record length includes the terminator string.
    let opts = seps("||", ";;").max_record_len(6);
    assert_eq!(
        opts.read("ab||c;;").unwrap_err().position().unwrap().byte,
        6
    );
    assert_eq!(opts.read("a||c;;").unwrap(), [["a", "c"]]);
}

#[test]
fn slice_reader_borrows_and_headers() {
    let opts = seps("||", ";;");
    let mut r = SliceReader::from_str("id||name;;1||Ada;;", &opts).unwrap();
    assert_eq!(r.headers().unwrap().unwrap(), &["id", "name"]);
    let rec: Vec<_> = r.records().map(Result::unwrap).collect();
    assert_eq!(rec, [["1", "Ada"]]);
}

#[test]
fn reader_options_setters() {
    let o = ReadOptions::RFC4180;
    assert_eq!(o.clone().delimiter_str(";"), o.clone().delimiter(';'));
    assert_eq!(o.clone().delimiter_str(""), o.clone().delimiters(&[]));
    assert_eq!(o.clone().delimiter_str("ab").delimiter(','), o.clone());
    assert_eq!(
        o.clone().terminator_str("\r\n"),
        o.clone().terminator(Terminator::CrLf)
    );
    assert_eq!(
        o.clone().terminator_str("\n"),
        o.clone().terminator(Terminator::Char('\n'))
    );
    // A later `terminator` replaces a string; equality and hashing ignore
    // the replaced string.
    let back = o.clone().terminator_str(";;").terminator(Terminator::CrLf);
    assert_eq!(back.terminator_string(), None);
    assert_eq!(back, o);
    let hash = |o: &ReadOptions| {
        let mut h = DefaultHasher::new();
        o.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash(&back), hash(&o));
    assert_ne!(o.clone().terminator_str(";;"), o);
}

#[test]
fn reader_validation() {
    let invalid = |o: ReadOptions| {
        let e = o.validate().unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::InvalidOptions { .. }), "{e}");
        assert!(SliceReader::new(b"", &o).is_err());
    };
    let o = ReadOptions::RFC4180;
    invalid(o.clone().terminator_str(""));
    invalid(o.clone().delimiter_str("a\"b"));
    invalid(o.clone().terminator_str("\";"));
    invalid(o.clone().delimiter_str("#|").comment(Some('#')));
    invalid(o.clone().terminator_str(";#").comment(Some('#')));
    invalid(o.clone().delimiter_str("\u{feff}x"));
    invalid(o.clone().terminator_str("x\u{feff}"));
    // Strings that contain one another.
    invalid(seps("||", "||"));
    invalid(seps("|", "||").delimiter_str("ab").terminator_str("xaby"));
    invalid(seps("abc", "b"));
    // A single-character delimiter inside the terminator string.
    invalid(o.clone().terminator_str(",;"));
    // A delimiter string holding a terminator character.
    invalid(o.clone().delimiter_str("|\r"));
    invalid(o.clone().delimiter_str("|\n").terminator(Terminator::Any));
    invalid(
        o.clone()
            .delimiter_str("|§")
            .terminator(Terminator::Char('§')),
    );
    // Fine: U+FEFF when the BOM is kept; CR in a delimiter string with a
    // terminator string.
    assert!(
        o.clone()
            .delimiter_str("\u{feff}x")
            .strip_bom(false)
            .validate()
            .is_ok()
    );
    assert!(seps("|\r", ";;").validate().is_ok());
}

/// Reads `data` in chunks of the given sizes (cycled).
struct Chunks<'a> {
    data: &'a [u8],
    sizes: Vec<usize>,
    i: usize,
}

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = self.sizes[self.i % self.sizes.len()].max(1);
        self.i += 1;
        let n = size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

type Outcome = (Vec<ByteRecord>, Option<Error>);

fn read_slice(data: &[u8], opts: &ReadOptions) -> Outcome {
    let mut r = SliceReader::new(data, opts).unwrap();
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

fn read_chunked(data: &[u8], opts: &ReadOptions, sizes: &[usize]) -> Outcome {
    let chunks = Chunks {
        data,
        sizes: if sizes.is_empty() {
            vec![1]
        } else {
            sizes.to_vec()
        },
        i: 0,
    };
    let mut r = Reader::new(chunks, opts).unwrap();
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

/// The documented rule, for input without quotes: left to right, a field
/// ends where the delimiter starts, a record where the terminator starts.
fn reference_split(text: &str, d: &str, t: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut rest = text;
    let mut open = false;
    while let Some(c) = rest.chars().next() {
        open = true;
        if rest.starts_with(d) {
            row.push(core::mem::take(&mut field));
            rest = &rest[d.len()..];
        } else if rest.starts_with(t) {
            row.push(core::mem::take(&mut field));
            rows.push(core::mem::take(&mut row));
            rest = &rest[t.len()..];
            open = false;
        } else {
            field.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if open {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Separator strings over a small alphabet, so that they overlap often.
fn sep_pair() -> impl Strategy<Value = (String, String)> {
    ("[ab|;\t]{1,4}", "[ab|;\n\t]{1,4}").prop_filter("valid", |(d, t)| {
        d.chars().count() > 1
            && t.chars().count() > 1
            && t != "\r\n"
            && !d.contains(t.as_str())
            && !t.contains(d.as_str())
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn reading_follows_the_documented_rule(
        (d, t) in sep_pair(),
        text in "[ab|;\nc]{0,40}",
    ) {
        let opts = seps(&d, &t).quote(None).flexible(true).allow_control_chars(true);
        let rows = opts.read(&text).unwrap();
        prop_assert_eq!(rows, reference_split(&text, &d, &t));
    }

    #[test]
    fn chunking_does_not_matter(
        (d, t) in sep_pair(),
        data in proptest::collection::vec(
            prop_oneof![
                Just(b'a'), Just(b'b'), Just(b'|'), Just(b';'), Just(b'\n'),
                Just(b'"'), Just(b'#'), Just(b'\t'), Just(0xC3), Just(0xA9), any::<u8>()
            ],
            0..60,
        ),
        sizes in proptest::collection::vec(1usize..7, 0..4),
        lenient in any::<bool>(),
        flexible in any::<bool>(),
        comment in any::<bool>(),
        max_fields in 1usize..6,
    ) {
        let opts = seps(&d, &t)
            .lenient_quotes(lenient)
            .flexible(flexible)
            .comment(comment.then_some('#'))
            .max_fields(max_fields)
            .max_record_len(30)
            .has_headers(false);
        let slice = read_slice(&data, &opts);
        prop_assert_eq!(&slice, &read_chunked(&data, &opts, &sizes));
        prop_assert_eq!(&slice, &read_chunked(&data, &opts, &[1]));
        // Char delimiters with a terminator string, and a delimiter string
        // with CR LF.
        let mixed = ReadOptions::RFC4180.delimiter('b').terminator_str(&t.replace('b', "a"));
        if mixed.validate().is_ok() {
            prop_assert_eq!(read_slice(&data, &mixed), read_chunked(&data, &mixed, &sizes));
        }
        let crlf = ReadOptions::LENIENT.delimiter_str(&d);
        prop_assert_eq!(read_slice(&data, &crlf), read_chunked(&data, &crlf, &sizes));
    }

    #[test]
    fn written_records_read_back(
        (d, t) in sep_pair(),
        rows in proptest::collection::vec(
            proptest::collection::vec("[ab|;\n\"\t]{0,5}", 1..4),
            0..5,
        ),
        style in 0u8..3,
        lone_empty in any::<bool>(),
        final_ending in any::<bool>(),
    ) {
        let w = WriteOptions::RFC4180
            .delimiter_str(&d)
            .line_ending_str(&t)
            .flexible(true)
            .quote_lone_empty_field(lone_empty)
            .final_line_ending(final_ending)
            .quote_style([QuoteStyle::Necessary, QuoteStyle::Always, QuoteStyle::NonNumeric][usize::from(style)]);
        let r = seps(&d, &t).flexible(true);
        // Control characters are refused unless they occur in a separator
        // (then quoted).
        let w = match w.write(&rows) {
            Ok(out) => {
                prop_assert_eq!(r.read(&out).unwrap(), rows.clone());
                w
            }
            Err(e) => {
                prop_assert_eq!(e.kind(), &ErrorKind::InvalidOutputCharacter { found: '\t' });
                prop_assert!(!d.contains('\t') && !t.contains('\t'));
                w.allow_control_chars(true)
            }
        };
        let r = r.allow_control_chars(true);
        let out = w.write(&rows).unwrap();
        prop_assert_eq!(r.read(&out).unwrap(), rows.clone());
        // `Never` writes the same records or refuses them; what it writes
        // reads back.
        if let Ok(out) = w.quote_style(QuoteStyle::Never).write(&rows) {
            prop_assert_eq!(r.read(&out).unwrap(), rows.clone());
        }
        // Also with CRLF as the line ending.
        let crlf = w.line_ending(LineEnding::CrLf).allow_control_chars(true);
        if crlf.validate().is_ok() {
            let out = crlf.write(&rows).unwrap();
            let r = ReadOptions::RFC4180
                .delimiter_str(&d)
                .flexible(true)
                .allow_control_chars(true);
            prop_assert_eq!(r.read(&out).unwrap(), rows);
        }
    }
}

// ---- writing ------------------------------------------------------------

#[test]
fn writer_quotes_exactly_what_needs_it() {
    let w = WriteOptions::RFC4180.delimiter_str("||");
    let one = |f: &str| w.write(&[[f, "x"]]).unwrap();
    assert_eq!(one("a|b"), "a|b||x\r\n");
    assert_eq!(one("a||b"), "\"a||b\"||x\r\n");
    // `a|` then `||` would read as `a` then `|x`.
    assert_eq!(one("a|"), "\"a|\"||x\r\n");
    assert_eq!(one("|a"), "|a||x\r\n");
    // `x,` then `, ` holds `, ` only where the delimiter starts.
    let comma_space = WriteOptions::RFC4180.delimiter_str(", ");
    assert_eq!(comma_space.write(&[["x,", "y"]]).unwrap(), "x,, y\r\n");
    assert_eq!(
        comma_space.write(&[["x, z", "y"]]).unwrap(),
        "\"x, z\", y\r\n"
    );
    // The line ending's start, completed by the delimiter or itself.
    let w = WriteOptions::RFC4180
        .delimiter_str("ab")
        .line_ending_str("bc");
    assert_eq!(w.write(&[["a", "c"]]).unwrap(), "\"a\"abcbc");
    let w = WriteOptions::RFC4180
        .delimiter_str("xyx")
        .line_ending_str(";;");
    // `xy` then `xyx` would read as `` then `yxyx…`; `x` then `xyx` reads
    // back (the delimiter is found at the second `x`).
    assert_eq!(
        w.write(&[["xy", "1"], ["x", "2"]]).unwrap(),
        "\"xy\"xyx1;;xxyx2;;"
    );
    // A field ending with `;` could be followed by the line ending `;;`
    // (the writer does not know which separator comes next).
    let w = WriteOptions::RFC4180.line_ending_str(";;");
    assert_eq!(w.write(&[["a;", "b"]]).unwrap(), "\"a;\",b;;");
    // Control characters that occur in a separator are quoted (and
    // allowed); others are refused.
    let tabs = WriteOptions::RFC4180.delimiter_str("\t\t");
    assert_eq!(tabs.write(&[["a\tb", "c"]]).unwrap(), "\"a\tb\"\t\tc\r\n");
    assert!(tabs.write(&[["a\x01"]]).is_err());
    // Never refuses a field that would need quotes.
    let never = WriteOptions::RFC4180
        .delimiter_str("||")
        .quote_style(QuoteStyle::Never);
    assert_eq!(
        never.write(&[["a|"]]).unwrap_err().kind(),
        &ErrorKind::NeedsQuotes
    );
    assert_eq!(never.write(&[["a|b"]]).unwrap(), "a|b\r\n");
}

#[cfg(feature = "tokio")]
#[test]
fn async_writer_scans_in_pieces() {
    use utilify_csv::tokio::AsyncWriter;

    // The async writer scans a field in 8 KiB pieces: a delimiter string
    // across a piece boundary is still found.
    let w = WriteOptions::RFC4180
        .delimiter_str("ab")
        .line_ending_str(";;");
    let field = format!("{}ab{}", "x".repeat(8191), "x".repeat(10));
    let sync = w.write(&[[field.as_str(), "y"]]).unwrap();
    assert!(sync.starts_with("\"x"));
    let out = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut a = AsyncWriter::new(Vec::new(), &w).unwrap();
            a.write_record([field.as_str(), "y"]).await.unwrap();
            a.into_inner().await.unwrap()
        });
    assert_eq!(out, sync.as_bytes());
    assert_eq!(
        seps("ab", ";;").read(&sync).unwrap(),
        [[field.as_str(), "y"]]
    );
}

#[test]
fn writer_options_setters() {
    let o = WriteOptions::RFC4180;
    assert_eq!(o.delimiter_str(";"), o.delimiter(';'));
    assert_eq!(o.line_ending_str("\r\n"), o.line_ending(LineEnding::CrLf));
    assert_eq!(o.line_ending_str("\n"), o.line_ending(LineEnding::Lf));
    assert_eq!(o.line_ending_str("§"), o.line_ending(LineEnding::Char('§')));
    assert_eq!(o.delimiter_str("ab").delimiter(','), o);
    assert_eq!(o.line_ending_str(";;").line_ending(LineEnding::CrLf), o);
    assert_eq!(o.delimiter_string(), ",");
    assert_eq!(o.line_ending_string(), "\r\n");
    let s = o.delimiter_str("||").line_ending_str("<eor>");
    assert_eq!(
        (s.delimiter_string(), s.line_ending_string()),
        ("||", "<eor>")
    );
    assert_eq!(s.delimiter_char(), '|');
    assert_eq!(s.record_line_ending(), LineEnding::Char('<'));
    // Equal settings compare equal, whatever was set before.
    assert_eq!(o.delimiter(';').delimiter_str("||"), o.delimiter_str("||"));
    assert_eq!(
        o.line_ending(LineEnding::Lf).line_ending_str(";;"),
        o.line_ending_str(";;")
    );
    // The setters are `const`.
    const PIPES: WriteOptions = WriteOptions::RFC4180
        .delimiter_str("||")
        .line_ending_str(";;");
    assert_eq!(PIPES.write(&[["a", "b"]]).unwrap(), "a||b;;");
    // The length limit.
    let max = "x".repeat(WriteOptions::MAX_SEPARATOR_LEN);
    assert!(o.delimiter_str(&max).validate().is_ok());
    assert!(o.line_ending_str(&max).validate().is_ok());
    let over = "x".repeat(WriteOptions::MAX_SEPARATOR_LEN + 1);
    assert!(o.delimiter_str(&over).validate().is_err());
    assert!(o.line_ending_str(&over).validate().is_err());
    assert!(Writer::new(Vec::new(), &o.delimiter_str("")).is_err());
    assert!(o.line_ending_str("").write(&[["a"]]).is_err());
}

#[test]
fn writer_validation() {
    let invalid = |o: WriteOptions| {
        let e = o.validate().unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::InvalidOptions { .. }), "{e}");
    };
    let o = WriteOptions::RFC4180;
    invalid(o.delimiter_str("a\"b"));
    invalid(o.line_ending_str(";\""));
    invalid(o.delimiter_str("|\n"));
    invalid(o.delimiter_str("||").line_ending_str("||"));
    invalid(o.delimiter_str("||").line_ending_str("a||"));
    invalid(o.delimiter_str("a||").line_ending_str("||"));
    invalid(o.delimiter(';').line_ending_str(";;"));
    invalid(o.delimiter_str("\u{feff}|"));
    invalid(o.line_ending_str("\u{feff};"));
    // A quote set after a delimiter string is checked against it, not
    // against the unused delimiter character.
    assert!(o.delimiter_str("||").quote(',').validate().is_ok());
    // Existing single-character checks are unchanged.
    invalid(o.delimiter('"'));
    invalid(o.delimiter('\n'));
    invalid(o.line_ending(LineEnding::Char(',')));
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_with_separator_strings() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_csv::codec::CsvCodec;

    let r = seps("||", ";;");
    let w = WriteOptions::RFC4180
        .delimiter_str("||")
        .line_ending_str(";;");
    let mut codec = CsvCodec::new(&r, &w).unwrap();
    let mut buf = BytesMut::new();
    codec.encode(["a|", "b;;"], &mut buf).unwrap();
    assert_eq!(&buf[..], b"\"a|\"||\"b;;\";;");
    assert_eq!(codec.decode(&mut buf).unwrap().unwrap(), ["a|", "b;;"]);
    // The writer's line ending must end the reader's records.
    assert!(CsvCodec::new(&r, &WriteOptions::RFC4180.delimiter_str("||")).is_err());
    assert!(CsvCodec::new(&ReadOptions::RFC4180.delimiter_str("||"), &w).is_err());
    assert!(CsvCodec::new(&seps("||", ";;;"), &w).is_err());
}

#[cfg(feature = "tokio")]
#[test]
fn async_reader_with_separator_strings() {
    use utilify_csv::StringRecord;
    use utilify_csv::tokio::AsyncReader;

    let opts = seps("||", ";;").has_headers(false);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = AsyncReader::new(&b"a||b;;\"c;;\"||d"[..], &opts).unwrap();
            let mut rec = StringRecord::new();
            let mut rows = Vec::new();
            while r.read_record(&mut rec).await.unwrap() {
                rows.push(rec.iter().map(String::from).collect::<Vec<_>>());
            }
            assert_eq!(strs(&rows), [["a", "b"], ["c;;", "d"]]);
        });
}

// ---- a record of one empty field -----------------------------------------

#[test]
fn lone_empty_field_quoted_by_default() {
    let rows = [vec!["a"], vec![""], vec!["b"]];
    assert_eq!(utilify_csv::write(&rows).unwrap(), "a\r\n\"\"\r\nb\r\n");
    let mut w = Writer::new(Vec::new(), &WriteOptions::RFC4180).unwrap();
    w.write_field("").unwrap();
    w.end_record().unwrap();
    assert_eq!(w.into_inner().unwrap(), b"\"\"\r\n");
}

#[test]
fn lone_empty_field_as_empty_line() {
    let w = WriteOptions::RFC4180.quote_lone_empty_field(false);
    let rows = [vec!["a"], vec![""], vec!["b"], vec![""]];
    let out = w.write(&rows).unwrap();
    assert_eq!(out, "a\r\n\r\nb\r\n\r\n");
    // The ABNF reads it back; a reader skipping empty lines drops it.
    assert_eq!(utilify_csv::read(&out).unwrap(), rows);
    let skip = ReadOptions::RFC4180.skip_empty_lines(true);
    assert_eq!(skip.read(&out).unwrap(), [["a"], ["b"]]);
    // Streaming, field by field.
    let mut s = Writer::new(Vec::new(), &w).unwrap();
    s.write_field("").unwrap();
    s.end_record().unwrap();
    s.write_record(["", "x"]).unwrap_err(); // field count
    let w = w.flexible(true);
    let mut s = Writer::new(Vec::new(), &w).unwrap();
    s.write_record([""]).unwrap();
    s.write_record(["", ""]).unwrap();
    assert_eq!(s.into_inner().unwrap(), b"\r\n,\r\n");
    // Other fields that are empty are unaffected.
    assert_eq!(w.write(&[["", ""]]).unwrap(), ",\r\n");
}

#[test]
fn lone_empty_field_other_styles_and_final_line_ending() {
    let off = WriteOptions::RFC4180.quote_lone_empty_field(false);
    let rows = [[""]];
    assert_eq!(
        off.quote_style(QuoteStyle::Always).write(&rows).unwrap(),
        "\"\"\r\n"
    );
    assert_eq!(
        off.quote_style(QuoteStyle::NonNumeric)
            .write(&rows)
            .unwrap(),
        "\"\"\r\n"
    );
    assert_eq!(
        off.quote_style(QuoteStyle::Never).write(&rows).unwrap(),
        "\r\n"
    );
    // Without a final line ending an empty last line would be lost, so it
    // is quoted anyway.
    let no_final = off.final_line_ending(false);
    let out = no_final.write(&[["a"], [""]]).unwrap();
    assert_eq!(out, "a\r\n\"\"");
    assert_eq!(utilify_csv::read(&out).unwrap(), [["a"], [""]]);
    // With separator strings.
    let s = off.delimiter_str("||").line_ending_str(";;");
    assert_eq!(s.write(&[["a"], [""]]).unwrap(), "a;;;;");
}

#[cfg(feature = "serde_json")]
#[test]
fn lone_empty_field_in_json_to_csv() {
    use utilify_csv::JsonToCsvOptions;
    let v = serde_json::json!([[""], ["a"]]);
    let default = JsonToCsvOptions::RFC4180;
    assert_eq!(
        utilify_csv::json::json_to_csv(&v, &default).unwrap(),
        "\"\"\r\na\r\n"
    );
    let off = default.write(WriteOptions::RFC4180.quote_lone_empty_field(false));
    assert_eq!(
        utilify_csv::json::json_to_csv(&v, &off).unwrap(),
        "\r\na\r\n"
    );
}

// ---- ragged records -------------------------------------------------------

#[test]
fn ragged_records_with_flexible() {
    let rows = [vec!["a", "b", "c"], vec!["d"], vec![], vec!["e", "f"]];
    // Refused by default (RFC 4180 §2 rule 4) ...
    let err = WriteOptions::RFC4180.write(&rows).unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::FieldCount {
            expected: 3,
            found: 1
        }
    );
    // ... written with `flexible`; a record of no fields is an empty line.
    let w = WriteOptions::RFC4180.flexible(true);
    assert_eq!(w.write(&rows).unwrap(), "a,b,c\r\nd\r\n\r\ne,f\r\n");
    let mut s = Writer::new(Vec::new(), &w).unwrap();
    for r in &rows[..2] {
        s.write_record(r).unwrap();
    }
    assert_eq!(s.into_inner().unwrap(), b"a,b,c\r\nd\r\n");
}
