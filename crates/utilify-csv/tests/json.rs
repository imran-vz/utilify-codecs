//! CSV ⇄ `serde_json::Value`: shapes, cells equal to `serde_json`'s own
//! text, flattening against a naive reference, limits at their boundaries,
//! and deep values on a small stack.
#![cfg(feature = "serde_json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
use serde_json::{Map, Value, json};
use utilify_csv::json::{csv_to_json, flatten, json_to_csv};
use utilify_csv::{
    CsvToJsonOptions, ErrorKind, FlattenOptions, JsonToCsvOptions, Limit, QuoteStyle, ReadOptions,
    Shape, WriteOptions,
};

fn limit_of(e: &utilify_csv::Error) -> Limit {
    match e.kind() {
        ErrorKind::LimitExceeded { limit, .. } => *limit,
        other => panic!("{other:?}"),
    }
}

#[test]
fn shapes() {
    let opts = CsvToJsonOptions::new(Shape::Objects);
    assert_eq!(
        csv_to_json("b,a\r\n1,2\r\n3,4\r\n", &opts).unwrap(),
        json!([{"b": "1", "a": "2"}, {"b": "3", "a": "4"}])
    );
    assert_eq!(
        csv_to_json("a,b\r\n1,2", &CsvToJsonOptions::default()).unwrap(),
        json!([["a", "b"], ["1", "2"]])
    );
    assert_eq!(
        csv_to_json("a,a\r\n1,2", &opts).unwrap_err().into_kind(),
        ErrorKind::DuplicateHeader {
            name: "a".into(),
            column: 1
        }
    );
    assert_eq!(
        csv_to_json("a,a\r\n1,2", &opts.clone().duplicate_headers(true)).unwrap(),
        json!([{"a": "2"}])
    );
    let csv = |v: Value| json_to_csv(&v, &JsonToCsvOptions::RFC4180);
    assert_eq!(
        csv(json!([{"a": 1, "b": {"c": [true, null]}}, {"d": "x,y"}])).unwrap(),
        "a,b.c.0,b.c.1,d\r\n1,true,,\r\n,,,\"x,y\"\r\n"
    );
    let obj = json!({"k": [1.5, "q\"\n"]});
    let cell = serde_json::to_string(&obj).unwrap();
    let want = WriteOptions::RFC4180
        .flexible(true)
        .write(&[vec!["1", "s", cell.as_str()], vec!["t"], vec![]])
        .unwrap();
    let flexible = JsonToCsvOptions::RFC4180.write(WriteOptions::RFC4180.flexible(true));
    let rows = json!([[1, "s", obj], "t", []]);
    assert_eq!(json_to_csv(&rows, &flexible).unwrap(), want);
    // Strictly, rows of different lengths are refused.
    assert!(matches!(
        csv(rows).unwrap_err().kind(),
        ErrorKind::FieldCount { .. }
    ));
    assert!(matches!(
        csv(json!(5)).unwrap_err().kind(),
        ErrorKind::NotTabular { .. }
    ));
    assert_eq!(
        csv(json!([{"a": 1}, 2])).unwrap_err().into_kind(),
        ErrorKind::NotTabular {
            pointer: "/1".into(),
            expected: "an object, like the other rows",
            found: "number"
        }
    );
    // Round trip of flat string objects.
    let v = json!([{"name": "a,b", "note": "x\"y\nz"}, {"name": "", "note": " "}]);
    let text = json_to_csv(&v, &JsonToCsvOptions::RFC4180).unwrap();
    assert_eq!(csv_to_json(&text, &opts).unwrap(), v);
}

#[test]
fn flatten_options() {
    let v = json!({"a": {"b": {"c": 1}}, "l": [1, [2]], "": {"": {"x": 2}}});
    let f = |o: &FlattenOptions| Value::Object(flatten(&v, o).unwrap());
    assert_eq!(
        f(&FlattenOptions::DEFAULT),
        json!({"a.b.c": 1, "l.0": 1, "l.1.0": 2, "..x": 2})
    );
    assert_eq!(
        f(&FlattenOptions::DEFAULT.keep_arrays(true).delimiter("/")),
        json!({"a/b/c": 1, "l": [1, [2]], "//x": 2})
    );
    assert_eq!(
        flatten(&v, &FlattenOptions::DEFAULT.depth_limit(2))
            .unwrap_err()
            .into_kind(),
        ErrorKind::DepthLimit { limit: 2 }
    );
    assert_eq!(
        Value::Object(flatten(&json!(7), &FlattenOptions::DEFAULT).unwrap()),
        json!({"": 7})
    );
    // Multi-byte keys split anywhere in the trie still come out whole.
    let v = json!({"é": {"è": 1}, "éa": 2, "😀": {"😁": 3}});
    assert_eq!(
        Value::Object(flatten(&v, &FlattenOptions::DEFAULT.delimiter("")).unwrap()),
        json!({"éè": 1, "éa": 2, "😀😁": 3})
    );
    assert_eq!(
        json_to_csv(
            &json!([v]),
            &JsonToCsvOptions::RFC4180.flatten(FlattenOptions::DEFAULT.delimiter(""))
        )
        .unwrap(),
        "éè,éa,😀😁\r\n1,2,3\r\n"
    );
}

#[test]
fn limits() {
    let v = json!([{"a": 1, "bb": {"c": 2}}, {"d": 3}]);
    let opts = JsonToCsvOptions::RFC4180;
    let out = json_to_csv(&v, &opts).unwrap();
    assert_eq!(out, "a,bb.c,d\r\n1,2,\r\n,,3\r\n");
    assert!(json_to_csv(&v, &opts.clone().max_output_len(out.len())).is_ok());
    let e = json_to_csv(&v, &opts.clone().max_output_len(out.len() - 1)).unwrap_err();
    assert_eq!(limit_of(&e), Limit::OutputLen);
    // Names: "a" + "bb.c" + "d" = 6 bytes.
    assert!(json_to_csv(&v, &opts.clone().max_header_len(6)).is_ok());
    assert_eq!(
        limit_of(&json_to_csv(&v, &opts.clone().max_header_len(5)).unwrap_err()),
        Limit::HeaderLen
    );
    assert_eq!(
        limit_of(&json_to_csv(&v, &opts.clone().max_columns(2)).unwrap_err()),
        Limit::Columns
    );
    assert_eq!(
        limit_of(&json_to_csv(&v, &opts.clone().max_cells(8)).unwrap_err()),
        Limit::Cells
    );
    assert!(json_to_csv(&v, &opts.clone().max_cells(9)).is_ok());
    // Text budget of csv_to_json.
    let text = "id,name\r\n1,Ada\r\n";
    let need = 2 + 1 + 4 + 3;
    let o = CsvToJsonOptions::new(Shape::Objects);
    assert!(csv_to_json(text, &o.clone().max_text_len(need)).is_ok());
    assert_eq!(
        limit_of(&csv_to_json(text, &o.max_text_len(need - 1)).unwrap_err()),
        Limit::TextLen
    );
    // A 16 MiB string of quotes is refused before being copied.
    let big = json!([["\"".repeat(16 << 20)]]);
    assert_eq!(
        limit_of(&json_to_csv(&big, &opts.clone().max_output_len(1)).unwrap_err()),
        Limit::OutputLen
    );
    // The writer's rules apply: control characters, quote styles.
    let e = json_to_csv(&json!([["a\u{1}"]]), &opts).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }));
    let never = opts
        .clone()
        .write(WriteOptions::RFC4180.quote_style(QuoteStyle::Never));
    assert_eq!(
        json_to_csv(&json!([["a,b"]]), &never)
            .unwrap_err()
            .into_kind(),
        ErrorKind::NeedsQuotes
    );
}

/// A path-length check before each path is extended: a 126-deep chain of
/// 64 KiB keys with a leaf at every level would need ~0.5 GB of column
/// names; it is refused at the header budget, quickly, without building a
/// name.
#[test]
fn long_key_chains_are_refused_early() {
    let key = "k".repeat(64 << 10);
    let mut v = json!(1);
    for _ in 0..126 {
        let mut o = Map::new();
        o.insert(key.clone(), v);
        o.insert("x".into(), json!(1));
        v = Value::Object(o);
    }
    let start = std::time::Instant::now();
    let e = json_to_csv(&json!([v]), &JsonToCsvOptions::RFC4180).unwrap_err();
    assert_eq!(limit_of(&e), Limit::HeaderLen);
    let e = flatten(&v, &FlattenOptions::DEFAULT).unwrap_err();
    assert_eq!(limit_of(&e), Limit::KeysLen);
    assert!(start.elapsed().as_secs() < 10);
}

#[test]
fn deep_values_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            // Built without recursion; dropped by unwinding it by hand
            // (serde_json's own drop recurses).
            let depth = 100_000;
            let mut v = json!([1]);
            for _ in 0..depth {
                v = Value::Array(vec![v]);
            }
            let rows = json!([[0]]);
            let mut cell = rows;
            cell[0][0] = v;
            let out = json_to_csv(&cell, &JsonToCsvOptions::RFC4180).unwrap();
            assert!(out.starts_with("[[[") && out.contains("[1]") && out.ends_with("]]]\r\n"));
            assert_eq!(out.len(), 2 * (depth + 1) + 1 + 2);
            let unlimited = FlattenOptions::DEFAULT.depth_limit(usize::MAX);
            let mut obj = json!(1);
            for _ in 0..depth {
                let mut o = Map::new();
                o.insert("a".into(), obj);
                obj = Value::Object(o);
            }
            assert_eq!(flatten(&obj, &unlimited).unwrap().len(), 1);
            assert!(matches!(
                flatten(&obj, &FlattenOptions::DEFAULT).unwrap_err().kind(),
                ErrorKind::DepthLimit { limit: 1024 }
            ));
            for mut v in [cell, obj] {
                // Unnest iteratively.
                loop {
                    let next = match &mut v {
                        Value::Array(a) => a.pop(),
                        Value::Object(o) => o.remove("a"),
                        _ => None,
                    };
                    match next {
                        Some(n) => v = n,
                        None => break,
                    }
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(Value::from),
        "[a\",\\\\\n\u{1}é😀]{0,4}".prop_map(Value::from),
    ];
    leaf.prop_recursive(4, 32, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map("[ab.é]{0,2}", inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// The naive reference: recursive, full path strings.
fn reference_flatten(v: &Value, path: Option<String>, delim: &str, out: &mut Vec<(String, Value)>) {
    let entries: Vec<(String, &Value)> = match v {
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => return out.push((path.unwrap_or_default(), v.clone())),
    };
    for (k, child) in entries {
        let p = match &path {
            None => k,
            Some(p) => format!("{p}{delim}{k}"),
        };
        let nonempty = match child {
            Value::Object(o) => !o.is_empty(),
            Value::Array(a) => !a.is_empty(),
            _ => false,
        };
        if nonempty {
            reference_flatten(child, Some(p), delim, out);
        } else {
            out.push((p, child.clone()));
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// A container cell is exactly `serde_json::to_string`, measured
    /// exactly (the output limit holds at its boundary).
    #[test]
    fn cells_are_serde_json_text(v in value()) {
        let text = match &v {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            Value::Bool(_) | Value::Number(_) => v.to_string(),
            _ => serde_json::to_string(&v).unwrap(),
        };
        let w = WriteOptions::RFC4180.allow_control_chars(true);
        let expected = w.write(&[[text.as_str(), "x"]]).unwrap();
        let rows = json!([[v, "x"]]);
        let opts = JsonToCsvOptions::RFC4180.write(w);
        prop_assert_eq!(&json_to_csv(&rows, &opts).unwrap(), &expected);
        prop_assert!(json_to_csv(&rows, &opts.clone().max_output_len(expected.len())).is_ok());
        prop_assert!(json_to_csv(&rows, &opts.max_output_len(expected.len() - 1)).is_err());
    }

    #[test]
    fn flatten_matches_reference(v in value(), delim in prop_oneof![Just("."), Just(""), Just("é")]) {
        let mut leaves = Vec::new();
        if matches!(v, Value::Object(_) | Value::Array(_)) {
            reference_flatten(&v, None, delim, &mut leaves);
        } else {
            leaves.push((String::new(), v.clone()));
        }
        let mut want = Map::new();
        for (k, x) in leaves {
            want.insert(k, x);
        }
        let got = flatten(&v, &FlattenOptions::DEFAULT.delimiter(delim)).unwrap();
        prop_assert_eq!(got, want);
    }

    #[test]
    fn json_to_csv_output_reads_back(v in value()) {
        if let Ok(text) = json_to_csv(&v, &JsonToCsvOptions::RFC4180.write(WriteOptions::RFC4180.allow_control_chars(true))) {
            prop_assert!(ReadOptions::RFC4180.flexible(true).allow_control_chars(true).read(&text).is_ok());
        }
    }
}
