//! Behaviour of the public API: options, error positions, conversions
//! (over `utilify_js_json::Value`).
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_csv::js::{csv_to_json, flatten, json_to_csv};
use utilify_csv::{
    CsvToJsonOptions, Error, ErrorKind, FlattenOptions, JsonToCsvOptions, Limit, LineEnding,
    Position, QuoteStyle, ReadOptions, Shape, Terminator, WriteOptions, read, write,
};

fn lim(limit: Limit, max: usize) -> Error {
    Error::from(ErrorKind::LimitExceeded { limit, max })
}

fn kerr(kind: ErrorKind) -> Error {
    Error::from(kind)
}
use utilify_js_json::{Array, Object, Value, parse, stringify};

fn pos(e: &Error) -> (u64, u64, u64, u64) {
    let p = e.position().unwrap();
    (p.byte, p.line, p.column, p.record)
}

#[test]
fn error_positions() {
    let e = read("a,b\r\n\"x\"y,z").unwrap_err();
    assert!(matches!(
        e.kind(),
        ErrorKind::UnexpectedAfterQuote { found: 'y', .. }
    ));
    assert_eq!(pos(&e), (8, 2, 4, 1));

    let e = read("a,b\r\n1,\"open\r\nstill").unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::UnterminatedQuote));
    assert_eq!(pos(&e), (7, 2, 3, 1));

    // Columns count characters, offsets bytes.
    let e = read("é😀,x\"").unwrap_err();
    assert_eq!(pos(&e), (8, 1, 5, 0));

    let e = read("a,b\r\nc,d\r\ne\r\n").unwrap_err();
    assert_eq!(
        e,
        Error::from(ErrorKind::FieldCount {
            expected: 2,
            found: 1
        })
        .with_position(Position::new(10, 3, 1, 2, 1))
    );
    // Lines counted across CR, LF and CRLF inside quoted fields.
    let e = ReadOptions::RFC4180
        .read("\"a\rb\nc\r\nd\",x\"")
        .unwrap_err();
    assert_eq!(pos(&e), (12, 4, 5, 0));
    assert!(e.to_string().contains("line 4 column 5"));
}

#[test]
fn invalid_utf8() {
    let e = ReadOptions::RFC4180.read_bytes(b"ab\xff").unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
    assert_eq!(pos(&e), (2, 1, 3, 0));
}

#[test]
fn option_validation() {
    let bad = [
        ReadOptions::RFC4180.delimiter('"'),
        ReadOptions::RFC4180.delimiter('\n'),
        ReadOptions::RFC4180.delimiters(&[',', '\r']),
        ReadOptions::RFC4180
            .quote(Some('\n'))
            .terminator(Terminator::Any),
        ReadOptions::RFC4180
            .terminator(Terminator::Char(';'))
            .delimiter(';'),
    ];
    for opts in bad {
        assert!(
            matches!(
                opts.read("x").map_err(Error::into_kind),
                Err(ErrorKind::InvalidOptions { .. })
            ),
            "{opts:?}"
        );
    }
    // With a custom terminator, CR and LF may be delimiters.
    let opts = ReadOptions::RFC4180
        .terminator(Terminator::Char(';'))
        .delimiter('\n');
    assert_eq!(opts.read("a\nb;c\nd").unwrap(), [["a", "b"], ["c", "d"]]);
    assert!(matches!(
        WriteOptions::RFC4180
            .delimiter('"')
            .write(&[["a"]])
            .map_err(Error::into_kind),
        Err(ErrorKind::InvalidOptions { .. })
    ));
    assert!(matches!(
        WriteOptions::RFC4180
            .delimiter('\n')
            .write(&[["a"]])
            .map_err(Error::into_kind),
        Err(ErrorKind::InvalidOptions { .. })
    ));
}

#[test]
fn terminators() {
    let any = ReadOptions::RFC4180.terminator(Terminator::Any);
    assert_eq!(
        any.read("a\nb\rc\r\nd").unwrap(),
        [["a"], ["b"], ["c"], ["d"]]
    );
    assert_eq!(any.read("a\n\rb").unwrap(), [["a"], [""], ["b"]]);
    let semi = ReadOptions::RFC4180.terminator(Terminator::Char('§'));
    assert_eq!(
        semi.read("a,b§c\nd,e§").unwrap(),
        [["a", "b"], ["c\nd", "e"]]
    );
    // A bare CR is data neither with CRLF terminators.
    assert!(matches!(
        read("a\rb").unwrap_err().into_kind(),
        ErrorKind::InvalidLineBreak
    ));
    // CRLF inside quotes is data.
    assert_eq!(read("\"a\r\nb\"").unwrap(), [["a\r\nb"]]);
}

#[test]
fn relaxations() {
    let lenient = ReadOptions::LENIENT;
    assert_eq!(
        lenient.read("a\"b,\"c\"d\"e\",\"f").unwrap(),
        [["a\"b", "cd\"e\"", "f"]]
    );
    assert_eq!(
        lenient.read("a,b\nc\n").unwrap(),
        vec![vec!["a", "b"], vec!["c"]]
    );
    // Several delimiters.
    let multi = ReadOptions::RFC4180.delimiters(&[',', ';', '\t']);
    assert_eq!(multi.read("a,b;c\td").unwrap(), [["a", "b", "c", "d"]]);
    // No delimiter at all: one field per record.
    assert_eq!(
        ReadOptions::RFC4180
            .delimiters(&[])
            .read("a,b\r\nc")
            .unwrap(),
        [["a,b"], ["c"]]
    );
    // Another quote character, or none.
    let single = ReadOptions::RFC4180.quote(Some('\''));
    assert_eq!(single.read("'a,''b',\"").unwrap(), [["a,'b", "\""]]);
    let none = ReadOptions::RFC4180.quote(None);
    assert_eq!(none.read("\"a,b\"").unwrap(), [["\"a", "b\""]]);
    // BOM handling.
    assert_eq!(read("\u{feff}a,b").unwrap(), [["a", "b"]]);
    assert_eq!(
        ReadOptions::RFC4180
            .strip_bom(false)
            .read("\u{feff}a,b")
            .unwrap(),
        [["\u{feff}a", "b"]]
    );
    // Only one BOM is skipped.
    assert_eq!(read("\u{feff}\u{feff}a").unwrap(), [["\u{feff}a"]]);
    // Empty lines.
    let skip = ReadOptions::RFC4180
        .terminator(Terminator::Any)
        .skip_empty_lines(true);
    assert_eq!(
        skip.read("a,b\n\n\r\nc,d\n\n").unwrap(),
        [["a", "b"], ["c", "d"]]
    );
    // A quoted empty field is not an empty line.
    assert_eq!(skip.read("\"\"\n").unwrap(), [[""]]);
    // Empty input has no records.
    assert!(read("").unwrap().is_empty());
    assert!(read("\u{feff}").unwrap().is_empty());
    assert_eq!(read("\r\n").unwrap(), [[""]]);
}

#[test]
fn writer() {
    assert_eq!(write::<[&str; 0], &str>(&[]).unwrap(), "");
    // A lone empty field is quoted so the record survives.
    assert_eq!(write(&[[""]]).unwrap(), "\"\"\r\n");
    assert_eq!(read(&write(&[[""], [""]]).unwrap()).unwrap(), [[""], [""]]);
    assert_eq!(write(&[["", ""]]).unwrap(), ",\r\n");
    assert_eq!(write(&[["\u{feff}x"]]).unwrap(), "\"\u{feff}x\"\r\n");
    let always = WriteOptions::RFC4180
        .quote_style(QuoteStyle::Always)
        .final_line_ending(false);
    assert_eq!(
        always.write(&[["a", "b\"c"], ["", "d"]]).unwrap(),
        "\"a\",\"b\"\"c\"\r\n\"\",\"d\""
    );
    let custom = WriteOptions::RFC4180
        .delimiter('|')
        .quote('\'')
        .line_ending(LineEnding::Char(';'));
    assert_eq!(
        custom.write(&[["a|b", "it's", "x;y", "\"q\""]]).unwrap(),
        "'a|b'|'it''s'|'x;y'|\"q\";"
    );
    let back = ReadOptions::RFC4180
        .delimiter('|')
        .quote(Some('\''))
        .terminator(Terminator::Char(';'))
        .read("'a|b'|'it''s'|'x;y'|\"q\";")
        .unwrap();
    assert_eq!(back, [["a|b", "it's", "x;y", "\"q\""]]);
}

#[test]
fn csv_to_json_shapes() {
    let opts = CsvToJsonOptions::new(Shape::Objects);
    let v = csv_to_json("b,a,10,2\r\n1,2,3,4\r\n", &opts).unwrap();
    // Object key order is JavaScript's: integer-like keys first.
    assert_eq!(stringify(&v), r#"[{"2":"4","10":"3","b":"1","a":"2"}]"#);
    assert_eq!(stringify(&csv_to_json("", &opts).unwrap()), "[]");
    assert_eq!(stringify(&csv_to_json("a,b", &opts).unwrap()), "[]");
    assert_eq!(
        csv_to_json("a,a\r\n1,2", &opts).unwrap_err().into_kind(),
        ErrorKind::DuplicateHeader {
            name: "a".into(),
            column: 1
        }
    );
    let dup = opts.clone().duplicate_headers(true);
    assert_eq!(
        stringify(&csv_to_json("a,b,a\r\n1,2,3", &dup).unwrap()),
        r#"[{"a":"3","b":"2"}]"#
    );
    let flexible = opts.clone().read(ReadOptions::RFC4180.flexible(true));
    assert_eq!(
        stringify(&csv_to_json("a,b\r\n1\r\n1,2,3", &flexible).unwrap()),
        r#"[{"a":"1"},{"a":"1","b":"2"}]"#
    );
    let arrays = CsvToJsonOptions::default();
    assert_eq!(
        stringify(&csv_to_json("a\r\n\"\"", &arrays).unwrap()),
        r#"[["a"],[""]]"#
    );
    assert!(csv_to_json("a\"", &arrays).is_err());
}

#[test]
fn json_to_csv_shapes() {
    let opts = JsonToCsvOptions::RFC4180;
    let csv = |text: &str| json_to_csv(&parse(text).unwrap(), &opts);
    assert_eq!(
        csv(r#"[{"a":1},{"b":2,"a":3}]"#).unwrap(),
        "a,b\r\n1,\r\n3,2\r\n"
    );
    assert_eq!(
        csv(r#"{"a":{"b":[1,{}]},"c":[]}"#).unwrap(),
        "a.b.0,a.b.1,c\r\n1,{},[]\r\n"
    );
    // Rows of different lengths need a flexible writer (RFC 4180 §2
    // rule 4: the strict reader would refuse them).
    let ragged = r#"[[1,"x,y",null,true,[2,{"z":3}]],[],"s",4]"#;
    assert!(matches!(
        csv(ragged).unwrap_err().kind(),
        ErrorKind::FieldCount {
            expected: 5,
            found: 0
        }
    ));
    let flexible = JsonToCsvOptions::RFC4180.write(WriteOptions::RFC4180.flexible(true));
    assert_eq!(
        json_to_csv(&parse(ragged).unwrap(), &flexible).unwrap(),
        "1,\"x,y\",,true,\"[2,{\"\"z\"\":3}]\"\r\n\r\ns\r\n4\r\n"
    );
    assert_eq!(csv("[]").unwrap(), "");
    assert_eq!(csv(r#"[1e21,-0,0.1]"#).unwrap(), "1e+21\r\n0\r\n0.1\r\n");
    assert!(matches!(
        csv("5").map_err(Error::into_kind),
        Err(ErrorKind::NotTabular { .. })
    ));
    let e = csv(r#"[{"a":1},[1]]"#).unwrap_err();
    assert_eq!(
        e.into_kind(),
        ErrorKind::NotTabular {
            pointer: "/1".into(),
            expected: "an object, like the other rows",
            found: "array"
        }
    );
    let no_header = JsonToCsvOptions::RFC4180.header(false);
    assert_eq!(
        json_to_csv(&parse(r#"[{"a":1}]"#).unwrap(), &no_header).unwrap(),
        "1\r\n"
    );
    // Round trip of flat string-valued objects.
    let v = parse(r#"[{"name":"a,b","note":"x\"y\nz"},{"name":"","note":" "}]"#).unwrap();
    let text = json_to_csv(&v, &opts).unwrap();
    let back = csv_to_json(&text, &CsvToJsonOptions::new(Shape::Objects)).unwrap();
    assert_eq!(back, v);
}

#[test]
fn flatten_options() {
    let v = parse(r#"{"a":{"b":{"c":1}},"l":[1,[2]],"":{"":{"x":2}}}"#).unwrap();
    let f = |o: &FlattenOptions| stringify(&Value::Object(flatten(&v, o).unwrap()));
    assert_eq!(
        f(&FlattenOptions::DEFAULT),
        r#"{"a.b.c":1,"l.0":1,"l.1.0":2,"..x":2}"#
    );
    assert_eq!(f(&FlattenOptions::default()), f(&FlattenOptions::DEFAULT));
    assert_eq!(
        f(&FlattenOptions::DEFAULT.keep_arrays(true)),
        r#"{"a.b.c":1,"l":[1,[2]],"..x":2}"#
    );
    assert_eq!(
        f(&FlattenOptions::DEFAULT.max_levels(2)),
        r#"{"a.b":{"c":1},"l.0":1,"l.1":[2],".":{"x":2}}"#
    );
    assert_eq!(
        f(&FlattenOptions::DEFAULT.max_levels(1)),
        r#"{"a":{"b":{"c":1}},"l":[1,[2]],"":{"":{"x":2}}}"#
    );
    assert_eq!(
        f(&FlattenOptions::DEFAULT.delimiter("")),
        r#"{"abc":1,"l0":1,"l10":2,"x":2}"#
    );
    assert_eq!(
        f(&FlattenOptions::DEFAULT.delimiter("::")),
        r#"{"a::b::c":1,"l::0":1,"l::1::0":2,"::::x":2}"#
    );
    assert_eq!(
        flatten(&v, &FlattenOptions::DEFAULT.depth_limit(2)).unwrap_err(),
        kerr(ErrorKind::DepthLimit { limit: 2 })
    );
    assert_eq!(
        flatten(&v, &FlattenOptions::DEFAULT.depth_limit(3))
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        flatten(&v, &FlattenOptions::DEFAULT.depth_limit(0)).unwrap_err(),
        kerr(ErrorKind::DepthLimit { limit: 0 })
    );
    // max_levels stops before the depth limit is reached.
    assert!(flatten(&v, &FlattenOptions::DEFAULT.max_levels(1).depth_limit(1)).is_ok());
    for (scalar, expected) in [
        ("null", r#"{"":null}"#),
        ("\"ab\"", r#"{"":"ab"}"#),
        ("7", r#"{"":7}"#),
    ] {
        let flat = flatten(&parse(scalar).unwrap(), &FlattenOptions::DEFAULT).unwrap();
        assert_eq!(stringify(&Value::Object(flat)), expected);
    }
    assert!(
        flatten(&parse("{}").unwrap(), &FlattenOptions::DEFAULT)
            .unwrap()
            .is_empty()
    );
    // A later path wins at the position of the first.
    let dup = parse(r#"{"a.b":1,"c":2,"a":{"b":3}}"#).unwrap();
    assert_eq!(
        stringify(&Value::Object(
            flatten(&dup, &FlattenOptions::DEFAULT).unwrap()
        )),
        r#"{"a.b":3,"c":2}"#
    );
}

/// `__proto__` is an ordinary key: kept at the top, nested, and as a
/// prefix, whatever its value.
#[test]
fn flatten_proto_is_an_ordinary_key() {
    let v = parse(
        r#"{"__proto__":1,"a":{"__proto__":[1,2]},"__proto__x":null,"b":[{"__proto__":{"c":{}}}]}"#,
    )
    .unwrap();
    assert_eq!(
        stringify(&Value::Object(
            flatten(&v, &FlattenOptions::DEFAULT).unwrap()
        )),
        r#"{"__proto__":1,"a.__proto__.0":1,"a.__proto__.1":2,"__proto__x":null,"b.0.__proto__.c":{}}"#
    );
    let csv = json_to_csv(
        &parse(r#"[{"__proto__":null},{"__proto__":[]}]"#).unwrap(),
        &JsonToCsvOptions::RFC4180,
    )
    .unwrap();
    assert_eq!(csv, "__proto__\r\n\"\"\r\n[]\r\n");
}

#[test]
fn defaults_are_the_rfc4180_presets() {
    assert_eq!(JsonToCsvOptions::default(), JsonToCsvOptions::RFC4180);
    assert_eq!(
        CsvToJsonOptions::default(),
        CsvToJsonOptions::new(Shape::Arrays)
    );
    assert_eq!(ReadOptions::default(), ReadOptions::RFC4180);
    assert_eq!(WriteOptions::default(), WriteOptions::RFC4180);
    // The default writes the header.
    let v = parse(r#"[{"a":1}]"#).unwrap();
    assert_eq!(
        json_to_csv(&v, &JsonToCsvOptions::default()).unwrap(),
        "a\r\n1\r\n"
    );
}

/// Objects with one distinct key each give a rows × columns table; the
/// rows are written straight to the output and the limits stop it.
#[test]
fn sparse_objects_are_bounded() {
    let sparse = |n: usize| {
        let mut rows = Array::new();
        for i in 0..n {
            let mut o = Object::new();
            o.insert(format!("k{i}"), 1.0);
            rows.push(Value::Object(o));
        }
        Value::Array(rows)
    };
    // Small: the expected table.
    assert_eq!(
        json_to_csv(&sparse(3), &JsonToCsvOptions::RFC4180).unwrap(),
        "k0,k1,k2\r\n1,,\r\n,1,\r\n,,1\r\n"
    );
    // 2000 rows: 2000 columns and 4 002 000 cells, within the defaults.
    let v = sparse(2000);
    let out = json_to_csv(&v, &JsonToCsvOptions::RFC4180).unwrap();
    assert_eq!(out.len(), 4_014_891);
    let opts = JsonToCsvOptions::RFC4180;
    assert_eq!(
        json_to_csv(&v, &opts.clone().max_columns(1999)).unwrap_err(),
        lim(Limit::Columns, 1999)
    );
    assert!(json_to_csv(&v, &opts.clone().max_columns(2000)).is_ok());
    assert_eq!(
        json_to_csv(&v, &opts.clone().max_cells(1_000_000)).unwrap_err(),
        lim(Limit::Cells, 1_000_000)
    );
    assert!(json_to_csv(&v, &opts.clone().max_cells(2001 * 2000)).is_ok());
    assert_eq!(
        json_to_csv(&v, &opts.clone().max_output_len(1 << 20)).unwrap_err(),
        lim(Limit::OutputLen, 1 << 20)
    );
    assert!(json_to_csv(&v, &opts.clone().max_output_len(out.len())).is_ok());
    // 20 000 rows would be 400 million cells: refused before writing.
    let big = sparse(20_000);
    assert!(matches!(
        json_to_csv(&big, &opts.clone().max_columns(usize::MAX))
            .unwrap_err()
            .into_kind(),
        ErrorKind::LimitExceeded {
            limit: Limit::Cells,
            ..
        }
    ));
    // Arrays of arrays are limited too (ragged, so with a flexible writer).
    let rows = parse("[[1,2,3],[4]]").unwrap();
    assert!(matches!(
        json_to_csv(&rows, &opts).unwrap_err().kind(),
        ErrorKind::FieldCount { .. }
    ));
    let opts = opts.write(WriteOptions::RFC4180.flexible(true));
    assert_eq!(
        json_to_csv(&rows, &opts.clone().max_columns(2)).unwrap_err(),
        lim(Limit::Columns, 2)
    );
    assert_eq!(
        json_to_csv(&rows, &opts.clone().max_cells(3)).unwrap_err(),
        lim(Limit::Cells, 3)
    );
    assert!(json_to_csv(&rows, &opts.clone().max_cells(4)).is_ok());
    assert_eq!(
        json_to_csv(&rows, &opts.clone().max_output_len(6)).unwrap_err(),
        lim(Limit::OutputLen, 6)
    );
    assert_eq!(
        json_to_csv(&rows, &opts.clone().max_output_len(10)).unwrap(),
        "1,2,3\r\n4\r\n"
    );
}

/// JSON → CSV goes through the strict writer: control characters in
/// strings are refused unless the writer allows them.
#[test]
fn json_to_csv_control_characters() {
    let v = parse(r#"[{"a":"x\ty"}]"#).unwrap();
    let e = json_to_csv(&v, &JsonToCsvOptions::RFC4180).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidOutputCharacter { found: '\t' });
    let at = e.position().unwrap();
    assert_eq!((at.record, at.field), (1, 0));
    let header = parse(r#"{"\u0000":1}"#).unwrap();
    let e = json_to_csv(&header, &JsonToCsvOptions::RFC4180).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }));
    assert_eq!(e.position().unwrap().record, 0);
    let permissive =
        JsonToCsvOptions::RFC4180.write(WriteOptions::RFC4180.allow_control_chars(true));
    assert_eq!(json_to_csv(&v, &permissive).unwrap(), "a\r\nx\ty\r\n");
    let arrays = parse(r#"[["ok","\u0001"]]"#).unwrap();
    let e = json_to_csv(&arrays, &JsonToCsvOptions::RFC4180).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }));
    let at = e.position().unwrap();
    assert_eq!((at.record, at.field), (0, 1));
}

/// CSV → objects does work proportional to the fields read, not to
/// records × header length: many header names and many one-field records.
#[test]
fn csv_to_objects_is_linear() {
    let n = 200_000;
    let mut text = String::new();
    for i in 0..n {
        if i > 0 {
            text.push(',');
        }
        text.push_str(&format!("h{i}"));
    }
    text.push_str(&"\r\n".repeat(n + 1));
    let opts = CsvToJsonOptions::new(Shape::Objects).read(ReadOptions::RFC4180.flexible(true));
    let start = std::time::Instant::now();
    let v = csv_to_json(&text, &opts).unwrap();
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), n);
    assert_eq!(stringify(&rows[0]), r#"{"h0":""}"#);
    // Quadratic work would be 4e10 steps.
    assert!(start.elapsed().as_secs() < 30);
}

/// `ascii_only`, the control rule and `lenient_quotes` apply in every
/// reader state, including text after a closing quote.
#[test]
fn character_rules_in_every_state() {
    let strict = ReadOptions::RFC4180;
    let lenient = strict.clone().lenient_quotes(true);
    let ascii = lenient.clone().ascii_only(true);
    // After a closing quote, with lenient quotes.
    assert!(matches!(
        ascii.read("\"a\"\0").unwrap_err().into_kind(),
        ErrorKind::InvalidCharacter { found: '\0', .. }
    ));
    assert!(matches!(
        lenient.read("\"a\"\0").unwrap_err().into_kind(),
        ErrorKind::InvalidCharacter { found: '\0', .. }
    ));
    assert!(matches!(
        ascii.read("\"a\"é").unwrap_err().into_kind(),
        ErrorKind::InvalidCharacter { found: 'é', .. }
    ));
    assert_eq!(lenient.read("\"a\"é").unwrap(), [["aé"]]);
    assert_eq!(ascii.read("\"a\"b\"c").unwrap(), [["ab\"c"]]);
    assert_eq!(
        lenient
            .clone()
            .allow_control_chars(true)
            .read("\"a\"\0")
            .unwrap(),
        [["a\0"]]
    );
    let pos = ascii.read("x,\"a\"\u{7f}").unwrap_err().position().unwrap();
    assert_eq!((pos.byte, pos.column), (5, 6));
    // A bare line break after a closing quote is still not data.
    assert!(matches!(
        lenient.read("\"a\"\nb").unwrap_err().into_kind(),
        ErrorKind::InvalidLineBreak
    ));
    assert_eq!(
        lenient
            .clone()
            .terminator(Terminator::Char(';'))
            .read("\"a\"\nb")
            .unwrap(),
        [["a\nb"]]
    );
    // Unquoted fields, quoted fields, after the closing quote: every
    // combination of the three rules.
    for ascii_only in [false, true] {
        for controls in [false, true] {
            for lenient_quotes in [false, true] {
                let opts = ReadOptions::RFC4180
                    .ascii_only(ascii_only)
                    .allow_control_chars(controls)
                    .lenient_quotes(lenient_quotes);
                for (text, after_quote) in [
                    ("a\u{1}", false),
                    ("\"a\u{1}\"", false),
                    ("\"a\"\u{1}", true),
                    ("aé", false),
                    ("\"aé\"", false),
                    ("\"a\"é", true),
                ] {
                    let control = text.contains('\u{1}');
                    let ok = !(after_quote && !lenient_quotes)
                        && !(control && !controls)
                        && !(!control && ascii_only);
                    assert_eq!(opts.read(text).is_ok(), ok, "{opts:?} {text:?}");
                }
            }
        }
    }
    // LENIENT reads everything, control characters included.
    assert_eq!(ReadOptions::LENIENT.read("\"a\"\0\t").unwrap(), [["a\0\t"]]);
}

#[test]
fn errors_display_and_source() {
    use std::error::Error as _;
    for e in [
        kerr(ErrorKind::InvalidOptions { reason: "x" }),
        kerr(ErrorKind::DepthLimit { limit: 3 }),
        lim(Limit::Cells, 1),
        kerr(ErrorKind::InvalidOutputCharacter { found: '\0' }),
        kerr(ErrorKind::InvalidUtf8),
        kerr(ErrorKind::DuplicateHeader {
            name: "a".into(),
            column: 1,
        }),
        read("a\"").unwrap_err(),
        read("\"a\"x").unwrap_err(),
        read("\"a").unwrap_err(),
        read("a\nb").unwrap_err(),
        ReadOptions::RFC4180
            .ascii_only(true)
            .read("\u{7f}")
            .unwrap_err(),
        read("a\r\nb,c").unwrap_err(),
    ] {
        assert!(!e.to_string().is_empty());
        assert!(e.source().is_none());
    }
}

/// Review round 2, finding 1: column names are discovered from a borrowed
/// path, and the column, cell and header-length limits are checked before
/// a name is stored, so a long shared prefix with many leaves is refused
/// without building every key.
#[test]
fn column_names_are_bounded_before_allocation() {
    // A 1023-level chain of "a" ending in 20 000 leaves: ~140 KB of JSON
    // whose flattened keys total ~41 MB.
    let mut leaf = Object::new();
    for i in 0..20_000 {
        leaf.insert(format!("k{i}"), 1.0);
    }
    let mut v = Value::Object(leaf);
    for _ in 0..1023 {
        let mut o = Object::new();
        o.insert("a", v);
        v = Value::Object(o);
    }
    let rows = Value::Array(vec![v].into());
    let opts = JsonToCsvOptions::RFC4180;
    assert_eq!(
        json_to_csv(&rows, &opts.clone().max_columns(1)).unwrap_err(),
        lim(Limit::Columns, 1)
    );
    assert_eq!(
        json_to_csv(&rows, &opts).unwrap_err(),
        lim(Limit::HeaderLen, 16 << 20)
    );
    // A single path longer than the budget is refused as it is reached.
    assert_eq!(
        json_to_csv(&rows, &opts.clone().max_header_len(100)).unwrap_err(),
        lim(Limit::HeaderLen, 100)
    );

    // The budget counts UTF-8 bytes of the distinct names, header or not:
    // "ab" + "c.d" + "é" (2 bytes) + a lone surrogate (U+FFFD, 3 bytes).
    let mut o = Object::new();
    o.insert("ab", 1.0);
    let mut c = Object::new();
    c.insert("d", 2.0);
    o.insert("c", Value::Object(c));
    o.insert("é", 3.0);
    o.insert(utilify_js_json::JsString::from_code_units(&[0xd800]), 4.0);
    let rows = Value::Array(vec![Value::Object(o.clone()), Value::Object(o)].into());
    for header in [true, false] {
        let opts = JsonToCsvOptions::RFC4180.header(header);
        assert!(json_to_csv(&rows, &opts.clone().max_header_len(10)).is_ok());
        assert_eq!(
            json_to_csv(&rows, &opts.clone().max_header_len(9)).unwrap_err(),
            lim(Limit::HeaderLen, 9)
        );
    }
    assert_eq!(
        json_to_csv(&rows, &JsonToCsvOptions::RFC4180).unwrap(),
        "ab,c.d,é,\u{fffd}\r\n1,2,3,4\r\n1,2,3,4\r\n"
    );

    // The cell limit is applied while columns are found: 3 records × 2.
    let v = parse(r#"[{"a":1},{"b":1}]"#).unwrap();
    assert_eq!(
        json_to_csv(&v, &JsonToCsvOptions::RFC4180.max_cells(5)).unwrap_err(),
        lim(Limit::Cells, 5)
    );
    assert!(json_to_csv(&v, &JsonToCsvOptions::RFC4180.max_cells(6)).is_ok());

    // A path that occurs twice still gives the later value at the first
    // position, as `flatten` does.
    let v = parse(r#"[{"a.b":1,"x":0,"a":{"b":2}}]"#).unwrap();
    assert_eq!(
        json_to_csv(&v, &JsonToCsvOptions::RFC4180).unwrap(),
        "a.b,x\r\n2,0\r\n"
    );
}

/// Review round 2, finding 2: the output length is checked before a field
/// is built or appended, and exactly at the boundary.
#[test]
fn output_len_is_checked_before_appending() {
    // A 16 MiB string of quotes (32 MiB escaped) is refused up front.
    let v = Value::Array(vec![Value::from("\"".repeat(16 << 20))].into());
    assert_eq!(
        json_to_csv(&v, &JsonToCsvOptions::RFC4180.max_output_len(1)).unwrap_err(),
        lim(Limit::OutputLen, 1)
    );
    // Exact lengths: quoted and escaped fields, delimiters, line endings,
    // and containers written as JSON text.
    let cases = [
        (r#"[["a\"b"]]"#, "\"a\"\"b\"\r\n"),
        (r#"[["é,", 1, true, null]]"#, "\"é,\",1,true,\r\n"),
        (
            r#"[[[1,"x"], {"k": [null]}]]"#,
            "\"[1,\"\"x\"\"]\",\"{\"\"k\"\":[null]}\"\r\n",
        ),
        (r#"[{"a": [1, 2]}]"#, "a\r\n\"[1,2]\"\r\n"),
    ];
    for (json, csv) in cases {
        let v = parse(json).unwrap();
        let opts = JsonToCsvOptions::RFC4180.flatten(FlattenOptions::DEFAULT.keep_arrays(true));
        assert_eq!(json_to_csv(&v, &opts).unwrap(), csv, "{json}");
        for max in 0..csv.len() {
            assert_eq!(
                json_to_csv(&v, &opts.clone().max_output_len(max))
                    .unwrap_err()
                    .into_kind(),
                ErrorKind::LimitExceeded {
                    limit: Limit::OutputLen,
                    max
                },
                "{json} {max}"
            );
        }
        assert!(json_to_csv(&v, &opts.clone().max_output_len(csv.len())).is_ok());
    }
}

/// Review round 2, finding 3: `ascii_only` applies to every character that
/// enters a field, including non-ASCII structural characters used as data.
#[test]
fn ascii_only_has_no_structural_bypass() {
    let invalid = |opts: &ReadOptions, text: &str| match opts.read(text).map_err(Error::into_kind) {
        Err(ErrorKind::InvalidCharacter { found }) => found,
        other => panic!("{text:?}: {other:?}"),
    };
    let e = ReadOptions::RFC4180.ascii_only(true).delimiter('é');
    assert_eq!(invalid(&e, "\"é\""), 'é');
    assert_eq!(e.read("a\u{e9}b").unwrap(), [["a", "b"]]);
    let q = ReadOptions::RFC4180.ascii_only(true).quote(Some('é'));
    assert_eq!(invalid(&q, "éééé"), 'é');
    assert_eq!(q.read("éa,bé").unwrap(), [["a,b"]]);
    let lq = q.clone().lenient_quotes(true);
    assert_eq!(invalid(&lq, "aé"), 'é');
    assert_eq!(invalid(&lq, "éaéé"), 'é');
    let t = ReadOptions::RFC4180
        .ascii_only(true)
        .terminator(Terminator::Char('é'));
    assert_eq!(invalid(&t, "\"aéb\""), 'é');
    assert_eq!(t.read("aéb").unwrap(), [["a"], ["b"]]);
    // Without ascii_only these are data.
    let e = ReadOptions::RFC4180.delimiter('é');
    assert_eq!(e.read("\"é\"").unwrap(), [["é"]]);
    // Structural control characters inside quotes are still exempt from
    // the control rule (but not from ascii_only, which they pass).
    let tab = ReadOptions::RFC4180.ascii_only(true).delimiter('\t');
    assert_eq!(tab.read("\"a\tb\"\tc").unwrap(), [["a\tb", "c"]]);
}

/// Review round 2, finding 4: U+FEFF cannot be structural while a leading
/// BOM is stripped.
#[test]
fn bom_cannot_be_structural_while_stripped() {
    let bom = '\u{feff}';
    for (opts, text) in [
        (ReadOptions::RFC4180.delimiter(bom), "\u{feff}a"),
        (ReadOptions::RFC4180.delimiters(&[',', bom]), "\u{feff}a"),
        (ReadOptions::RFC4180.quote(Some(bom)), "\u{feff}a\u{feff}"),
        (
            ReadOptions::RFC4180.terminator(Terminator::Char(bom)),
            "\u{feff}a",
        ),
    ] {
        assert!(matches!(
            opts.read(text).map_err(Error::into_kind),
            Err(ErrorKind::InvalidOptions { .. })
        ));
        // With stripping off, U+FEFF is an ordinary structural character.
        assert!(opts.strip_bom(false).read(text).is_ok(), "{text:?}");
    }
    // The writer never makes U+FEFF structural: its output could start
    // with it and lose it to a BOM-stripping reader.
    for w in [
        WriteOptions::RFC4180.delimiter(bom),
        WriteOptions::RFC4180.quote(bom),
        WriteOptions::RFC4180.line_ending(LineEnding::Char(bom)),
    ] {
        assert!(matches!(
            w.write(&[["", "a"]]).unwrap_err().kind(),
            ErrorKind::InvalidOptions { .. }
        ));
    }
}
