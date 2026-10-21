//! The examples of RFC 4180 §2 (rules 1 to 7) and its ABNF, read and
//! written.
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_csv::{ErrorKind, ReadOptions, WriteOptions, read, write};

fn rows(r: &[&[&str]]) -> Vec<Vec<String>> {
    r.iter()
        .map(|f| f.iter().map(|s| s.to_string()).collect())
        .collect()
}

/// RFC 4180 §2 rule 1: records on separate lines delimited by CRLF.
#[test]
fn rule_1_crlf_records() {
    let text = "aaa,bbb,ccc\r\nzzz,yyy,xxx\r\n";
    let r = rows(&[&["aaa", "bbb", "ccc"], &["zzz", "yyy", "xxx"]]);
    assert_eq!(read(text).unwrap(), r);
    assert_eq!(write(&r).unwrap(), text);
}

/// RFC 4180 §2 rule 2: the last record may or may not end with a line break.
#[test]
fn rule_2_optional_final_line_break() {
    let r = rows(&[&["aaa", "bbb", "ccc"], &["zzz", "yyy", "xxx"]]);
    assert_eq!(read("aaa,bbb,ccc\r\nzzz,yyy,xxx").unwrap(), r);
    assert_eq!(read("aaa,bbb,ccc\r\nzzz,yyy,xxx\r\n").unwrap(), r);
}

/// RFC 4180 §2 rule 3: an optional header line in the same format.
#[test]
fn rule_3_header() {
    let text = "field_name,field_name,field_name\r\naaa,bbb,ccc\r\nzzz,yyy,xxx\r\n";
    let got = read(text).unwrap();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0], ["field_name", "field_name", "field_name"]);
}

/// RFC 4180 §2 rule 4: fields separated by commas, same count on each
/// line, spaces are part of a field.
#[test]
fn rule_4_fields_and_spaces() {
    assert_eq!(
        read("aaa,bbb,ccc").unwrap(),
        rows(&[&["aaa", "bbb", "ccc"]])
    );
    assert_eq!(read(" a , b ").unwrap(), rows(&[&[" a ", " b "]]));
    let err = read("a,b\r\nc\r\n").unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    );
    assert_eq!(err.position().unwrap().line, 2);
}

/// RFC 4180 §2 rule 5: fields may be quoted; unquoted fields may not hold
/// quotes.
#[test]
fn rule_5_optional_quotes() {
    let text = "\"aaa\",\"bbb\",\"ccc\"\r\nzzz,yyy,xxx";
    assert_eq!(
        read(text).unwrap(),
        rows(&[&["aaa", "bbb", "ccc"], &["zzz", "yyy", "xxx"]])
    );
    assert_eq!(
        read("aa\"a,b").unwrap_err().kind(),
        &ErrorKind::QuoteInUnquotedField
    );
}

/// RFC 4180 §2 rule 6: line breaks, quotes and commas inside quoted fields.
#[test]
fn rule_6_quoted_line_breaks() {
    let text = "\"aaa\",\"b\r\nbb\",\"ccc\"\r\nzzz,yyy,xxx";
    let r = rows(&[&["aaa", "b\r\nbb", "ccc"], &["zzz", "yyy", "xxx"]]);
    assert_eq!(read(text).unwrap(), r);
    assert_eq!(write(&r).unwrap(), "aaa,\"b\r\nbb\",ccc\r\nzzz,yyy,xxx\r\n");
}

/// RFC 4180 §2 rule 7: a quote inside a quoted field is doubled.
#[test]
fn rule_7_doubled_quotes() {
    let text = "\"aaa\",\"b\"\"bb\",\"ccc\"";
    let r = rows(&[&["aaa", "b\"bb", "ccc"]]);
    assert_eq!(read(text).unwrap(), r);
    assert_eq!(write(&r).unwrap(), "aaa,\"b\"\"bb\",ccc\r\n");
}

/// The ABNF: `escaped = DQUOTE *(TEXTDATA / COMMA / CR / LF / 2DQUOTE)
/// DQUOTE`, `non-escaped = *TEXTDATA`, `TEXTDATA = %x20-21 / %x23-2B /
/// %x2D-7E`.
#[test]
fn abnf() {
    // Empty fields, quoted and not.
    assert_eq!(read(",\"\",").unwrap(), rows(&[&["", "", ""]]));
    // A quoted field must end at a comma, CRLF or the end.
    assert_eq!(
        read("\"a\"b").unwrap_err().kind(),
        &ErrorKind::UnexpectedAfterQuote { found: 'b' }
    );
    assert_eq!(
        read("\"a").unwrap_err().kind(),
        &ErrorKind::UnterminatedQuote
    );
    // A bare LF is not a CRLF.
    assert_eq!(
        read("a\nb").unwrap_err().kind(),
        &ErrorKind::InvalidLineBreak
    );
    // An empty line is a record with one empty field.
    assert_eq!(
        ReadOptions::RFC4180
            .flexible(true)
            .read("a\r\n\r\nb")
            .unwrap(),
        rows(&[&["a"], &[""], &["b"]])
    );
    // TEXTDATA proper, when asked for.
    let ascii = ReadOptions::RFC4180.ascii_only(true);
    assert_eq!(ascii.read("a b!~").unwrap(), rows(&[&["a b!~"]]));
    assert_eq!(
        ascii.read("a\tb").unwrap_err().kind(),
        &ErrorKind::InvalidCharacter { found: '\t' }
    );
    assert_eq!(
        ascii.read("é").unwrap_err().kind(),
        &ErrorKind::InvalidCharacter { found: 'é' }
    );
    assert_eq!(ascii.read("\"a,\r\nb\"").unwrap(), rows(&[&["a,\r\nb"]]));
    // Without it, any non-control character is data (RFC 4180 §3,
    // charset).
    assert_eq!(read("é,😀").unwrap(), rows(&[&["é", "😀"]]));
}

/// The ABNF excludes the controls %x00-1F (but CR and LF inside `escaped`)
/// and %x7F from `TEXTDATA` and from quoted fields: the strict reader and
/// writer refuse them, `allow_control_chars` lets them through.
#[test]
fn abnf_excludes_control_characters() {
    for (text, found, offset) in [
        ("a\0b", '\0', 1),
        ("a\tb", '\t', 1),
        ("\"a\0b\"", '\0', 2),
        ("\"a\tb\"", '\t', 2),
        ("x,\u{7f}", '\u{7f}', 2),
        ("\u{1b}", '\u{1b}', 0),
    ] {
        let e = read(text).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::InvalidCharacter { found },
            "{text:?}: {e:?}"
        );
        assert_eq!(e.position().unwrap().byte, offset, "{text:?}");
        let permissive = ReadOptions::RFC4180.allow_control_chars(true);
        assert!(permissive.read(text).is_ok(), "{text:?}");
    }
    // A control character used as the delimiter is structural, and data
    // inside quotes (as COMMA is).
    let tsv = ReadOptions::RFC4180.delimiter('\t');
    assert_eq!(tsv.read("a\t\"b\tc\"").unwrap(), rows(&[&["a", "b\tc"]]));
    assert!(tsv.read("a\t\u{1}").is_err());

    let e = write(&[["a\0b"]]).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidOutputCharacter { found: '\0' });
    let at = e.position().unwrap();
    assert_eq!((at.record, at.field, at.byte), (0, 0, 0));
    let e = WriteOptions::RFC4180
        .flexible(true)
        .write(&[vec!["ok"], vec!["x", "\u{7f}"]])
        .unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::InvalidOutputCharacter { found: '\u{7f}' }
    );
    let at = e.position().unwrap();
    assert_eq!((at.record, at.field, at.byte), (1, 1, 5));
    assert_eq!(
        WriteOptions::RFC4180
            .allow_control_chars(true)
            .write(&[["a\0b", "\t"]])
            .unwrap(),
        "a\0b,\t\r\n"
    );
    // TSV output: the tab delimiter in a field is quoted, not refused.
    assert_eq!(
        WriteOptions::RFC4180
            .delimiter('\t')
            .write(&[["a\tb", "c"]])
            .unwrap(),
        "\"a\tb\"\tc\r\n"
    );
}
