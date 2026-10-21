//! Public API behaviour: errors with offsets, limits, lenient decoding
//! switches, layouts and rendering.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::to_value;
use common::{bstr, container, zz};
use utilify_avro::{
    Datum, DecodeOptions, Error, JsonOptions, Layout, Options, Schema, SchemaError, SchemaOptions,
    avro_to_json, decode_datum, decode_datum_exact, read_container, render_records, to_json,
    write_json,
};

fn schema(s: &str) -> Schema {
    Schema::parse(s).unwrap()
}

#[test]
fn errors_carry_offsets() {
    let s = schema(
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"},{"name":"b","type":"string"},{"name":"c","type":"boolean"}]}"#,
    );
    let mut b = zz(1);
    b.extend(bstr(b"ok"));
    b.push(7);
    match decode_datum(&s, &b, &DecodeOptions::SPEC) {
        Err(
            e @ Error::Invalid {
                offset: 4,
                block: None,
                ..
            },
        ) => {
            assert_eq!(e.to_string(), "invalid boolean byte 0x07 at offset 4");
            assert_eq!(e.offset(), Some(4));
        }
        other => panic!("{other:?}"),
    }
    // Invalid UTF-8 is reported at the first bad byte.
    let mut b = zz(1);
    b.extend(bstr(b"ab\xffc"));
    b.push(1);
    assert!(matches!(
        decode_datum(&s, &b, &DecodeOptions::SPEC),
        Err(Error::Invalid { offset: 4, .. })
    ));
    // EOF reports the end of the input.
    assert!(matches!(
        decode_datum(&s, &b[..3], &DecodeOptions::SPEC),
        Err(Error::UnexpectedEof { offset: 3, .. })
    ));
    // An over-long varint.
    let long = Schema::parse("\"long\"").unwrap();
    assert!(matches!(
        decode_datum(&long, &[0xff; 11], &DecodeOptions::SPEC),
        Err(Error::VarintOverflow { offset: 0, .. })
    ));
    assert!(matches!(
        decode_datum(
            &long,
            &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02],
            &DecodeOptions::SPEC
        ),
        Err(Error::VarintOverflow { .. })
    ));
    // int range.
    let int = Schema::parse("\"int\"").unwrap();
    assert!(matches!(
        decode_datum(&int, &zz(1 << 31), &DecodeOptions::SPEC),
        Err(Error::Invalid { offset: 0, .. })
    ));
    // Negative lengths.
    let bytes = Schema::parse("\"bytes\"").unwrap();
    assert!(matches!(
        decode_datum(&bytes, &zz(-1), &DecodeOptions::SPEC),
        Err(Error::Invalid { .. })
    ));
    // Trailing data.
    assert!(matches!(
        decode_datum_exact(&int, &[2, 2], &DecodeOptions::SPEC),
        Err(Error::TrailingData { offset: 1, .. })
    ));
    // Union index.
    let u = Schema::parse(r#"["null","int"]"#).unwrap();
    assert!(matches!(
        decode_datum(&u, &zz(2), &DecodeOptions::SPEC),
        Err(Error::Invalid { .. })
    ));
    assert!(matches!(
        decode_datum(&u, &zz(-1), &DecodeOptions::SPEC),
        Err(Error::Invalid { .. })
    ));
}

#[test]
fn block_errors_name_the_block() {
    let file = container("\"int\"", None, &[(1, &zz(1)), (1, &[0xff])]);
    match read_container(&file, &DecodeOptions::SPEC) {
        Err(e @ Error::UnexpectedEof { block: Some(1), .. }) => {
            assert!(e.to_string().contains("block 1"))
        }
        other => panic!("{other:?}"),
    }
    let file = container("\"int\"", Some("deflate"), &[(1, &[0xff, 0xff])]);
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::Codec { block: 0, .. })
    ));
}

#[test]
fn schema_errors_have_paths() {
    let e = Schema::parse(r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"},{"name":"b","type":{"type":"array","items":"nope"}}]}"#).unwrap_err();
    assert_eq!(e.path(), Some("/fields/1/type/items"));
    assert!(e.to_string().contains("unknown type \"nope\""), "{e}");
    let e = Schema::parse(r#"["int",{"type":"map","values":"int"},"int"]"#).unwrap_err();
    assert_eq!(e.path(), Some("/2"));
    let e = Schema::parse("{").unwrap_err();
    assert!(matches!(e, SchemaError::Json { .. }));
    assert_eq!(e.line_column(), Some((1, 2)));
    let e = Schema::parse(
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int","order":"up"}]}"#,
    )
    .unwrap_err();
    assert_eq!(e.path(), Some("/fields/0"));
}

#[test]
fn zero_size_and_block_limits() {
    // 2^40 nulls in three bytes.
    let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
    let mut b = zz(1 << 40);
    b.push(0);
    assert!(matches!(
        decode_datum(&s, &b, &DecodeOptions::SPEC),
        Err(Error::LimitExceeded { .. })
    ));
    let mut b = zz(1000);
    b.push(0);
    let (d, _) = decode_datum(&s, &b, &DecodeOptions::SPEC).unwrap();
    assert_eq!(d.into_array().map(|v| v.len()), Some(1000));
    assert!(decode_datum(&s, &b, &DecodeOptions::SPEC.max_zero_size_items(999)).is_err());
    // Counts larger than the data could hold fail at once.
    let s = Schema::parse(r#"{"type":"array","items":"double"}"#).unwrap();
    assert!(matches!(
        decode_datum(&s, &[0x80, 0x80, 0x80, 0x08, 0, 0, 0], &DecodeOptions::SPEC),
        Err(Error::UnexpectedEof { .. })
    ));
    // Decompressed block size.
    let mut deflated = vec![0x01];
    let raw = [zz(5), zz(6)].concat();
    deflated.extend((raw.len() as u16).to_le_bytes());
    deflated.extend((!(raw.len() as u16)).to_le_bytes());
    deflated.extend(&raw);
    let file = container("\"int\"", Some("deflate"), &[(2, &deflated)]);
    assert_eq!(
        read_container(&file, &DecodeOptions::SPEC)
            .unwrap()
            .records
            .len(),
        2
    );
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC.max_block_size(1)),
        Err(Error::LimitExceeded { block: Some(0), .. })
    ));
}

#[test]
fn longs_keep_64_bits() {
    let s = Schema::parse("\"long\"").unwrap();
    for v in [0, 5, -1, (1 << 53) + 1, -(1 << 53) - 1, i64::MAX, i64::MIN] {
        assert_eq!(
            decode_datum_exact(&s, &zz(v), &DecodeOptions::SPEC).unwrap(),
            Datum::Long(v)
        );
        assert_eq!(to_json(&s, &Datum::Long(v)).unwrap(), v.to_string());
    }
}

#[test]
fn lenient_decoding() {
    let s = Schema::parse("\"string\"").unwrap();
    let bad = bstr(b"a\xffb\xe2\x82");
    assert!(decode_datum(&s, &bad, &DecodeOptions::SPEC).is_err());
    assert_eq!(
        decode_datum(&s, &bad, &DecodeOptions::SPEC.lossy_utf8(true))
            .unwrap()
            .0,
        Datum::String("a\u{fffd}b\u{fffd}".into())
    );
    // Booleans other than 0 and 1 are always an error.
    let b = Schema::parse("\"boolean\"").unwrap();
    assert!(decode_datum(&b, &[2], &DecodeOptions::SPEC.lossy_utf8(true)).is_err());

    // A block holding more data than its count says.
    let unchecked = DecodeOptions::SPEC.check_block_sizes(false);
    let file = container("\"int\"", None, &[(1, &[zz(1), zz(2)].concat())]);
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::TrailingData { block: Some(0), .. })
    ));
    assert_eq!(read_container(&file, &unchecked).unwrap().records.len(), 1);
    // An array block byte size that does not match its items.
    let a = Schema::parse(r#"{"type":"array","items":"int"}"#).unwrap();
    let bytes = [zz(-1), zz(5), zz(7), zz(0)].concat();
    assert!(decode_datum(&a, &bytes, &DecodeOptions::SPEC).is_err());
    assert_eq!(
        decode_datum_exact(&a, &bytes, &unchecked).unwrap(),
        Datum::Array(vec![Datum::Int(7)])
    );

    // A truncated last block is dropped.
    let file = container("\"int\"", None, &[(1, &zz(1)), (1, &zz(2))]);
    let truncated = &file[..file.len() - 1];
    assert!(read_container(truncated, &DecodeOptions::SPEC).is_err());
    let c = read_container(truncated, &DecodeOptions::SPEC.allow_truncated(true)).unwrap();
    assert_eq!(c.records.len(), 1);
    assert_eq!(c.blocks, 1);
    assert!(c.truncated);
    assert!(
        !read_container(&file, &DecodeOptions::SPEC)
            .unwrap()
            .truncated
    );
    // A truncated header is still an error.
    let lenient = Options::SPEC.decode(DecodeOptions::SPEC.allow_truncated(true));
    assert!(matches!(
        avro_to_json(&file[..10], &lenient),
        Err(Error::UnexpectedEof { block: None, .. })
    ));
    assert!(matches!(
        avro_to_json(b"hello world", &Options::SPEC),
        Err(Error::BadMagic)
    ));
}

#[test]
fn null_records_are_kept() {
    let file = container(
        r#"["null","int"]"#,
        None,
        &[(3, &[zz(1), zz(4), zz(0), zz(1), zz(6)].concat())],
    );
    assert_eq!(
        avro_to_json(&file, &Options::SPEC.layout(Layout::Lines)).unwrap(),
        "{\"int\":4}\nnull\n{\"int\":6}\n"
    );
}

#[test]
fn layouts() {
    let one = container("\"int\"", None, &[(1, &zz(1))]);
    let two = container(
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"bytes"}]}"#,
        None,
        &[(2, &[bstr(&[0, 255]), bstr(b"")].concat())],
    );
    let none = container("\"int\"", None, &[]);
    let lines = Options::SPEC.layout(Layout::Lines);
    let compact = Options::SPEC.layout(Layout::Array { indent: 0 });
    assert_eq!(avro_to_json(&one, &Options::SPEC).unwrap(), "[\n  1\n]");
    assert_eq!(avro_to_json(&one, &compact).unwrap(), "[1]");
    assert_eq!(avro_to_json(&one, &lines).unwrap(), "1\n");
    assert_eq!(avro_to_json(&none, &Options::SPEC).unwrap(), "[]");
    assert_eq!(avro_to_json(&none, &compact).unwrap(), "[]");
    assert_eq!(avro_to_json(&none, &lines).unwrap(), "");
    assert_eq!(
        avro_to_json(&two, &Options::SPEC.layout(Layout::Array { indent: 4 })).unwrap(),
        "[\n    {\n        \"a\": \"\\u0000\u{ff}\"\n    },\n    {\n        \"a\": \"\"\n    }\n]"
    );
    assert_eq!(
        avro_to_json(&two, &lines).unwrap(),
        "{\"a\":\"\\u0000\u{ff}\"}\n{\"a\":\"\"}\n"
    );
    let c = read_container(&two, &DecodeOptions::SPEC).unwrap();
    assert_eq!(
        render_records(
            &c.schema,
            &c.records,
            Layout::Array { indent: 0 },
            utilify_avro::DEFAULT_MAX_OUTPUT_LEN
        )
        .unwrap(),
        "[{\"a\":\"\\u0000\u{ff}\"},{\"a\":\"\"}]"
    );
}

#[test]
fn union_rendering() {
    let s = schema(
        r#"[{"type":"map","values":"int"},{"type":"record","name":"R","namespace":"x","fields":[]},{"type":"enum","name":"x.E","symbols":["A"]}]"#,
    );
    let d = Datum::Union(1, Box::new(Datum::Record(vec![])));
    assert_eq!(to_json(&s, &d).unwrap(), r#"{"x.R":{}}"#);
    let d = Datum::Union(2, Box::new(Datum::Enum(0)));
    assert_eq!(to_json(&s, &d).unwrap(), r#"{"x.E":"A"}"#);
    let d = Datum::Union(0, Box::new(Datum::Map(vec![])));
    assert_eq!(to_json(&s, &d).unwrap(), r#"{"map":{}}"#);
    let s = schema(r#"["null","int","string",{"type":"array","items":"long"}]"#);
    let d = Datum::Union(2, Box::new(Datum::String("s".into())));
    assert_eq!(to_json(&s, &d).unwrap(), r#"{"string":"s"}"#);
    assert_eq!(
        to_json(&s, &Datum::Union(0, Box::new(Datum::Null))).unwrap(),
        "null"
    );
    let mut out = String::new();
    write_json(&mut out, &s, s.root(), &d, &JsonOptions::COMPACT.indent(2)).unwrap();
    assert_eq!(out, "{\n  \"string\": \"s\"\n}");
}

#[test]
fn maps_keys_and_order() {
    let s = Schema::parse(r#"{"type":"map","values":"long"}"#).unwrap();
    let d = Datum::Map(vec![
        ("b".into(), Datum::Long(1)),
        ("10".into(), Datum::Long(2)),
        ("__proto__".into(), Datum::Long(3)),
        ("2".into(), Datum::Long(4)),
        ("b".into(), Datum::Long(9_007_199_254_740_993)),
    ]);
    // Encoding order, first position with the last value, all 64 bits.
    assert_eq!(
        to_json(&s, &d).unwrap(),
        r#"{"b":9007199254740993,"10":2,"__proto__":3,"2":4}"#
    );
    let v = to_value(&s, s.root(), &d, &JsonOptions::COMPACT).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 4);
    let mut out = String::new();
    write_json(&mut out, &s, s.root(), &d, &JsonOptions::COMPACT.indent(2)).unwrap();
    assert_eq!(
        out,
        "{\n  \"b\": 9007199254740993,\n  \"10\": 2,\n  \"__proto__\": 3,\n  \"2\": 4\n}"
    );
}

#[test]
fn floats() {
    let s = Schema::parse(r#"{"type":"array","items":"float"}"#).unwrap();
    let d = Datum::Array(vec![
        Datum::Float(0.1),
        Datum::Float(f32::NAN),
        Datum::Float(-0.0),
        Datum::Float(1e-45),
        Datum::Float(3.4e38),
    ]);
    assert_eq!(to_json(&s, &d).unwrap(), "[0.1,null,0,1e-45,3.4e+38]");
    let s = Schema::parse(r#"{"type":"array","items":"double"}"#).unwrap();
    let d = Datum::Array(vec![
        Datum::Double(1e21),
        Datum::Double(f64::INFINITY),
        Datum::Double(5e-324),
        Datum::Double(-1.5),
    ]);
    assert_eq!(to_json(&s, &d).unwrap(), "[1e+21,null,5e-324,-1.5]");
}

#[test]
fn mismatched_datum_renders_null() {
    let s = Schema::parse(r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"}]}"#)
        .unwrap();
    assert_eq!(to_json(&s, &Datum::Array(vec![])).unwrap(), "null");
    assert_eq!(to_json(&s, &Datum::Record(vec![])).unwrap(), "{}");
    let e = Schema::parse(r#"{"type":"enum","name":"E","symbols":["A"]}"#).unwrap();
    assert_eq!(to_json(&e, &Datum::Enum(5)).unwrap(), "null");
    // Review finding: scalars ignored the schema type.
    for (ty, d) in [
        ("\"int\"", Datum::String("wrong".into())),
        ("\"int\"", Datum::Long(1)),
        ("\"long\"", Datum::Int(1)),
        ("\"float\"", Datum::Double(1.5)),
        ("\"double\"", Datum::Float(1.5)),
        ("\"string\"", Datum::Bytes(vec![65])),
        ("\"bytes\"", Datum::Null),
        ("\"null\"", Datum::Boolean(true)),
        (
            r#"{"type":"fixed","name":"F","size":2}"#,
            Datum::Fixed(vec![1]),
        ),
        (
            r#"{"type":"fixed","name":"F","size":2}"#,
            Datum::Bytes(vec![1, 2]),
        ),
        (
            r#"{"type":"enum","name":"E","symbols":["A"]}"#,
            Datum::Int(0),
        ),
        (r#"{"type":"array","items":"int"}"#, Datum::Long(3)),
    ] {
        let s = Schema::parse(ty).unwrap();
        assert_eq!(to_json(&s, &d).unwrap(), "null", "{ty} {d:?}");
        let mut pretty = String::new();
        write_json(
            &mut pretty,
            &s,
            s.root(),
            &d,
            &JsonOptions::COMPACT.indent(2),
        )
        .unwrap();
        assert_eq!(pretty, "null", "{ty} {d:?}");
        assert_eq!(
            to_value(&s, s.root(), &d, &JsonOptions::COMPACT).unwrap(),
            serde_json::Value::Null
        );
    }
    let s = Schema::parse(r#"{"type":"array","items":"long"}"#).unwrap();
    assert_eq!(
        to_json(&s, &Datum::Array(vec![Datum::Long(1), Datum::Int(2)])).unwrap(),
        "[1,null]"
    );
}

#[test]
fn datum_debug_clone_eq() {
    let d = Datum::Record(vec![
        Datum::Map(vec![(
            "k".into(),
            Datum::Union(1, Box::new(Datum::Bytes(vec![1]))),
        )]),
        Datum::Array(vec![Datum::Null, Datum::Float(f32::NAN)]),
    ]);
    assert_eq!(
        format!("{d:?}"),
        r#"Record[Map["k": Union(1, Bytes([1]))], Array[Null, Float(NaN)]]"#
    );
    let c = d.clone();
    assert_eq!(c, d);
    assert_ne!(c, Datum::Record(vec![]));
    assert_ne!(
        Datum::Map(vec![("a".into(), Datum::Null)]),
        Datum::Map(vec![("b".into(), Datum::Null)])
    );
}

#[test]
fn options_builders() {
    let o = Options::SPEC
        .layout(Layout::Lines)
        .decode(DecodeOptions::SPEC.max_depth(8));
    assert_eq!(o.layout, Layout::Lines);
    assert_eq!(o.decode, DecodeOptions::SPEC.max_depth(8));
    assert_eq!(Options::default(), Options::SPEC);
    assert_eq!(DecodeOptions::default(), DecodeOptions::SPEC);
    assert_eq!(SchemaOptions::default(), SchemaOptions::SPEC);
    let custom = DecodeOptions::SPEC
        .lossy_utf8(true)
        .check_block_sizes(false)
        .allow_truncated(true)
        .schema_options(SchemaOptions::SPEC.max_depth(4));
    assert_ne!(custom, DecodeOptions::SPEC);
    // The embedded schema's depth limit applies to containers.
    let file = container(
        r#"{"type":"array","items":{"type":"array","items":"int"}}"#,
        None,
        &[],
    );
    assert!(read_container(&file, &DecodeOptions::SPEC).is_ok());
    assert!(matches!(
        read_container(
            &file,
            &DecodeOptions::SPEC.schema_options(SchemaOptions::SPEC.max_depth(1))
        ),
        Err(Error::Schema(_))
    ));
}

/// `Top` holds records `R0..=Rn`; `R0` is empty and each `Ri` holds two
/// `R(i-1)`, so the zero-byte value of `Top` has 2^(n+2) - n - 2 values.
fn doubling_records(n: usize) -> (String, u64) {
    let mut fields =
        vec![r#"{"name":"v0","type":{"type":"record","name":"R0","fields":[]}}"#.to_owned()];
    for i in 1..=n {
        fields.push(format!(
            r#"{{"name":"v{i}","type":{{"type":"record","name":"R{i}","fields":[{{"name":"a","type":"R{p}"}},{{"name":"b","type":"R{p}"}}]}}}}"#,
            p = i - 1
        ));
    }
    let text = format!(
        r#"{{"type":"record","name":"Top","fields":[{}]}}"#,
        fields.join(",")
    );
    let values = (1u128 << (n + 2)) - n as u128 - 2;
    (text, u64::try_from(values).unwrap_or(u64::MAX))
}

fn count_values(d: &Datum) -> u64 {
    let mut todo = vec![d];
    let mut n = 0;
    while let Some(v) = todo.pop() {
        n += 1;
        match v {
            Datum::Record(f) | Datum::Array(f) => todo.extend(f.iter()),
            Datum::Union(_, b) => todo.push(b),
            Datum::Map(m) => todo.extend(m.iter().map(|(_, v)| v)),
            _ => {}
        }
    }
    n
}

#[test]
fn zero_size_records_count_against_the_budget() {
    // Review finding: nested zero-size records expanded exponentially
    // without touching the budget.
    let (text, values) = doubling_records(10);
    let s = schema(&text);
    let d = decode_datum_exact(&s, &[], &DecodeOptions::SPEC).unwrap();
    assert_eq!(count_values(&d), values);
    // Every value but the root is charged.
    let exact = DecodeOptions::SPEC.max_zero_size_items(values - 1);
    assert!(decode_datum_exact(&s, &[], &exact).is_ok());
    let short = DecodeOptions::SPEC.max_zero_size_items(values - 2);
    assert!(matches!(
        decode_datum_exact(&s, &[], &short),
        Err(Error::LimitExceeded { .. })
    ));
    // Far beyond any budget: fails before allocating.
    let s = schema(&doubling_records(70).0);
    assert!(matches!(
        decode_datum_exact(&s, &[], &DecodeOptions::SPEC),
        Err(Error::LimitExceeded { .. })
    ));
    // Inside a record that does consume bytes, and as array items.
    let (inner, values) = doubling_records(6);
    let s = schema(&format!(
        r#"{{"type":"array","items":{{"type":"record","name":"W","fields":[{{"name":"i","type":"int"}},{{"name":"z","type":{inner}}}]}}}}"#
    ));
    let mut b = zz(3);
    b.extend([0, 0, 0, 0]);
    let opts = |n| DecodeOptions::SPEC.max_zero_size_items(n);
    // The zero-size field `z` counts in full against `W`.
    assert!(decode_datum_exact(&s, &b, &opts(3 * values)).is_ok());
    assert!(decode_datum_exact(&s, &b, &opts(3 * values - 1)).is_err());
    let s = schema(&format!(r#"{{"type":"array","items":{inner}}}"#));
    let mut b = zz(3);
    b.push(0);
    // Each item counts as one value plus the values inside it.
    assert!(decode_datum_exact(&s, &b, &opts(3 * values)).is_ok());
    assert!(decode_datum_exact(&s, &b, &opts(3 * values - 1)).is_err());
    // Container records likewise.
    let file = container(&inner, None, &[(3, &[])]);
    assert_eq!(
        read_container(&file, &opts(3 * values))
            .unwrap()
            .records
            .len(),
        3
    );
    assert!(read_container(&file, &opts(3 * values - 1)).is_err());
    // A zero-size record that contains itself has no finite value.
    let s = schema(r#"{"type":"record","name":"S","fields":[{"name":"s","type":"S"}]}"#);
    assert!(decode_datum_exact(&s, &[], &DecodeOptions::SPEC).is_err());
    // Records whose zero-size fields are leaves cost nothing extra.
    let s = schema(
        r#"{"type":"record","name":"N","fields":[{"name":"a","type":"null"},{"name":"e","type":{"type":"record","name":"E","fields":[]}}]}"#,
    );
    let one = decode_datum_exact(&s, &[], &opts(2)).unwrap();
    assert_eq!(count_values(&one), 3);
}

#[test]
fn map_entries_are_never_zero_size() {
    // Review finding: map keys take at least one byte, so `null` values
    // must not use the zero-size budget.
    let s = schema(r#"{"type":"map","values":"null"}"#);
    let none = DecodeOptions::SPEC.max_zero_size_items(0);
    assert_eq!(
        decode_datum_exact(&s, &[2, 2, b'a', 0], &none).unwrap(),
        Datum::Map(vec![("a".into(), Datum::Null)])
    );
    // The count is still bounded by the input: one byte per entry.
    assert!(matches!(
        decode_datum(&s, &[0x80, 0x80, 0x04, 0, 0], &none),
        Err(Error::UnexpectedEof { .. })
    ));
}

/// A container header with `entries` extra metadata entries in one block
/// (negative count with byte size `size`, when given).
fn header_with(entries: &[(&str, &[u8])], size: Option<i64>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(bstr(b"avro.schema"));
    body.extend(bstr(b"\"null\""));
    for (k, v) in entries {
        body.extend(bstr(k.as_bytes()));
        body.extend(bstr(v));
    }
    let n = entries.len() as i64 + 1;
    let mut f = b"Obj\x01".to_vec();
    match size {
        Some(s) => {
            f.extend(zz(-n));
            f.extend(zz(s));
        }
        None => f.extend(zz(n)),
    }
    f.extend(body);
    f.push(0);
    f.extend(common::SYNC);
    f
}

#[test]
fn container_metadata() {
    // Review finding: duplicate detection was quadratic. 60k entries.
    let keys: Vec<String> = (0..60_000).map(|i| format!("k{i:08}")).collect();
    let entries: Vec<(&str, &[u8])> = keys.iter().map(|k| (k.as_str(), &b""[..])).collect();
    let file = header_with(&entries, None);
    let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
    assert_eq!(c.metadata.len(), 60_001);
    assert_eq!(c.metadata("k00059999"), Some(&b""[..]));
    // Entry limit.
    let opts = DecodeOptions::SPEC.max_metadata_entries(60_000);
    assert!(matches!(
        read_container(&file, &opts),
        Err(Error::LimitExceeded { block: None, .. })
    ));
    assert!(read_container(&file, &DecodeOptions::SPEC.max_metadata_entries(60_001)).is_ok());
    // Duplicates are still found.
    let file = header_with(&[("a", b"1"), ("avro.schema", b"\"int\"")], None);
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::BadHeader { .. })
    ));

    // Review finding: the byte size after a negative metadata count was
    // ignored. It must cover exactly the block's entries.
    let entries: &[(&str, &[u8])] = &[("user.key", b"value")];
    let right = [
        bstr(b"avro.schema"),
        bstr(b"\"null\""),
        bstr(b"user.key"),
        bstr(b"value"),
    ]
    .concat()
    .len() as i64;
    let file = header_with(entries, Some(right));
    assert_eq!(
        read_container(&file, &DecodeOptions::SPEC)
            .unwrap()
            .metadata("user.key"),
        Some(&b"value"[..])
    );
    for wrong in [0, right - 1, right + 1, 1 << 40] {
        let file = header_with(entries, Some(wrong));
        let strict = read_container(&file, &DecodeOptions::SPEC);
        assert!(
            matches!(
                strict,
                Err(Error::BadHeader { .. } | Error::UnexpectedEof { .. })
            ),
            "{wrong}: {strict:?}"
        );
        let lenient = DecodeOptions::SPEC.check_block_sizes(false);
        assert!(read_container(&file, &lenient).is_ok(), "{wrong}");
    }
}

/// A raw DEFLATE stream (RFC 1951 § 3.2.4) of one stored block.
fn stored_deflate(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x01];
    out.extend((data.len() as u16).to_le_bytes());
    out.extend((!(data.len() as u16)).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn block_size_limits_and_deflate_streams() {
    // Review finding: null-codec blocks ignored `max_block_size`.
    let file = container("\"bytes\"", None, &[(1, &[4, 1, 2])]);
    for (limit, ok) in [(1, false), (2, false), (3, true)] {
        let r = read_container(&file, &DecodeOptions::SPEC.max_block_size(limit));
        assert_eq!(r.is_ok(), ok, "{limit}: {r:?}");
        if !ok {
            assert!(matches!(
                r,
                Err(Error::LimitExceeded { block: Some(0), .. })
            ));
        }
    }
    // Deflate: the limit applies to the output, exactly.
    let raw = [zz(5), zz(6)].concat();
    let deflated = stored_deflate(&raw);
    let file = container("\"int\"", Some("deflate"), &[(2, &deflated)]);
    assert!(read_container(&file, &DecodeOptions::SPEC.max_block_size(raw.len())).is_ok());
    assert!(read_container(&file, &DecodeOptions::SPEC.max_block_size(raw.len() - 1)).is_err());
    // An empty block: an empty final fixed-Huffman block (RFC 1951 § 3.2.6).
    let file = container("\"int\"", Some("deflate"), &[(0, &[0x03, 0x00])]);
    let c = read_container(&file, &DecodeOptions::SPEC.max_block_size(0)).unwrap();
    assert_eq!((c.blocks, c.records.len()), (1, 0));
    // A larger stream that grows the output buffer several times.
    let big: Vec<u8> = (0..300_000u32)
        .flat_map(|i| zz(i64::from(i % 50)))
        .collect();
    let mut chunks = Vec::new();
    for (i, part) in big.chunks(65_535).enumerate() {
        chunks.push(if (i + 1) * 65_535 >= big.len() {
            0x01
        } else {
            0x00
        });
        chunks.extend((part.len() as u16).to_le_bytes());
        chunks.extend((!(part.len() as u16)).to_le_bytes());
        chunks.extend(part);
    }
    let file = container("\"int\"", Some("deflate"), &[(300_000, &chunks)]);
    assert_eq!(
        read_container(&file, &DecodeOptions::SPEC)
            .unwrap()
            .records
            .len(),
        300_000
    );

    // Review finding: bytes after the end of the deflate stream were ignored.
    let mut trailing = deflated.clone();
    trailing.extend([0xab; 20]);
    let file = container("\"int\"", Some("deflate"), &[(2, &trailing)]);
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::Codec { block: 0, .. })
    ));
    let lenient = DecodeOptions::SPEC.check_block_sizes(false);
    assert_eq!(read_container(&file, &lenient).unwrap().records.len(), 2);
    // A stream cut short is invalid either way.
    let file = container("\"int\"", Some("deflate"), &[(2, &deflated[..6])]);
    assert!(matches!(
        read_container(&file, &lenient),
        Err(Error::Codec { .. })
    ));
}

#[test]
fn integer_defaults_are_exact() {
    // Review finding: defaults were checked as f64.
    let field = |ty: &str, default: &str| {
        format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"n","type":{ty},"default":{default}}}]}}"#
        )
    };
    for (ty, default, ok) in [
        ("\"long\"", "9223372036854775807", true),
        ("\"long\"", "-9223372036854775808", true),
        ("\"long\"", "9223372036854775808", false),
        ("\"long\"", "-9223372036854775809", false),
        ("\"long\"", "1.00000000000000000001", false),
        ("\"long\"", "9007199254740993", true),
        ("\"long\"", "1.0", true),
        ("\"long\"", "1e3", true),
        ("\"long\"", "1.5", false),
        ("\"long\"", "1e19", false),
        ("\"int\"", "2147483647", true),
        ("\"int\"", "-2147483648", true),
        ("\"int\"", "2147483648", false),
        ("\"int\"", "2147483647.0000000001", false),
        ("\"double\"", "1.00000000000000000001", true),
        (r#"["null","long"]"#, "9223372036854775807", true),
        (r#"["null","int"]"#, "2147483648", false),
        (r#"["int","double"]"#, "2147483648", true),
        (
            r#"{"type":"array","items":"long"}"#,
            "[1, 9223372036854775807]",
            true,
        ),
        (
            r#"{"type":"array","items":"long"}"#,
            "[1, 9223372036854775808]",
            false,
        ),
        (
            r#"{"type":"map","values":"int"}"#,
            r#"{"a": 1, "b": 2147483648}"#,
            false,
        ),
        (
            r#"{"type":"map","values":"int"}"#,
            r#"{"a": 2147483648, "a": 1}"#,
            true,
        ),
        (
            r#"{"type":"map","values":"int"}"#,
            r#"{"a": 1, "b": 2}"#,
            true,
        ),
        (
            r#"{"type":"record","name":"In","fields":[{"name":"x","type":"long"}]}"#,
            r#"{"x": -9223372036854775809}"#,
            false,
        ),
        (
            r#"{"type":"record","name":"In","fields":[{"name":"x","type":"long"}]}"#,
            r#"{"x": -9223372036854775808}"#,
            true,
        ),
    ] {
        let r = Schema::parse(&field(ty, default));
        assert_eq!(r.is_ok(), ok, "{ty} {default}: {r:?}");
    }
    // The exact text is kept.
    let s = schema(&field("\"long\"", "9223372036854775807"));
    let Some((_, utilify_avro::Type::Record(r))) = s.iter().find(|(id, _)| *id == s.root()) else {
        panic!()
    };
    assert_eq!(
        r.fields[0].default_json.as_deref(),
        Some("9223372036854775807")
    );
    assert_eq!(
        s.field_default(s.root(), 0).unwrap().unwrap(),
        Datum::Long(i64::MAX)
    );
    // From a parsed value, the f64 is all there is: 2^63 is out of range.
    #[cfg(feature = "utilify-js-json")]
    {
        let v = utilify_js_json::parse(&field("\"long\"", "9223372036854775807")).unwrap();
        assert!(Schema::from_value(&v, &SchemaOptions::SPEC).is_err());
        let v = utilify_js_json::parse(&field("\"long\"", "9223372036854774784")).unwrap();
        let s = Schema::from_value(&v, &SchemaOptions::SPEC).unwrap();
        let utilify_avro::Type::Record(r) = s.get(s.root()) else {
            panic!()
        };
        assert_eq!(
            r.fields[0].default_json.as_deref(),
            Some("9223372036854775000")
        );
    }
}

#[test]
fn default_validation_work_is_linear_and_limited() {
    // Review finding: `{}` defaults of a wide record rescanned every
    // optional field, n^2 work outside the budget.
    let n = 2000;
    let inner = (0..n)
        .map(|i| format!(r#"{{"name":"f{i}","type":"null","default":null}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let outer = (0..n)
        .map(|i| format!(r#"{{"name":"r{i}","type":"R","default":{{}}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        r#"{{"type":"record","name":"W","fields":[{{"name":"def","type":{{"type":"record","name":"R","fields":[{inner}]}}}},{outer}]}}"#
    );
    let linear = SchemaOptions::SPEC.max_default_checks(10 * n);
    Schema::parse_with(&text, &linear).unwrap();
    // The budget is shared by the whole schema.
    assert!(matches!(
        Schema::parse_with(&text, &SchemaOptions::SPEC.max_default_checks(n)),
        Err(SchemaError::LimitExceeded { .. })
    ));
    // Required fields are still required when walking members.
    let s = r#"{"type":"record","name":"W","fields":[{"name":"d","type":{"type":"record","name":"R","fields":[{"name":"a","type":"int"},{"name":"b","type":"int","default":1},{"name":"c","type":"int","default":1}]},"default":DEFAULT}]}"#;
    for (d, ok) in [
        (r#"{"a":1}"#, true),
        (r#"{"b":1}"#, false),
        (r#"{"a":"x"}"#, false),
        (r#"{"zz":1, "a":2}"#, true),
        (r#"{"zz":1, "b":2}"#, false),
        (r#"{"a":1, "b":2, "c":3, "zz": 4}"#, true),
        (r#"{"b":2, "c":3, "zz": 4}"#, false),
    ] {
        assert_eq!(Schema::parse(&s.replace("DEFAULT", d)).is_ok(), ok, "{d}");
    }

    // Review finding: a fixed 100k cap rejected valid defaults.
    let nulls = "null,".repeat(100_000) + "null";
    let text = format!(
        r#"{{"type":"record","name":"R","fields":[{{"name":"a","type":{{"type":"array","items":"null"}},"default":[{nulls}]}}]}}"#
    );
    Schema::parse(&text).unwrap();
    let small = SchemaOptions::SPEC.max_default_checks(1000);
    let e = Schema::parse_with(&text, &small).unwrap_err();
    assert!(matches!(e, SchemaError::LimitExceeded { .. }), "{e}");
    assert_eq!(e.path(), Some("/R/a/default"));
}

#[test]
fn zero_size_is_exact() {
    // Review finding: min-size underestimates marked records that take
    // bytes as zero-size, so they used the zero-size budget.
    let chain = r#"{"type":"record","name":"Root","fields":[{"name":"a","type":{"type":"record","name":"A","fields":[{"name":"n","type":"int"}]}},{"name":"b","type":{"type":"record","name":"B","fields":[{"name":"a","type":"A"}]}},{"name":"c","type":{"type":"record","name":"C","fields":[{"name":"b","type":"B"}]}},{"name":"d","type":{"type":"record","name":"D","fields":[{"name":"c","type":"C"}]}}]}"#;
    let s = schema(chain);
    let none = DecodeOptions::SPEC.max_zero_size_items(0);
    assert!(decode_datum_exact(&s, &[0, 0, 0, 0], &none).is_ok());
    // Arrays of such records are bounded by the input, not the budget.
    let s = schema(&format!(
        r#"{{"type":"array","items":{}}}"#,
        chain.replace(r#""name":"Root""#, r#""name":"Item""#)
    ));
    let mut b = zz(100);
    b.extend([0; 400]);
    b.push(0);
    assert!(decode_datum_exact(&s, &b, &none).is_ok());
    let mut b = zz(1 << 40);
    b.extend([0; 8]);
    assert!(matches!(
        decode_datum(&s, &b, &none),
        Err(Error::UnexpectedEof { .. })
    ));
    // A long chain of backward references.
    let n = 300;
    let mut f = vec![
        r#"{"name":"r0","type":{"type":"record","name":"R0","fields":[{"name":"n","type":"int"}]}}"#
            .to_owned(),
    ];
    for i in 1..n {
        f.push(format!(
            r#"{{"name":"r{i}","type":{{"type":"record","name":"R{i}","fields":[{{"name":"r","type":"R{}"}}]}}}}"#,
            i - 1
        ));
    }
    for i in 0..100 {
        f.push(format!(r#"{{"name":"x{i}","type":"R{}"}}"#, n - 1));
    }
    let s = schema(&format!(
        r#"{{"type":"record","name":"Root","fields":[{}]}}"#,
        f.join(",")
    ));
    assert!(decode_datum_exact(&s, &vec![0; n + 100], &none).is_ok());
}

#[test]
fn numeric_attributes_are_exact() {
    // Review finding: fixed size and decimal attributes were read as f64.
    assert!(Schema::parse(r#"{"type":"fixed","name":"F","size":16.00000000000000001}"#).is_err());
    assert!(Schema::parse(r#"{"type":"fixed","name":"F","size":2147483648}"#).is_err());
    for ok in ["16", "16.0", "1.6e1"] {
        let s = schema(&format!(r#"{{"type":"fixed","name":"F","size":{ok}}}"#));
        let utilify_avro::Type::Fixed(f) = s.get(s.root()) else {
            panic!()
        };
        assert_eq!(f.size, 16);
    }
    use utilify_avro::LogicalType;
    let decimal = |p: &str, sc: &str| {
        let s = schema(&format!(
            r#"{{"type":"bytes","logicalType":"decimal","precision":{p},"scale":{sc}}}"#
        ));
        s.logical_type(s.root())
    };
    assert_eq!(
        decimal("4", "2"),
        Some(LogicalType::Decimal {
            precision: 4,
            scale: 2
        })
    );
    assert_eq!(
        decimal("4.0", "2e0"),
        Some(LogicalType::Decimal {
            precision: 4,
            scale: 2
        })
    );
    // Invalid annotations are ignored (§ Logical Types).
    assert_eq!(decimal("4.00000000000000001", "2"), None);
    assert_eq!(decimal("4", "2.00000000000000001"), None);
    assert_eq!(decimal("4294967296", "2"), None);
    // Nested inside other schemas, the path still finds the attribute.
    let s = schema(
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":["null",{"type":"array","items":{"type":"fixed","name":"F","size":4,"logicalType":"decimal","precision":9.5}}]}]}"#,
    );
    let f = s.named("F").unwrap();
    assert_eq!(s.logical_type(f), None);
    assert!(Schema::parse(r#"{"type":"record","name":"R","fields":[{"name":"a","type":{"type":"map","values":{"type":"fixed","name":"F","size":4.5}}}]}"#).is_err());
    // From a parsed value, the f64 decides.
    #[cfg(feature = "utilify-js-json")]
    {
        let v =
            utilify_js_json::parse(r#"{"type":"fixed","name":"F","size":16.00000000000000001}"#)
                .unwrap();
        assert!(Schema::from_value(&v, &SchemaOptions::SPEC).is_ok());
    }
}

#[test]
fn enum_symbols_are_indexed() {
    // Review finding: each enum default scanned every symbol.
    let n = 20_000;
    let symbols = (0..n)
        .map(|i| format!("\"S{i:08}\""))
        .collect::<Vec<_>>()
        .join(",");
    let last = format!("S{:08}", n - 1);
    let mut fields = vec![format!(
        r#"{{"name":"e","type":{{"type":"enum","name":"E","symbols":[{symbols}],"default":"{last}"}}}}"#
    )];
    for i in 0..n {
        fields.push(format!(
            r#"{{"name":"f{i}","type":"E","default":"{last}"}}"#
        ));
    }
    let text = format!(
        r#"{{"type":"record","name":"R","fields":[{}]}}"#,
        fields.join(",")
    );
    // Per field: one step and the 9-byte symbol.
    let opts = SchemaOptions::SPEC.max_default_checks(10 * n as u64);
    let s = Schema::parse_with(&text, &opts).unwrap();
    let e = s.named("E").unwrap();
    assert_eq!(s.enum_symbol_index(e, &last), Some(n as u32 - 1));
    assert_eq!(s.enum_symbol_index(e, "S00000000"), Some(0));
    assert_eq!(s.enum_symbol_index(e, "nope"), None);
    assert_eq!(s.enum_symbol_index(s.root(), "S00000000"), None);
    let bad = text.replace(r#""default":"S00019999"}]"#, r#""default":"T"}]"#);
    assert!(Schema::parse(&bad).is_err());
}

#[test]
fn numeric_attributes_use_the_token_value() {
    // Review finding: the exact token was checked but the rounded f64 used.
    let one = format!("0.{}1e1000000", "0".repeat(999_999));
    let s = schema(&format!(r#"{{"type":"fixed","name":"F","size":{one}}}"#));
    assert_eq!(
        s.canonical_form().unwrap(),
        r#"{"name":"F","type":"fixed","size":1}"#
    );
    assert!(decode_datum_exact(&s, &[42], &DecodeOptions::SPEC).is_ok());
    let s = schema(&format!(
        r#"{{"type":"bytes","logicalType":"decimal","precision":{one}}}"#
    ));
    assert_eq!(
        s.logical_type(s.root()),
        Some(utilify_avro::LogicalType::Decimal {
            precision: 1,
            scale: 0
        })
    );
    let tenth = format!("1{}e-1000001", "0".repeat(1_000_000));
    assert!(Schema::parse(&format!(r#"{{"type":"fixed","name":"F","size":{tenth}}}"#)).is_err());
    let field = |d: &str| {
        format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"n","type":"long","default":{d}}}]}}"#
        )
    };
    // A 1 MB number token costs a unit per byte: beyond the default
    // default-check budget (2^19), within a raised one.
    assert!(Schema::parse(&field(&one)).is_err());
    let roomy = utilify_avro::SchemaOptions::SPEC.max_default_checks(1 << 22);
    assert!(Schema::parse_with(&field(&one), &roomy).is_ok());
    assert!(Schema::parse_with(&field(&tenth), &roomy).is_err());
}

#[test]
fn deep_schemas_with_defaults_parse_in_linear_time() {
    // Defaults and attributes are found by following the parser through the
    // schema text, not by a lookup from the root at every field.
    let levels = 20_000;
    let mut text = String::new();
    for i in 0..levels {
        text.push_str(&format!(
            r#"{{"type":"record","name":"R{i}","fields":[{{"name":"n","type":"long","default":9223372036854775807}},{{"name":"x","type":{{"type":"fixed","name":"F{i}","size":1.0}}}},{{"name":"c","type":"#
        ));
    }
    text.push_str("\"null\"");
    for _ in 0..levels {
        text.push_str("}]}");
    }
    let opts = SchemaOptions::SPEC.max_depth(4 * levels);
    let s = Schema::parse_with(&text, &opts).unwrap();
    assert_eq!(s.len(), 3 * levels + 1);
    // The innermost default and size are still read exactly.
    let at = text.rfind("9223372036854775807").unwrap();
    let mut bad = text.clone();
    bad.replace_range(at..at + 19, "9223372036854775808");
    assert!(Schema::parse_with(&bad, &opts).is_err());
    let at = text.rfind("1.0}").unwrap();
    let mut bad = text.clone();
    bad.replace_range(at..at + 3, "1.5");
    assert!(Schema::parse_with(&bad, &opts).is_err());
}

/// The nesting depth of a datum.
fn depth_of(d: &Datum) -> u64 {
    let mut todo = vec![(d, 1u64)];
    let mut max = 0;
    while let Some((v, n)) = todo.pop() {
        max = max.max(n);
        match v {
            Datum::Record(f) | Datum::Array(f) => todo.extend(f.iter().map(|x| (x, n + 1))),
            Datum::Union(_, b) => todo.push((b, n + 1)),
            Datum::Map(m) => todo.extend(m.iter().map(|(_, x)| (x, n + 1))),
            _ => {}
        }
    }
    max
}

#[test]
fn zero_size_fields_of_records_that_take_bytes_are_charged() {
    // Review finding: a record with an int and 2,000 null fields made
    // 2,000 values per input byte with no budget.
    let fields = (0..2000)
        .map(|i| format!(r#"{{"name":"z{i}","type":"null"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let s = format!(
        r#"{{"type":"record","name":"R","fields":[{{"name":"i","type":"int"}},{fields}]}}"#
    );
    let file = container(&s, None, &[(1000, &[0; 1000])]);
    let opts = |n| DecodeOptions::SPEC.max_zero_size_items(n);
    assert!(matches!(
        read_container(&file, &opts(0)),
        Err(Error::LimitExceeded { .. })
    ));
    assert!(read_container(&file, &opts(1_999_999)).is_err());
    let c = read_container(&file, &opts(2_000_000)).unwrap();
    assert_eq!(c.records.len(), 1000);

    // Nested mixes: zero-size records inside records that take bytes,
    // inside arrays, maps and unions. Z has 3 values (itself, a null and
    // an empty record), so W charges 3 for `z`, each map value 2 (all but
    // itself: the key took input), and Inner 3 for its `z`.
    let s = schema(
        r#"{"type":"array","items":["null",{"type":"record","name":"W","fields":[
            {"name":"i","type":"int"},
            {"name":"z","type":{"type":"record","name":"Z","fields":[
                {"name":"a","type":"null"},
                {"name":"b","type":{"type":"record","name":"E","fields":[]}}]}},
            {"name":"m","type":{"type":"map","values":"Z"}},
            {"name":"inner","type":{"type":"record","name":"Inner","fields":[
                {"name":"z","type":"Z"},{"name":"j","type":"int"}]}}]}]}"#,
    );
    let item = [0x02, 0x00, 0x02, 0x02, b'k', 0x00, 0x00];
    let mut b = zz(3);
    b.extend(item);
    b.push(0x00); // null branch
    b.extend(item);
    b.push(0x00); // end of array
    let d = decode_datum_exact(&s, &b, &opts(16)).unwrap();
    assert!(decode_datum_exact(&s, &b, &opts(15)).is_err());
    // The documented bound on the values decoded.
    let values = count_values(&d);
    let bound = (depth_of(&d) + 2) * b.len() as u64 + 16 + 1;
    assert!(values <= bound, "{values} > {bound}");

    // A union branch or root of a zero-size record pays for all but itself.
    let u = schema(
        r#"["null",{"type":"record","name":"Z","fields":[{"name":"a","type":"null"},{"name":"b","type":"null"}]}]"#,
    );
    assert!(decode_datum_exact(&u, &[0x02], &opts(2)).is_ok());
    assert!(decode_datum_exact(&u, &[0x02], &opts(1)).is_err());
}

#[test]
fn long_namespaces_are_shared() {
    // Review finding: the inherited namespace was copied for every field
    // and every relative reference built and hashed the fullname.
    let n = 20_000;
    let ns = "a".repeat(10 * n);
    let fields = (0..n)
        .map(|i| {
            if i % 2 == 0 {
                format!(r#"{{"name":"f{i}","type":["null","R"]}}"#)
            } else {
                format!(r#"{{"name":"f{i}","type":{{"type":"enum","name":"E{i}","symbols":["A"],"aliases":["X{i}"]}}}}"#)
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(r#"{{"type":"record","name":"R","namespace":"{ns}","fields":[{fields}]}}"#);
    let s = schema(&text);
    let r = s.named(&format!("{ns}.R")).unwrap();
    assert_eq!(r, s.root());
    let e = s.named(&format!("{ns}.E1")).unwrap();
    let utilify_avro::Type::Enum(en) = s.get(e) else {
        panic!()
    };
    assert_eq!(en.name.namespace(), ns);
    assert_eq!(en.name.name(), "E1");
    assert_eq!(en.aliases[0].namespace(), ns);
    assert_eq!(en.aliases[0].name(), "X1");
    assert!(s.named("R").is_none());
    assert!(s.named(".R").is_none());

    // Names, references and aliases resolve as before (§ Names, § Aliases).
    let s = schema(
        r#"{"type":"record","name":"a.b.R","namespace":"ignored","aliases":["S","x.T"],"fields":[
            {"name":"f","type":{"type":"fixed","name":"F","size":1}},
            {"name":"g","type":"a.b.F"},
            {"name":"h","type":"F"},
            {"name":"i","type":{"type":"enum","name":"E","namespace":"","symbols":["A"]}},
            {"name":"k","type":{"type":"record","name":"Q","namespace":"c","fields":[{"name":"q","type":["null","Q"]},{"name":"h","type":"a.b.F"}]}}]}"#,
    );
    let f = s.named("a.b.F").unwrap();
    let utilify_avro::Type::Record(r) = s.get(s.root()) else {
        panic!()
    };
    assert_eq!(
        r.aliases.iter().map(|a| a.fullname()).collect::<Vec<_>>(),
        ["a.b.S", "x.T"]
    );
    assert_eq!((r.fields[1].ty, r.fields[2].ty), (f, f));
    // An unqualified name inside a namespace is relative to it, so the
    // null-namespace `E` cannot be referenced from here (§ Names).
    let e = s.named("E").unwrap();
    assert_eq!(r.fields[3].ty, e);
    assert!(s.named("a.b.E").is_none());
    assert!(s.named("c.Q").is_some());
    // `E` inside namespace `c` refers to `c.E`, which does not exist.
    let bad = r#"{"type":"record","name":"R","fields":[
        {"name":"i","type":{"type":"enum","name":"E","symbols":["A"]}},
        {"name":"k","type":{"type":"record","name":"Q","namespace":"c","fields":[{"name":"e","type":"E"}]}}]}"#;
    let err = Schema::parse(bad).unwrap_err().to_string();
    assert!(err.contains("c.E"), "{err}");
    // Redefinitions and alias clashes are still errors.
    for bad in [
        r#"[{"type":"fixed","name":"n.F","size":1},{"type":"fixed","name":"F","namespace":"n","size":2}]"#,
        r#"[{"type":"fixed","name":"F","aliases":["G"],"size":1},{"type":"fixed","name":"G","size":2}]"#,
        r#"[{"type":"fixed","name":"F","size":1},{"type":"enum","name":"E","aliases":["F"],"symbols":["A"]}]"#,
        r#"{"type":"fixed","name":"F","namespace":"bad-ns","size":1}"#,
        r#"{"type":"fixed","name":"bad-ns.F","size":1}"#,
        r#"{"type":"fixed","name":".F","size":1}"#,
    ] {
        assert!(Schema::parse(bad).is_err(), "{bad}");
    }
}

fn long_namespace_refs(refs: usize) -> String {
    let ns = "a".repeat(65536);
    let fs = (0..refs)
        .map(|i| format!(r#"{{"name":"f{i}","type":["null","R"]}}"#))
        .collect::<Vec<_>>()
        .join(",");
    format!(r#"{{"type":"record","name":"R","namespace":"{ns}","fields":[{fs}]}}"#)
}

#[test]
fn canonical_form_is_limited_and_fingerprints_are_cached() {
    use utilify_avro::{DEFAULT_MAX_CANONICAL_LEN, decode_single_object, fingerprint64};
    // Review finding: a 93 KB schema had a 67 MB canonical form, built
    // again for every fingerprint and every rejected single object.
    let text = long_namespace_refs(1024);
    let s = schema(&text);
    let limit = DEFAULT_MAX_CANONICAL_LEN;
    assert_eq!(
        s.canonical_form(),
        Err(SchemaError::OutputLimitExceeded { limit })
    );
    assert_eq!(
        s.fingerprint64(),
        Err(SchemaError::OutputLimitExceeded { limit })
    );
    let mut obj = vec![0xc3, 1];
    obj.extend([0; 8]);
    assert!(matches!(
        decode_single_object(&s, &obj, &DecodeOptions::SPEC),
        Err(Error::Schema(SchemaError::OutputLimitExceeded { .. }))
    ));
    // Raised: the form is exact, measured before it is built.
    let text = long_namespace_refs(64);
    let raised = SchemaOptions::SPEC.max_canonical_len(1 << 30);
    let s = Schema::parse_with(&text, &raised).unwrap();
    let c = s.canonical_form().unwrap();
    assert!(c.len() > 64 * 65536);
    assert_eq!(s.fingerprint64().unwrap(), fingerprint64(c.as_bytes()));
    let exact = Schema::parse_with(&text, &raised.max_canonical_len(c.len())).unwrap();
    assert_eq!(exact.canonical_form().unwrap(), c);
    assert_eq!(exact.fingerprint64(), s.fingerprint64());
    let short = Schema::parse_with(&text, &raised.max_canonical_len(c.len() - 1)).unwrap();
    assert!(short.canonical_form().is_err());
    assert!(short.fingerprint64().is_err());
    // Cached (with `std`): rejecting many single objects costs no
    // canonical work.
    #[cfg(feature = "std")]
    let started = std::time::Instant::now();
    #[cfg(feature = "std")]
    for _ in 0..2000 {
        assert!(matches!(
            decode_single_object(&s, &obj, &DecodeOptions::SPEC),
            Err(Error::FingerprintMismatch { .. })
        ));
    }
    // Uncached, this would hash 2000 × 4 MiB.
    #[cfg(feature = "std")]
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let mut good = vec![0xc3, 1];
    good.extend(s.fingerprint64().unwrap().to_le_bytes());
    // The record needs a value for each union field: all null.
    good.extend(std::iter::repeat_n(0, 64));
    assert!(decode_single_object(&s, &good, &DecodeOptions::SPEC).is_ok());
}

#[test]
fn json_output_is_limited() {
    use utilify_avro::{DEFAULT_MAX_OUTPUT_LEN, JsonOptions};
    // Review finding: union keys repeat a 64 KiB fullname per zero-byte
    // item, 1,027 datum bytes became 67 MB of JSON.
    let ns = "a".repeat(65536);
    let text = format!(
        r#"{{"type":"array","items":[{{"type":"fixed","name":"F","namespace":"{ns}","size":0}}]}}"#
    );
    let s = schema(&text);
    let n = 1024;
    let mut data = zz(n);
    data.extend(vec![0; n as usize]);
    data.push(0);
    let d = decode_datum_exact(&s, &data, &DecodeOptions::SPEC.max_zero_size_items(0)).unwrap();
    let limit = DEFAULT_MAX_OUTPUT_LEN;
    assert_eq!(to_json(&s, &d), Err(Error::OutputLimitExceeded { limit }));
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        utilify_avro::to_value(&s, s.root(), &d, &JsonOptions::COMPACT),
        Err(Error::OutputLimitExceeded { limit })
    );
    let file = container(&text, None, &[(1, &data)]);
    let opts = Options::SPEC.decode(DecodeOptions::SPEC.max_zero_size_items(0));
    for layout in [Layout::Lines, Layout::Array { indent: 2 }] {
        assert!(matches!(
            avro_to_json(&file, &opts.layout(layout)),
            Err(Error::OutputLimitExceeded { .. })
        ));
    }
    // Exact, keys included.
    let few = decode_datum_exact(&s, &[4, 0, 0, 0], &DecodeOptions::SPEC).unwrap();
    let full = to_json(&s, &few).unwrap();
    let item = format!(r#"{{"{ns}.F":""}}"#);
    assert_eq!(full, format!("[{item},{item}]"));
    let mut out = String::from("keep");
    let tight = JsonOptions::COMPACT.max_output_len(full.len());
    write_json(&mut out, &s, s.root(), &few, &tight).unwrap();
    assert_eq!(&out[4..], full);
    let mut out = String::from("keep");
    assert!(
        write_json(
            &mut out,
            &s,
            s.root(),
            &few,
            &tight.max_output_len(full.len() - 1)
        )
        .is_err()
    );
    assert_eq!(out, "keep");
    let lines = avro_to_json(
        &container(&text, None, &[(1, &[4, 0, 0, 0])]),
        &Options::SPEC
            .layout(Layout::Lines)
            .max_output_len(full.len() + 1),
    )
    .unwrap();
    assert_eq!(lines, format!("{full}\n"));
    // to_value counts storage, so a larger budget is needed than the text.
    #[cfg(feature = "utilify-js-json")]
    {
        assert!(utilify_avro::to_value(&s, s.root(), &few, &tight).is_err());
        assert!(utilify_avro::to_value(&s, s.root(), &few, &JsonOptions::COMPACT).is_ok());
    }
}

#[test]
fn container_total_size_is_limited() {
    // Review finding: the value bound counts decompressed bytes; a 194-byte
    // deflate container held 100,000 ints. The total is now limited too.
    let n = 100_000;
    let packed = miniz_oxide::deflate::compress_to_vec(&vec![0; n], 9);
    let file = container("\"int\"", Some("deflate"), &[(n as i64, &packed)]);
    assert!(file.len() < 300);
    let none = DecodeOptions::SPEC.max_zero_size_items(0);
    assert_eq!(read_container(&file, &none).unwrap().records.len(), n);
    assert!(matches!(
        read_container(&file, &none.max_total_size(n - 1)),
        Err(Error::LimitExceeded { block: Some(0), .. })
    ));
    assert!(read_container(&file, &none.max_total_size(n)).is_ok());
    // Summed over blocks, for every codec.
    let file = container("\"int\"", None, &[(2, &[0, 0]), (2, &[0, 0])]);
    assert!(read_container(&file, &DecodeOptions::SPEC.max_total_size(4)).is_ok());
    let e = read_container(&file, &DecodeOptions::SPEC.max_total_size(3)).unwrap_err();
    assert!(
        matches!(e, Error::LimitExceeded { block: Some(1), .. }),
        "{e}"
    );
}

#[test]
#[cfg(feature = "utilify-js-json")]
fn to_value_storage_matches_its_documented_estimate() {
    use std::mem::size_of;
    use utilify_avro::JsonOptions;
    use utilify_avro::to_value;
    use utilify_js_json::{JsString, Value};
    // Review finding: charges did not match the documented formula.
    let v = size_of::<Value>();
    let j = size_of::<JsString>();
    let cases: Vec<(&str, Datum, usize)> = vec![
        ("\"string\"", Datum::String("a".into()), v + j + 2),
        ("\"string\"", Datum::String("\u{1F600}".into()), v + j + 4),
        ("\"int\"", Datum::Int(1), v),
        ("\"bytes\"", Datum::Bytes(vec![0, 255]), v + j + 4),
        (
            r#"{"type":"enum","name":"E","symbols":["S"]}"#,
            Datum::Enum(0),
            v + j + 2,
        ),
        (
            r#"["int"]"#,
            Datum::Union(0, Box::new(Datum::Int(1))),
            2 * v + j + 6,
        ),
        (
            r#"["null","string"]"#,
            Datum::Union(0, Box::new(Datum::Null)),
            v,
        ),
        (
            r#"{"type":"array","items":"int"}"#,
            Datum::Array(vec![Datum::Int(1), Datum::Int(2)]),
            3 * v,
        ),
        (
            r#"{"type":"map","values":"int"}"#,
            Datum::Map(vec![
                ("k".into(), Datum::Int(1)),
                ("k".into(), Datum::Int(2)),
            ]),
            3 * v + 2 * (j + 2),
        ),
        (
            r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"},{"name":"bb","type":"string"}]}"#,
            Datum::Record(vec![Datum::Int(1), Datum::String("xy".into())]),
            v + (j + 2) + v + (j + 4) + v + j + 4,
        ),
        // A mismatched datum renders as null: one value.
        ("\"int\"", Datum::String("wrong".into()), v),
    ];
    for (ty, d, cost) in cases {
        let s = schema(ty);
        let at = |n| to_value(&s, s.root(), &d, &JsonOptions::COMPACT.max_output_len(n));
        assert!(at(cost).is_ok(), "{ty} {d:?} at {cost}");
        assert_eq!(
            at(cost - 1),
            Err(Error::OutputLimitExceeded { limit: cost - 1 }),
            "{ty} {d:?}"
        );
    }
}

#[test]
fn repeated_map_keys_render_in_bounded_space() {
    use utilify_avro::JsonOptions;
    // Review finding: 100k repeated keys made a 100k-entry scratch list.
    let s = schema(r#"{"type":"map","values":"int"}"#);
    let mut entries: Vec<(String, Datum)> =
        (0..100_000).map(|i| ("a".into(), Datum::Int(i))).collect();
    entries.insert(1, ("b".into(), Datum::Int(-1)));
    let d = Datum::Map(entries);
    let mut out = String::new();
    let exact = r#"{"a":99999,"b":-1}"#;
    let opts = JsonOptions::COMPACT.max_output_len(exact.len());
    write_json(&mut out, &s, s.root(), &d, &opts).unwrap();
    assert_eq!(out, exact);
    let mut out = String::new();
    assert!(
        write_json(
            &mut out,
            &s,
            s.root(),
            &d,
            &opts.max_output_len(exact.len() - 1)
        )
        .is_err()
    );
    assert!(out.is_empty());
    // Indented, the keys' separator is counted too.
    let pretty = "{\n  \"a\": 99999,\n  \"b\": -1\n}";
    let opts = JsonOptions::COMPACT.indent(2).max_output_len(pretty.len());
    let mut out = String::new();
    write_json(&mut out, &s, s.root(), &d, &opts).unwrap();
    assert_eq!(out, pretty);
    assert!(
        write_json(
            &mut String::new(),
            &s,
            s.root(),
            &d,
            &opts.max_output_len(pretty.len() - 1)
        )
        .is_err()
    );
}

#[test]
fn wide_records_canonical_form() {
    // Review finding: every field was queued before any output was checked.
    let n = 100_000;
    let fields = (0..n)
        .map(|i| format!(r#"{{"name":"f{i}","type":"int"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(r#"{{"type":"record","name":"R","fields":[{fields}]}}"#);
    let s = Schema::parse(&text).unwrap();
    let c = s.canonical_form().unwrap();
    assert_eq!(
        c,
        text.replace(
            r#"{"type":"record","name":"R""#,
            r#"{"name":"R","type":"record""#
        )
    );
    let small = Schema::parse_with(&text, &SchemaOptions::SPEC.max_canonical_len(64)).unwrap();
    assert!(small.canonical_form().is_err());
    assert!(small.fingerprint64().is_err());
}

#[test]
fn diagnostics_are_bounded() {
    // Review finding: messages embedded whole attacker-chosen strings.
    let long = "a".repeat(1_000_000);
    let bad = [
        format!(r#"{{"type":"enum","name":"E","symbols":["A"],"default":"{long}"}}"#),
        format!(r#"{{"type":"enum","name":"E","symbols":["A","{long}!"]}}"#),
        format!(r#"{{"type":"enum","name":"E","symbols":["{long}","{long}"]}}"#),
        format!(r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":"{long}"}}]}}"#),
        format!(
            r#"{{"type":"record","name":"R","namespace":"{long}","fields":[{{"name":"f","type":"X"}}]}}"#
        ),
        format!(r#"{{"type":"fixed","name":"{long}!","size":1}}"#),
        format!(r#"{{"type":"fixed","name":"F","namespace":"{long}!","size":1}}"#),
        format!(r#"{{"type":"record","name":"R","fields":[{{"name":"{long}!","type":"int"}}]}}"#),
        format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"{long}","type":"int"}},{{"name":"{long}","type":"int"}}]}}"#
        ),
        format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"a","type":"int","aliases":["{long}","{long}"]}}]}}"#
        ),
        format!(
            r#"[{{"type":"fixed","name":"{long}","size":1}},{{"type":"fixed","name":"{long}","size":1}}]"#
        ),
        format!(
            r#"[{{"type":"fixed","name":"F","aliases":["{long}"],"size":1}},{{"type":"fixed","name":"G","aliases":["{long}"],"size":1}}]"#
        ),
        format!(r#"[{{"type":"fixed","name":"{long}","size":1}},"{long}"]"#),
        format!(
            r#"{{"type":"record","name":"{long}","fields":[{{"name":"{long}","type":"int","default":"x"}}]}}"#
        ),
    ];
    for text in &bad {
        let e = Schema::parse_with(
            text,
            &SchemaOptions::SPEC
                .max_default_checks(0)
                .max_canonical_len(0),
        )
        .unwrap_err();
        let shown = e.to_string();
        assert!(
            shown.len() < 600,
            "{} bytes: {}",
            shown.len(),
            &shown[..200.min(shown.len())]
        );
        if let Some(p) = e.path() {
            assert!(p.len() < 600);
        }
    }
    // Container header text.
    let mut file = b"Obj\x01".to_vec();
    file.extend(zz(2));
    file.extend(bstr(b"avro.schema"));
    file.extend(bstr(b"\"int\""));
    file.extend(bstr(b"avro.codec"));
    file.extend(bstr(long.as_bytes()));
    file.push(0);
    file.extend(common::SYNC);
    let e = read_container(&file, &DecodeOptions::SPEC).unwrap_err();
    assert!(matches!(e, Error::UnsupportedCodec(_)));
    assert!(e.to_string().len() < 200, "{e}");
    let mut file = b"Obj\x01".to_vec();
    file.extend(zz(3));
    file.extend(bstr(b"avro.schema"));
    file.extend(bstr(b"\"int\""));
    for _ in 0..2 {
        file.extend(bstr(long.as_bytes()));
        file.extend(bstr(b""));
    }
    file.push(0);
    file.extend(common::SYNC);
    let e = read_container(&file, &DecodeOptions::SPEC).unwrap_err();
    assert!(matches!(e, Error::BadHeader { .. }));
    assert!(e.to_string().len() < 200, "{e}");
    // Debug output of schemas and names is a summary.
    let ns = "a".repeat(65_536);
    let fields = (0..1024)
        .map(|i| format!(r#"{{"name":"f{i}","type":{{"type":"fixed","name":"N{i}","size":0}}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(r#"{{"type":"record","name":"R","namespace":"{ns}","fields":[{fields}]}}"#);
    let s = schema(&text);
    assert!(format!("{s:?}").len() < 400, "{s:?}");
    let utilify_avro::Type::Record(r) = s.get(s.root()) else {
        panic!()
    };
    assert!(format!("{:?}", r.name).len() < 200);
    assert_eq!(r.name.fullname_len(), 65_538);
    assert_eq!(r.name.fullname().len(), 65_538);
    assert_eq!(r.name.to_string(), r.name.fullname());
}

#[test]
fn records_grow_as_fields_are_decoded() {
    // Review finding: a recursive record reserved its 100,001 field slots
    // at every level before reading anything.
    let fields = (0..100_000)
        .map(|i| format!(r#"{{"name":"i{i}","type":"int"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        r#"{{"type":"record","name":"R","fields":[{{"name":"next","type":["null","R"]}},{fields}]}}"#
    );
    let s = schema(&text);
    // 128 levels of "next" and then the input ends.
    let data = [2u8; 256];
    let none = DecodeOptions::SPEC.max_zero_size_items(0);
    assert!(matches!(
        decode_datum(&s, &data, &none),
        Err(Error::UnexpectedEof { .. })
    ));
    assert!(decode_datum_exact(&s, &data, &none).is_err());
    let mut obj = vec![0xc3, 1];
    obj.extend(s.fingerprint64().unwrap().to_le_bytes());
    obj.extend(data);
    assert!(utilify_avro::decode_single_object(&s, &obj, &none).is_err());
    // A complete value still decodes.
    let mut ok = vec![0u8];
    ok.extend(vec![0u8; 100_000]);
    let d = decode_datum_exact(&s, &ok, &none).unwrap();
    assert_eq!(d.into_record().map(|f| f.len()), Some(100_001));
}

#[test]
fn default_validation_charges_string_work() {
    // Review finding: a 1 MB default checked against 1,000 enum branches
    // converted and hashed the string per branch, one unit each.
    let long = "a".repeat(1_000_000);
    let branches = (0..1000)
        .map(|i| format!(r#"{{"type":"enum","name":"E{i}","symbols":["A"]}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":[{branches},"string"],"default":"{long}"}}]}}"#
    );
    // Enum branches reject the long string without work; the string branch
    // matches.
    let started = std::time::Instant::now();
    Schema::parse_with(&text, &SchemaOptions::SPEC.max_default_checks(3000)).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    // Fixed branches check the length first.
    let fixed = (0..1000)
        .map(|i| format!(r#"{{"type":"fixed","name":"F{i}","size":{}}}"#, i + 1))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":[{fixed},"string"],"default":"{long}"}}]}}"#
    );
    Schema::parse_with(&text, &SchemaOptions::SPEC.max_default_checks(3000)).unwrap();
    // Bytes that are scanned are charged: a 1 MB bytes default needs 1M units.
    let text = format!(
        r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":"bytes","default":"{long}"}}]}}"#
    );
    assert!(matches!(
        Schema::parse_with(&text, &SchemaOptions::SPEC.max_default_checks(999_999)),
        Err(SchemaError::LimitExceeded { .. })
    ));
    Schema::parse_with(&text, &SchemaOptions::SPEC.max_default_checks(1_000_001)).unwrap();
    // A matching enum symbol and an exact number token are charged too.
    let text = r#"{"type":"record","name":"R","fields":[{"name":"e","type":{"type":"enum","name":"E","symbols":["ABCDEF"]},"default":"ABCDEF"},{"name":"n","type":"long","default":1234567890}]}"#;
    // Steps: e (1) + 6 symbol bytes; n (1) + 10 token bytes.
    Schema::parse_with(text, &SchemaOptions::SPEC.max_default_checks(18)).unwrap();
    assert!(Schema::parse_with(text, &SchemaOptions::SPEC.max_default_checks(17)).is_err());
}
