//! Property tests: write → read round trips, CSV → JSON → CSV round trips,
//! and "never panics" on arbitrary input for every entry point.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
use utilify_csv::js::{csv_to_json, flatten, json_to_csv};
use utilify_csv::{
    CsvToJsonOptions, Error, ErrorKind, FlattenOptions, JsonToCsvOptions, Limit, LineEnding,
    QuoteStyle, ReadOptions, Shape, Terminator, WriteOptions,
};

fn lim(limit: Limit, max: usize) -> Error {
    Error::from(ErrorKind::LimitExceeded { limit, max })
}
use utilify_js_json::{Array, JsString, Object, Value};

/// Characters that exercise every rule.
fn field() -> impl Strategy<Value = String> {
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
            Just('|'),
            Just('\u{feff}'),
            Just('é'),
            Just('😀'),
            Just('a'),
            Just('1'),
            any::<char>(),
        ],
        0..8,
    )
    .prop_map(|c| c.into_iter().collect())
}

fn records() -> impl Strategy<Value = Vec<Vec<String>>> {
    prop::collection::vec(prop::collection::vec(field(), 1..5), 0..6)
}

/// Writer and reader options that agree with each other.
fn dialect() -> impl Strategy<Value = (WriteOptions, ReadOptions)> {
    (
        prop_oneof![Just(','), Just(';'), Just('\t'), Just('|'), Just('😀')],
        prop_oneof![Just('"'), Just('\'')],
        prop_oneof![Just(0u8), Just(1), Just(2)],
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(delimiter, quote, ending, always, final_ending)| {
            let (line_ending, terminator) = match ending {
                0 => (LineEnding::CrLf, Terminator::CrLf),
                1 => (LineEnding::Lf, Terminator::Any),
                _ => (LineEnding::Char('§'), Terminator::Char('§')),
            };
            let w = WriteOptions::RFC4180
                .allow_control_chars(true)
                .flexible(true)
                .delimiter(delimiter)
                .quote(quote)
                .line_ending(line_ending)
                .quote_style(if always {
                    QuoteStyle::Always
                } else {
                    QuoteStyle::Necessary
                })
                .final_line_ending(final_ending);
            let r = ReadOptions::RFC4180
                .allow_control_chars(true)
                .delimiter(delimiter)
                .quote(Some(quote))
                .terminator(terminator)
                .flexible(true);
            (w, r)
        })
}

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<f64>().prop_map(Value::Number),
        prop::collection::vec(any::<u16>(), 0..4).prop_map(|u| Value::String(JsString::from(u))),
        prop_oneof![
            Just("length"),
            Just("toString"),
            Just("__proto__"),
            Just("0"),
            Just(""),
            Just("a,b")
        ]
        .prop_map(Value::from),
    ];
    leaf.prop_recursive(4, 40, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(|v| Value::Array(Array::from(v))),
            prop::collection::vec(
                (
                    prop_oneof![
                        Just("a".to_owned()),
                        Just("0".to_owned()),
                        Just("".to_owned()),
                        Just("__proto__".to_owned()),
                        Just("length".to_owned()),
                        Just("1".to_owned()),
                        Just("a.b".to_owned()),
                        "[a-c]{0,3}",
                    ],
                    inner
                ),
                0..5
            )
            .prop_map(|kv| {
                let mut o = Object::new();
                for (k, v) in kv {
                    o.insert(k, v);
                }
                Value::Object(o)
            }),
        ]
    })
}

/// Keys that collide once flattened (`""`, `"."`, `"a.b"` against `"a"` +
/// `"b"`), array-index keys out of order, non-ASCII and lone surrogates.
fn tricky_key() -> impl Strategy<Value = JsString> {
    prop_oneof![
        Just(JsString::from("")),
        Just(JsString::from(".")),
        Just(JsString::from("a")),
        Just(JsString::from("b")),
        Just(JsString::from("a.b")),
        Just(JsString::from("ab")),
        Just(JsString::from("0")),
        Just(JsString::from("1")),
        Just(JsString::from("10")),
        Just(JsString::from("01")),
        Just(JsString::from("é")),
        Just(JsString::from_code_units(&[0xd800])),
        Just(JsString::from_code_units(&[0xdc00])),
        Just(JsString::from_code_units(&[0xd83d, 0xde00])),
        "[ab.]{0,3}".prop_map(JsString::from),
    ]
}

fn tricky_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        Just(Value::from(1)),
        Just(Value::from(-1.0000000000000002e-6)),
        Just(Value::from("x,\"y")),
        Just(Value::Array(Array::new())),
        Just(Value::Object(Object::new())),
    ];
    leaf.prop_recursive(4, 48, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(|v| Value::Array(Array::from(v))),
            prop::collection::vec((tricky_key(), inner), 0..5).prop_map(|kv| {
                let mut o = Object::new();
                for (k, v) in kv {
                    o.insert(k, v);
                }
                Value::Object(o)
            }),
        ]
    })
}

fn walk(
    v: &Value,
    path: Option<Vec<u16>>,
    depth: usize,
    flat: (&[u16], bool, usize),
    out: &mut Vec<(Vec<u16>, Value)>,
) {
    let (delim, keep_arrays, max_levels) = flat;
    let entries: Vec<(Vec<u16>, &Value)> = match v {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.as_code_units().to_vec(), v))
            .collect(),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string().encode_utf16().collect(), v))
            .collect(),
        _ => unreachable!(),
    };
    for (k, child) in entries {
        let mut p = match &path {
            None => Vec::new(),
            Some(p) => [p.as_slice(), delim].concat(),
        };
        p.extend(k);
        let recurse = match child {
            Value::Object(o) => !o.is_empty(),
            Value::Array(a) => !a.is_empty() && !keep_arrays,
            _ => false,
        } && (max_levels == 0 || depth < max_levels);
        if recurse {
            walk(child, Some(p), depth + 1, flat, out);
        } else {
            out.push((p, child.clone()));
        }
    }
}

/// A straightforward reference for JSON → CSV of objects: recursive,
/// ECMAScript order from `Object::iter`, full path strings, linear column
/// search. Returns the CSV and the UTF-8 length of the column names.
fn reference_csv(
    rows: &[Value],
    delim: &str,
    keep_arrays: bool,
    max_levels: usize,
    header: bool,
) -> (String, usize, usize) {
    fn text(v: &Value) -> String {
        match v {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => utilify_js_json::number_to_string(*n),
            Value::String(s) => s.to_string_lossy(),
            _ => utilify_js_json::stringify(v),
        }
    }
    let delim: Vec<u16> = delim.encode_utf16().collect();
    let flat = (delim.as_slice(), keep_arrays, max_levels);
    let mut columns: Vec<Vec<u16>> = Vec::new();
    let mut table: Vec<Vec<Option<Value>>> = Vec::new();
    for row in rows {
        let mut leaves = Vec::new();
        walk(row, None, 1, flat, &mut leaves);
        let mut cells: Vec<Option<Value>> = Vec::new();
        for (p, v) in leaves {
            let i = match columns.iter().position(|c| *c == p) {
                Some(i) => i,
                None => {
                    columns.push(p);
                    columns.len() - 1
                }
            };
            if cells.len() <= i {
                cells.resize(i + 1, None);
            }
            cells[i] = Some(v);
        }
        table.push(cells);
    }
    let mut records: Vec<Vec<String>> = Vec::new();
    let names: Vec<String> = columns
        .iter()
        .map(|c| String::from_utf16_lossy(c))
        .collect();
    let names_len = names.iter().map(String::len).sum();
    if header {
        records.push(names);
    }
    for cells in table {
        records.push(
            (0..columns.len())
                .map(|j| {
                    cells
                        .get(j)
                        .cloned()
                        .flatten()
                        .map_or(String::new(), |v| text(&v))
                })
                .collect(),
        );
    }
    let csv = WriteOptions::RFC4180
        .allow_control_chars(true)
        .write(&records)
        .unwrap();
    (csv, names_len, columns.len())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// The trie-based conversion agrees with a naive reference, and every
    /// limit holds exactly at its boundary.
    #[test]
    fn json_to_csv_matches_reference(
        rows in prop::collection::vec(tricky_value(), 1..4),
        delim in prop_oneof![Just("."), Just(""), Just("a"), Just("ab"), Just("..")],
        levels in prop_oneof![Just(0usize), 1usize..4],
        keep_arrays in any::<bool>(),
        header in any::<bool>(),
    ) {
        let rows: Vec<Value> = rows.into_iter().map(|r| match r {
            Value::Object(_) => r,
            other => { let mut o = Object::new(); o.insert("v", other); Value::Object(o) }
        }).collect();
        let flat = FlattenOptions::DEFAULT.delimiter(delim).keep_arrays(keep_arrays).max_levels(levels);
        // `flatten` agrees with the reference walk (later values win, at
        // the position of the first).
        let units: Vec<u16> = delim.encode_utf16().collect();
        for row in &rows {
            let mut leaves = Vec::new();
            walk(row, None, 1, (&units, keep_arrays, levels), &mut leaves);
            let mut expected = Object::new();
            for (k, v) in leaves {
                expected.insert(JsString::from(k), v);
            }
            prop_assert_eq!(flatten(row, &flat).unwrap(), expected);
        }
        let (expected, names_len, columns) = reference_csv(&rows, delim, keep_arrays, levels, header);
        let v = Value::Array(Array::from(rows));
        let opts = JsonToCsvOptions::RFC4180
            .flatten(flat)
            .header(header)
            .write(WriteOptions::RFC4180.allow_control_chars(true));
        let csv = json_to_csv(&v, &opts).unwrap();
        prop_assert_eq!(&csv, &expected);
        prop_assert!(json_to_csv(&v, &opts.clone().max_output_len(csv.len())).is_ok());
        if !csv.is_empty() {
            prop_assert_eq!(
                json_to_csv(&v, &opts.clone().max_output_len(csv.len() - 1)).unwrap_err(),
                lim(Limit::OutputLen, csv.len() - 1)
            );
        }
        prop_assert!(json_to_csv(&v, &opts.clone().max_header_len(names_len)).is_ok());
        if names_len > 0 {
            prop_assert_eq!(
                json_to_csv(&v, &opts.clone().max_header_len(names_len - 1)).unwrap_err(),
                lim(Limit::HeaderLen, names_len - 1)
            );
        }
        prop_assert!(json_to_csv(&v, &opts.clone().max_columns(columns)).is_ok());
        if columns > 0 {
            prop_assert_eq!(
                json_to_csv(&v, &opts.clone().max_columns(columns - 1)).unwrap_err(),
                lim(Limit::Columns, columns - 1)
            );
        }
    }

    #[test]
    fn write_then_read_round_trips(recs in records(), (w, r) in dialect()) {
        let text = w.write(&recs).unwrap();
        prop_assert_eq!(r.read(&text).unwrap(), recs.clone());
        // The strict default too, for RFC 4180 output: it writes exactly the
        // records without control characters, and reads them back.
        match WriteOptions::RFC4180.flexible(true).write(&recs) {
            Ok(rfc) => prop_assert_eq!(ReadOptions::RFC4180.flexible(true).read(&rfc).unwrap(), recs.clone()),
            Err(e) => {
                let ErrorKind::InvalidOutputCharacter { found } = *e.kind() else {
                    return Err(TestCaseError::fail(format!("{e:?}")));
                };
                let at = e.position().unwrap();
                prop_assert!(recs[at.record as usize][at.field as usize].contains(found));
                prop_assert!(found < ' ' || found == '\x7f');
            }
        }
        // The strict default refuses ragged tables (RFC 4180 §2 rule 4).
        let ragged = recs.iter().any(|r| r.len() != recs[0].len());
        if let Err(e) = utilify_csv::write(&recs) {
            prop_assert!(ragged || matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }), "{e:?}");
        } else {
            prop_assert!(!ragged);
        }
    }

    #[test]
    fn strict_writer_refuses_exactly_what_strict_reader_refuses(recs in records()) {
        let has_control = recs.iter().flatten().any(|f| f.chars().any(|c| (c < ' ' && c != '\r' && c != '\n') || c == '\u{7f}'));
        let permissive = WriteOptions::RFC4180.allow_control_chars(true).flexible(true).write(&recs).unwrap();
        prop_assert_eq!(WriteOptions::RFC4180.flexible(true).write(&recs).is_ok(), !has_control);
        prop_assert_eq!(ReadOptions::RFC4180.flexible(true).read(&permissive).is_ok(), !has_control);
    }

    #[test]
    fn rectangular_tables_read_strictly(cols in 1usize..4, rows in prop::collection::vec(prop::collection::vec(field(), 4), 0..5)) {
        let recs: Vec<Vec<String>> = rows.into_iter().map(|mut r| { r.truncate(cols); r }).collect();
        let text = WriteOptions::RFC4180.allow_control_chars(true).write(&recs).unwrap();
        prop_assert_eq!(ReadOptions::RFC4180.allow_control_chars(true).read(&text).unwrap(), recs);
    }

    #[test]
    fn objects_round_trip(keys in prop::collection::btree_set("[a-z,\" \n]{1,4}", 1..4), rows in prop::collection::vec(prop::collection::vec(field(), 4), 0..4)) {
        let keys: Vec<String> = keys.into_iter().filter(|k| !k.contains('.')).collect();
        prop_assume!(!keys.is_empty());
        let mut arr = Array::new();
        for row in &rows {
            let mut o = Object::new();
            for (k, v) in keys.iter().zip(row) {
                o.insert(k.as_str(), v.as_str());
            }
            arr.push(Value::Object(o));
        }
        let v = Value::Array(arr);
        let text = json_to_csv(&v, &JsonToCsvOptions::RFC4180.write(WriteOptions::RFC4180.allow_control_chars(true))).unwrap();
        let back = csv_to_json(&text, &CsvToJsonOptions::new(Shape::Objects).read(ReadOptions::RFC4180.allow_control_chars(true))).unwrap();
        if rows.is_empty() {
            prop_assert_eq!(text, "");
        } else {
            prop_assert_eq!(back, v);
        }
    }

    #[test]
    fn readers_never_panic(text in any::<String>(), delims in prop::collection::vec(any::<char>(), 0..3), quote in any::<Option<char>>(), t in 0u8..3, flags in any::<[bool; 5]>()) {
        let terminator = match t { 0 => Terminator::CrLf, 1 => Terminator::Any, _ => Terminator::Char(';') };
        let opts = ReadOptions::RFC4180
            .delimiters(&delims)
            .quote(quote)
            .terminator(terminator)
            .flexible(flags[0])
            .lenient_quotes(flags[1])
            .allow_control_chars(flags[0] ^ flags[2])
            .strip_bom(flags[2])
            .ascii_only(flags[3])
            .skip_empty_lines(flags[4]);
        if let (Ok(records), true) = (opts.read(&text), flags[3]) {
            prop_assert!(records.iter().flatten().all(|f| f.is_ascii()));
        }
        let _ = opts.read_bytes(text.as_bytes());
        prop_assert!(ReadOptions::LENIENT.read(&text).is_ok());
        let _ = csv_to_json(&text, &CsvToJsonOptions::new(Shape::Objects).read(opts.clone()).duplicate_headers(flags[0]));
    }

    #[test]
    fn bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = ReadOptions::RFC4180.read_bytes(&bytes);
        let _ = ReadOptions::LENIENT.read_bytes(&bytes);
    }

    /// A cell's text, streamed into the output, is exactly the reference
    /// text (`JSON.stringify` for containers), quoted by the writer.
    #[test]
    fn cells_match_stringify(v in json_value(), always in any::<bool>()) {
        let text = match &v {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => utilify_js_json::number_to_string(*n),
            Value::String(s) => s.to_string_lossy(),
            _ => utilify_js_json::stringify(&v),
        };
        let w = WriteOptions::RFC4180
            .allow_control_chars(true)
            .quote_style(if always { QuoteStyle::Always } else { QuoteStyle::Necessary });
        let expected = w.write(&[[text.as_str(), "x"]]).unwrap();
        let rows = Value::Array(Array::from(vec![Value::Array(Array::from(vec![v, Value::from("x")]))]));
        let opts = JsonToCsvOptions::RFC4180.write(w);
        prop_assert_eq!(json_to_csv(&rows, &opts).unwrap(), expected.clone());
        prop_assert!(json_to_csv(&rows, &opts.clone().max_output_len(expected.len())).is_ok());
        prop_assert!(json_to_csv(&rows, &opts.max_output_len(expected.len() - 1)).is_err());
    }

    #[test]
    fn json_to_csv_never_panics(v in json_value(), delim in "[,;\"\n]{0,2}", levels in 0usize..4, keep_arrays in any::<bool>()) {
        let flat = FlattenOptions::DEFAULT.delimiter(delim.as_str()).keep_arrays(keep_arrays).max_levels(levels);
        let _ = flatten(&v, &flat);
        let _ = json_to_csv(&v, &JsonToCsvOptions::RFC4180.flatten(flat).max_cells(64).max_output_len(256));
        // JSON → CSV output always reads back.
        if let Ok(text) = json_to_csv(&v, &JsonToCsvOptions::RFC4180) {
            prop_assert!(ReadOptions::RFC4180.flexible(true).read(&text).is_ok());
        }
    }
}
