//! Terminator sets (`ReadOptions::terminators`, `terminator_strs`): any of
//! several characters or strings ends a record outside quotes.
//!
//! Not in RFC 4180; the rules tested are the documented ones (`ReadOptions`,
//! "Terminator sets"): each terminator ends one record, two in a row end
//! two (an empty record between) except CR LF when the set holds both CR
//! and LF, and strings follow the separator-string rules.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};

use proptest::prelude::*;
use utilify_csv::{ByteRecord, Error, ErrorKind, ReadOptions, Reader, SliceReader, Terminator};

fn rows(opts: &ReadOptions, text: &str) -> Vec<Vec<String>> {
    opts.clone().flexible(true).read(text).unwrap()
}

fn set(chars: &[char]) -> ReadOptions {
    ReadOptions::RFC4180.terminators(chars)
}

// ---- reading ------------------------------------------------------------

#[test]
fn any_character_ends_a_record() {
    let opts = set(&['\n', ';']);
    assert_eq!(
        rows(&opts, "a,b\nc,d;e,f"),
        [["a", "b"], ["c", "d"], ["e", "f"]]
    );
    // A final terminator does not start another record.
    assert_eq!(rows(&opts, "a\n"), [["a"]]);
    assert_eq!(rows(&opts, "a;"), [["a"]]);
    assert_eq!(rows(&opts, ""), Vec::<Vec<String>>::new());
}

#[test]
fn two_terminators_in_a_row_are_two_records() {
    let opts = set(&['\n', ';']);
    // Different characters.
    assert_eq!(rows(&opts, "a;\nb"), [["a"], [""], ["b"]]);
    assert_eq!(rows(&opts, "a\n;b"), [["a"], [""], ["b"]]);
    // The same character.
    assert_eq!(rows(&opts, "a;;b"), [["a"], [""], ["b"]]);
    // An empty line skipped, as any other.
    let skip = opts.clone().skip_empty_lines(true);
    assert_eq!(rows(&skip, "a;\nb\n\n;c"), [["a"], ["b"], ["c"]]);
    // A quoted empty field is a record.
    assert_eq!(rows(&skip, "a;\"\"\nb"), [["a"], [""], ["b"]]);
}

#[test]
fn crlf_is_one_break_when_cr_and_lf_are_in_the_set() {
    let opts = set(&['\r', '\n', ';']);
    assert_eq!(rows(&opts, "a\r\nb\r\n"), [["a"], ["b"]]);
    // LF CR is two breaks, as are CR CR and CR followed by another
    // terminator.
    assert_eq!(rows(&opts, "a\n\rb"), [["a"], [""], ["b"]]);
    assert_eq!(rows(&opts, "a\r\rb"), [["a"], [""], ["b"]]);
    assert_eq!(rows(&opts, "a\r;b"), [["a"], [""], ["b"]]);
    assert_eq!(rows(&opts, "a;\r\nb"), [["a"], [""], ["b"]]);
    // A lone CR, at the end too.
    assert_eq!(rows(&opts, "a\rb\r"), [["a"], ["b"]]);
    // After a quoted field.
    assert_eq!(rows(&opts, "\"a\"\r\n\"b\";c"), [["a"], ["b"], ["c"]]);
    // The same records as `Terminator::Any` where the set's other members
    // do not occur.
    let any = ReadOptions::RFC4180.terminator(Terminator::Any);
    for text in [
        "a\r\nb\rc\nd",
        "\r\n\r\r\n\n",
        "x,y\r\n\r\n",
        "\"q\r\n\"\r\n",
    ] {
        assert_eq!(rows(&opts, text), rows(&any, text), "{text:?}");
    }
}

#[test]
fn cr_or_lf_alone_in_the_set() {
    // Without LF in the set, CR LF is CR (ending the record) then LF (data
    // of the next), as with `Terminator::Char('\r')`.
    let cr = set(&['\r', ';']).allow_control_chars(true);
    assert_eq!(rows(&cr, "a\r\nb;c"), [["a"], ["\nb"], ["c"]]);
    let lf = set(&['\n', ';']);
    assert_eq!(rows(&lf, "a\r\nb;c"), [["a\r"], ["b"], ["c"]]);
    // A set without either reads both as data.
    let neither = set(&[';', '|']);
    assert_eq!(rows(&neither, "a\r\nb|c;d"), [["a\r\nb"], ["c"], ["d"]]);
}

#[test]
fn quoted_fields_hold_terminators() {
    let opts = set(&['\r', '\n', ';', '\u{1e}']);
    assert_eq!(
        rows(&opts, "\"a;b\r\nc\u{1e}\",d;e"),
        [vec!["a;b\r\nc\u{1e}", "d"], vec!["e"]]
    );
    // A control character in the set is structural, so allowed in quotes.
    assert_eq!(rows(&opts, "\"\u{1e}\"\u{1e}x"), [["\u{1e}"], ["x"]]);
    // After a closing quote, a terminator of the set may follow.
    assert_eq!(rows(&opts, "\"a\";\"b\"\u{1e}"), [["a"], ["b"]]);
    let err = opts.read("\"a\"x;").unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::UnexpectedAfterQuote { found: 'x' });
}

#[test]
fn non_ascii_terminators() {
    let opts = set(&['\n', '§', '¶']);
    assert_eq!(
        rows(&opts, "a,é§b¶c\nd"),
        [vec!["a", "é"], vec!["b"], vec!["c"], vec!["d"]]
    );
    assert_eq!(rows(&opts, "\"§\"¶"), [["§"]]);
}

#[test]
fn strings_in_the_set() {
    let opts = ReadOptions::RFC4180.terminator_strs(&["\n", "<eor>", "||"]);
    assert_eq!(
        rows(&opts, "a,b<eor>c\nd||e"),
        [vec!["a", "b"], vec!["c"], vec!["d"], vec!["e"]]
    );
    // A partial match is data.
    assert_eq!(rows(&opts, "a<eo|b\n"), [["a<eo|b"]]);
    assert_eq!(rows(&opts, "a<e<eor>b"), [["a<e"], ["b"]]);
    // Two terminators in a row, string or not.
    assert_eq!(
        rows(&opts, "a<eor>\nb||<eor>c"),
        [["a"], [""], ["b"], [""], ["c"]]
    );
    // Inside quotes they are data.
    assert_eq!(rows(&opts, "\"a<eor>||\"<eor>"), [["a<eor>||"]]);
    // A partial match at the end of the input is data.
    assert_eq!(rows(&opts, "a<eo"), [["a<eo"]]);
}

#[test]
fn crlf_string_in_a_set_matches_crlf_only() {
    let opts = ReadOptions::RFC4180
        .terminator_strs(&["\r\n", ";"])
        .allow_control_chars(true);
    assert_eq!(rows(&opts, "a\r\nb;c\rd\ne"), [["a"], ["b"], ["c\rd\ne"]]);
}

#[test]
fn delimiter_strings_with_a_set() {
    let opts = ReadOptions::RFC4180
        .delimiter_str("::")
        .terminator_strs(&["\n", "<eor>"]);
    assert_eq!(
        rows(&opts, "a::b<eor>c:d::e\n"),
        [vec!["a", "b"], vec!["c:d", "e"]]
    );
    let opts = ReadOptions::RFC4180
        .delimiters(&[',', '\t'])
        .terminators(&['\n', ';']);
    assert_eq!(rows(&opts, "a\tb,c;d\n"), [vec!["a", "b", "c"], vec!["d"]]);
}

#[test]
fn comment_lines_end_at_any_terminator() {
    let opts = set(&['\r', '\n', ';']).comment(Some('#'));
    assert_eq!(rows(&opts, "# x\r\na;# y;b\n#z\rc"), [["a"], ["b"], ["c"]]);
    // CR LF ends a comment once; LF then CR ends it and an empty record.
    assert_eq!(rows(&opts, "#x\r\na"), [["a"]]);
    assert_eq!(rows(&opts, "#x\n\ra"), [[""], ["a"]]);
    // With strings.
    let opts = ReadOptions::RFC4180
        .terminator_strs(&["\n", "<eor>"])
        .comment(Some('#'));
    assert_eq!(
        rows(&opts, "#x<eo\nr<eor>a<eor>#<eor>b"),
        [["r"], ["a"], ["b"]]
    );
    assert_eq!(rows(&opts, "#x<e<eor>a"), [["a"]]);
}

#[test]
fn positions_and_limits() {
    let opts = set(&['\r', '\n', ';']).flexible(false);
    // Lines count CR, LF and CR LF, not other terminators.
    let err = opts.read("a,b\r\nc,d;e\nf,g").unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    );
    let at = err.position().unwrap();
    assert_eq!((at.line, at.column, at.byte, at.record), (2, 5, 9, 2));
    // The record length includes its terminator (CR LF counting two).
    let opts = set(&['\r', '\n', ';']).max_record_len(4);
    assert_eq!(opts.read("ab\r\ncd;").unwrap(), [["ab"], ["cd"]]);
    assert!(opts.read("abc\r\n").is_err());
    let opts = ReadOptions::RFC4180
        .terminator_strs(&["\n", "<eor>"])
        .max_record_len(6);
    assert_eq!(opts.read("a<eor>").unwrap(), [["a"]]);
    assert_eq!(
        opts.read("ab<eor>").unwrap_err().position().unwrap().byte,
        6
    );
}

#[test]
fn slice_reader_headers_and_borrowing() {
    let opts = set(&['\n', ';']);
    let mut r = SliceReader::from_str("id,name;1,Ada\n2,Bob", &opts).unwrap();
    assert_eq!(r.headers().unwrap().unwrap(), &["id", "name"]);
    let rec: Vec<_> = r.records().map(Result::unwrap).collect();
    assert_eq!(rec, [["1", "Ada"], ["2", "Bob"]]);
}

// ---- options ------------------------------------------------------------

fn hash(o: &ReadOptions) -> u64 {
    let mut h = DefaultHasher::new();
    o.hash(&mut h);
    h.finish()
}

#[test]
fn setters_normalise_and_replace() {
    let o = ReadOptions::RFC4180;
    // One member is the single terminator; CR with LF is `Any`.
    assert_eq!(
        o.clone().terminators(&['\n']),
        o.clone().terminator(Terminator::Char('\n'))
    );
    assert_eq!(
        o.clone().terminators(&['\n', '\r', '\n']),
        o.clone().terminator(Terminator::Any)
    );
    assert_eq!(
        o.clone().terminator_strs(&[";;"]),
        o.clone().terminator_str(";;")
    );
    assert_eq!(
        o.clone().terminator_strs(&["\r", "\n"]),
        o.clone().terminator(Terminator::Any)
    );
    // Order and repeats do not matter.
    let a = o.clone().terminators(&[';', '\n', ';']);
    let b = o.clone().terminator_strs(&["\n", ";"]);
    assert_eq!(a, b);
    assert_eq!(hash(&a), hash(&b));
    assert_eq!(a.terminator_set_chars(), &['\n', ';']);
    assert_eq!(a.terminator_set_strings(), &[] as &[String]);
    assert_eq!(a.terminator_string(), None);
    let s = o.clone().terminator_strs(&["<eor>", "\n", "||", "<eor>"]);
    assert_eq!(s.terminator_set_chars(), &['\n']);
    assert_eq!(s.terminator_set_strings(), &["<eor>", "||"]);
    assert_ne!(s, a);
    // A later terminator replaces the set (and the set a string), and
    // equality and hashing ignore what was replaced.
    let back = a.clone().terminator(Terminator::CrLf);
    assert_eq!(back, o);
    assert_eq!(hash(&back), hash(&o));
    assert_eq!(back.terminator_set_chars(), &[] as &[char]);
    let back = a.clone().terminator_str(";;");
    assert_eq!(back, o.clone().terminator_str(";;"));
    let over = o.clone().terminator_str(";;").terminators(&['\n', ';']);
    assert_eq!(over.terminator_string(), None);
    assert_eq!(over, a);
    // The defaults have no set.
    assert_eq!(o.terminator_set_chars(), &[] as &[char]);
    assert_eq!(
        ReadOptions::LENIENT.terminator_set_strings(),
        &[] as &[String]
    );
}

#[test]
fn validation() {
    let invalid = |o: ReadOptions| {
        let e = o.validate().unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::InvalidOptions { .. }), "{e}");
        assert!(SliceReader::new(b"", &o).is_err());
    };
    let o = ReadOptions::RFC4180;
    invalid(o.clone().terminators(&[]));
    invalid(o.clone().terminator_strs(&[]));
    invalid(o.clone().terminator_strs(&[""]));
    invalid(o.clone().terminator_strs(&["", ";"]));
    // Overlap with the quote, a delimiter, the comment character.
    invalid(o.clone().terminators(&['\n', '"']));
    invalid(o.clone().terminators(&['\n', ',']));
    invalid(o.clone().delimiters(&[',', ';']).terminators(&['\n', ';']));
    invalid(o.clone().terminators(&['\n', '#']).comment(Some('#')));
    invalid(o.clone().terminator_strs(&["\n", "a\"b"]));
    invalid(o.clone().terminator_strs(&["\n", "a,b"]));
    invalid(o.clone().terminator_strs(&["\n", "a#"]).comment(Some('#')));
    // U+FEFF while a BOM is stripped.
    invalid(o.clone().terminators(&['\n', '\u{feff}']));
    invalid(o.clone().terminator_strs(&["\n", "x\u{feff}"]));
    assert!(
        o.clone()
            .terminators(&['\n', '\u{feff}'])
            .strip_bom(false)
            .validate()
            .is_ok()
    );
    // A terminator character inside a terminator string.
    invalid(o.clone().terminator_strs(&["\n", "a\nb"]));
    invalid(o.clone().terminator_strs(&["\r", "\n", "\r\n"]));
    // Strings that contain one another (as substring, prefix or suffix).
    invalid(o.clone().terminator_strs(&[";", "abc", "b"]));
    invalid(o.clone().terminator_strs(&[";", "ab", "abc"]));
    invalid(o.clone().terminator_strs(&[";", "bc", "abc"]));
    invalid(o.clone().terminator_strs(&["xabcx", "abc"]));
    // With the delimiter string.
    invalid(o.clone().delimiter_str("||").terminator_strs(&["\n", "||"]));
    invalid(
        o.clone()
            .delimiter_str("||")
            .terminator_strs(&["\n", "a||b"]),
    );
    invalid(
        o.clone()
            .delimiter_str("a<eor>")
            .terminator_strs(&["\n", "<eor>"]),
    );
    invalid(
        o.clone()
            .delimiter_str("|\n")
            .terminator_strs(&["\n", "<eor>"]),
    );
    invalid(o.clone().delimiter_str("|\n").terminators(&['\n', ';']));
    // Fine: strings sharing characters without containing one another; a
    // delimiter string sharing characters with a terminator string; CR in
    // a delimiter string when CR is not in the set.
    assert!(
        o.clone()
            .terminator_strs(&["ab", "ba", "\n"])
            .validate()
            .is_ok()
    );
    assert!(
        o.clone()
            .terminator_strs(&["abc", "bcd", "cde"])
            .validate()
            .is_ok()
    );
    assert!(
        o.clone()
            .delimiter_str("|;")
            .terminator_strs(&[";|", "\n"])
            .validate()
            .is_ok()
    );
    assert!(
        o.clone()
            .delimiter_str("|\r")
            .terminators(&['\n', ';'])
            .validate()
            .is_ok()
    );
}

#[test]
fn many_strings_share_prefixes() {
    // More than four edges from the root and from a shared prefix.
    let terms: Vec<String> = (0..40).map(|i| format!("<{i:02}>")).collect();
    let refs: Vec<&str> = terms.iter().map(String::as_str).collect();
    let opts = ReadOptions::RFC4180.terminator_strs(&refs);
    opts.validate().unwrap();
    let text: String = (0..40).map(|i| format!("r{i}<{i:02}>")).collect();
    let got = rows(&opts, &text);
    let want: Vec<Vec<String>> = (0..40).map(|i| vec![format!("r{i}")]).collect();
    assert_eq!(got, want);
    assert_eq!(rows(&opts, "a<4x<41b<07>"), [["a<4x<41b"]]);
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_framing_with_a_set() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_csv::codec::CsvCodec;
    use utilify_csv::{LineEnding, WriteOptions};

    let r = set(&['\r', '\n', ';']);
    let w = WriteOptions::RFC4180;
    let mut codec = CsvCodec::new(&r, &w).unwrap();
    let mut buf = BytesMut::new();
    codec.encode(["a", "b\nc"], &mut buf).unwrap();
    assert_eq!(codec.decode(&mut buf).unwrap().unwrap(), ["a", "b\nc"]);
    let ok = |r: &ReadOptions, w: WriteOptions| CsvCodec::new(r, &w).is_ok();
    assert!(ok(&r, w.line_ending(LineEnding::Lf)));
    assert!(ok(&r, w.line_ending(LineEnding::Char(';'))));
    // A lone CR waits for the next byte; `|` is not in the set.
    assert!(!ok(&r, w.line_ending(LineEnding::Char('\r'))));
    assert!(!ok(&r, w.line_ending(LineEnding::Char('|'))));
    // Without both CR and LF, CRLF does not end one record.
    assert!(!ok(&set(&['\n', ';']), w));
    assert!(ok(&set(&['\n', ';']), w.line_ending(LineEnding::Lf)));
    assert!(ok(
        &set(&['\r', ';']),
        w.line_ending(LineEnding::Char('\r'))
    ));
    // Strings.
    let s = ReadOptions::RFC4180.terminator_strs(&["\r\n", "<eor>"]);
    assert!(ok(&s, w));
    assert!(ok(&s, w.line_ending_str("<eor>")));
    assert!(!ok(&s, w.line_ending(LineEnding::Lf)));
    assert!(!ok(&s, w.line_ending_str("<eo>")));
}

#[cfg(feature = "tokio")]
#[test]
fn async_reader_with_a_set() {
    use utilify_csv::StringRecord;
    use utilify_csv::tokio::AsyncReader;

    let opts = set(&['\r', '\n', ';']).has_headers(false);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = AsyncReader::new(&b"a,b\r\nc,d;e,f\r"[..], &opts).unwrap();
            let mut rec = StringRecord::new();
            let mut got = Vec::new();
            while r.read_record(&mut rec).await.unwrap() {
                got.push(rec.iter().map(String::from).collect::<Vec<_>>());
            }
            assert_eq!(got, [["a", "b"], ["c", "d"], ["e", "f"]]);
        });
}

// ---- properties ---------------------------------------------------------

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

/// The documented rules, for input without quotes and the delimiter `,`:
/// left to right, a record ends where the first complete terminator ends
/// (the leftmost, as no two contain one another), CR LF counting once
/// when the set holds CR and LF.
fn reference_split(text: &str, chars: &[char], strs: &[&str]) -> Vec<Vec<String>> {
    let crlf = chars.contains(&'\r') && chars.contains(&'\n');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut open = false;
    let mut i = 0;
    while i < text.len() {
        open = true;
        // The earliest-ending terminator string from here.
        let rest = &text[i..];
        let c = rest.chars().next().unwrap();
        if c == ',' {
            row.push(core::mem::take(&mut field));
            i += 1;
            continue;
        }
        if chars.contains(&c) {
            row.push(core::mem::take(&mut field));
            rows.push(core::mem::take(&mut row));
            open = false;
            i += c.len_utf8();
            if c == '\r' && crlf && text[i..].starts_with('\n') {
                i += 1;
            }
            continue;
        }
        if let Some(s) = strs.iter().find(|s| rest.starts_with(**s)) {
            row.push(core::mem::take(&mut field));
            rows.push(core::mem::take(&mut row));
            open = false;
            i += s.len();
            continue;
        }
        field.push(c);
        i += c.len_utf8();
    }
    if open {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// A terminator set over a small alphabet, so that members meet often.
fn term_set() -> impl Strategy<Value = (Vec<char>, Vec<String>)> {
    (
        proptest::sample::subsequence(vec!['\r', '\n', ';', '|'], 0..=4),
        proptest::collection::vec("[ab<>]{2,3}", 0..4),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn reading_follows_the_documented_rule(
        (chars, strs) in term_set(),
        text in "[ab<>,;|\r\n]{0,40}",
    ) {
        let strs: Vec<&str> = strs.iter().map(String::as_str).collect();
        let mut terms: Vec<String> = chars.iter().map(|c| c.to_string()).collect();
        terms.extend(strs.iter().map(|s| (*s).to_owned()));
        let terms: Vec<&str> = terms.iter().map(String::as_str).collect();
        let opts = ReadOptions::RFC4180
            .terminator_strs(&terms)
            .quote(None)
            .flexible(true)
            .allow_control_chars(true);
        prop_assume!(opts.validate().is_ok());
        let got = opts.read(&text).unwrap();
        prop_assert_eq!(got, reference_split(&text, &chars, &strs));
    }

    #[test]
    fn chunking_does_not_matter(
        (chars, strs) in term_set(),
        data in proptest::collection::vec(
            prop_oneof![
                Just(b'a'), Just(b'b'), Just(b'<'), Just(b'>'), Just(b';'), Just(b'|'),
                Just(b'\r'), Just(b'\n'), Just(b','), Just(b'"'), Just(b'#'),
                Just(0xC3), Just(0xA9), any::<u8>()
            ],
            0..60,
        ),
        sizes in proptest::collection::vec(1usize..7, 0..4),
        lenient in any::<bool>(),
        flexible in any::<bool>(),
        comment in any::<bool>(),
        skip_empty in any::<bool>(),
    ) {
        let mut terms: Vec<String> = chars.iter().map(|c| c.to_string()).collect();
        terms.extend(strs);
        let terms: Vec<&str> = terms.iter().map(String::as_str).collect();
        let opts = ReadOptions::RFC4180
            .terminator_strs(&terms)
            .lenient_quotes(lenient)
            .flexible(flexible)
            .comment(comment.then_some('#'))
            .skip_empty_lines(skip_empty)
            .max_record_len(30)
            .has_headers(false);
        prop_assume!(opts.validate().is_ok());
        let slice = read_slice(&data, &opts);
        prop_assert_eq!(&slice, &read_chunked(&data, &opts, &sizes));
        prop_assert_eq!(&slice, &read_chunked(&data, &opts, &[1]));
    }

    /// A set of CR and LF with members that do not occur reads as
    /// `Terminator::Any`.
    #[test]
    fn crlf_set_matches_any(
        data in proptest::collection::vec(
            prop_oneof![Just(b'a'), Just(b','), Just(b'"'), Just(b'\r'), Just(b'\n'), any::<u8>()],
            0..60,
        ),
        lenient in any::<bool>(),
    ) {
        prop_assume!(!data.contains(&0x1E));
        let any = ReadOptions::LENIENT.lenient_quotes(lenient).has_headers(false);
        let set = any.clone().terminators(&['\r', '\n', '\u{1e}']);
        prop_assert_eq!(read_slice(&data, &set), read_slice(&data, &any));
    }
}
