//! Examples from the Apache Avro 1.12 specification
//! (https://avro.apache.org/docs/1.12.0/specification/), cited by section.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{bstr, container, zz};
use utilify_avro::{
    Datum, DecodeOptions, Error, JsonOptions, Layout, LogicalType, Options, Schema, SchemaOptions,
    Type, avro_to_json, decode_datum, decode_datum_exact, read_container, to_json,
};

fn decode(schema: &str, bytes: &[u8]) -> Datum {
    let s = Schema::parse(schema).unwrap();
    decode_datum_exact(&s, bytes, &DecodeOptions::SPEC).unwrap()
}

fn json(schema: &str, bytes: &[u8]) -> String {
    let s = Schema::parse(schema).unwrap();
    let d = decode_datum_exact(&s, bytes, &DecodeOptions::SPEC).unwrap();
    to_json(&s, &d).unwrap()
}

/// § Binary Encoding, Primitive Types: the zig-zag table.
#[test]
fn zigzag_table() {
    for (value, hex) in [
        (0i64, &[0x00][..]),
        (-1, &[0x01]),
        (1, &[0x02]),
        (-2, &[0x03]),
        (2, &[0x04]),
        (-64, &[0x7f]),
        (64, &[0x80, 0x01]),
    ] {
        assert_eq!(decode("\"long\"", hex), Datum::Long(value));
        assert_eq!(decode("\"int\"", hex), Datum::Int(value as i32));
        assert_eq!(zz(value), hex);
    }
    assert_eq!(decode("\"long\"", &zz(i64::MIN)), Datum::Long(i64::MIN));
    assert_eq!(decode("\"long\"", &zz(i64::MAX)), Datum::Long(i64::MAX));
}

/// § Binary Encoding, Primitive Types: null, boolean, float, double, bytes, string.
#[test]
fn primitives() {
    assert_eq!(decode("\"null\"", &[]), Datum::Null);
    assert_eq!(decode("\"boolean\"", &[1]), Datum::Boolean(true));
    assert_eq!(decode("\"boolean\"", &[0]), Datum::Boolean(false));
    assert_eq!(
        decode("\"float\"", &1.5f32.to_le_bytes()),
        Datum::Float(1.5)
    );
    assert_eq!(
        decode("\"double\"", &(-0.25f64).to_le_bytes()),
        Datum::Double(-0.25)
    );
    assert_eq!(
        decode("\"bytes\"", &[0x04, 0x00, 0xff]),
        Datum::Bytes(vec![0, 255])
    );
    // "foo" is 06 66 6f 6f.
    assert_eq!(
        decode("\"string\"", &[0x06, 0x66, 0x6f, 0x6f]),
        Datum::String("foo".into())
    );
    // A float is the little-endian floatToRawIntBits: NaN payloads survive.
    let raw = 0x7fc0_0001u32;
    match decode("\"float\"", &raw.to_le_bytes()) {
        Datum::Float(f) => assert_eq!(f.to_bits(), raw),
        other => panic!("{other:?}"),
    }
}

/// § Binary Encoding, Complex Types, Records: {"a": 27, "b": "foo"} is 36 06 66 6f 6f.
#[test]
fn record_example() {
    let schema = r#"{"type":"record","name":"test","fields":[{"name":"a","type":"long"},{"name":"b","type":"string"}]}"#;
    let bytes = [0x36, 0x06, 0x66, 0x6f, 0x6f];
    assert_eq!(
        decode(schema, &bytes),
        Datum::Record(vec![Datum::Long(27), Datum::String("foo".into())])
    );
    assert_eq!(json(schema, &bytes), r#"{"a":27,"b":"foo"}"#);
}

/// § Enums: {"symbols": ["A","B","C","D"]}, 3 indicates "D".
#[test]
fn enum_example() {
    let schema = r#"{"type": "enum", "name": "Foo", "symbols": ["A", "B", "C", "D"] }"#;
    assert_eq!(json(schema, &[0x06]), "\"D\"");
    assert_eq!(json(schema, &[0x00]), "\"A\"");
    let s = Schema::parse(schema).unwrap();
    assert!(matches!(
        decode_datum(&s, &[0x08], &DecodeOptions::SPEC),
        Err(Error::Invalid { offset: 0, .. })
    ));
    // § Enums: the Suit example.
    let suit = r#"{"type": "enum", "name": "Suit", "symbols" : ["SPADES", "HEARTS", "DIAMONDS", "CLUBS"]}"#;
    assert_eq!(json(suit, &[0x02]), "\"HEARTS\"");
}

/// § Arrays: [3, 27] of longs is 04 06 36 00; negative counts carry a byte size.
#[test]
fn array_example() {
    let schema = r#"{"type": "array", "items": "long"}"#;
    assert_eq!(json(schema, &[0x04, 0x06, 0x36, 0x00]), "[3,27]");
    // Same items with a negative count (-2) and block size 2.
    assert_eq!(json(schema, &[0x03, 0x04, 0x06, 0x36, 0x00]), "[3,27]");
    // Several blocks.
    assert_eq!(json(schema, &[0x02, 0x06, 0x02, 0x36, 0x00]), "[3,27]");
    // A wrong block size is rejected in strict mode.
    let s = Schema::parse(schema).unwrap();
    assert!(decode_datum(&s, &[0x03, 0x06, 0x06, 0x36, 0x00], &DecodeOptions::SPEC).is_err());
    assert!(
        decode_datum(
            &s,
            &[0x03, 0x06, 0x06, 0x36, 0x00],
            &DecodeOptions::SPEC.check_block_sizes(false)
        )
        .is_ok()
    );
    // § Arrays declaration example with "default".
    let strings = r#"{"type": "array", "items" : "string", "default": []}"#;
    assert_eq!(json(strings, &[0x02, 0x02, b'x', 0x00]), "[\"x\"]");
}

/// § Maps: a map from string to long.
#[test]
fn map_example() {
    let schema = r#"{"type": "map", "values" : "long", "default": {}}"#;
    let mut b = zz(2);
    b.extend(bstr(b"a"));
    b.extend(zz(1));
    b.extend(bstr(b"b"));
    b.extend(zz(-1));
    b.extend(zz(0));
    assert_eq!(json(schema, &b), r#"{"a":1,"b":-1}"#);
    // Negative count with byte size.
    let mut b = zz(-1);
    let entry = [bstr(b"k"), zz(5)].concat();
    b.extend(zz(entry.len() as i64));
    b.extend(entry);
    b.extend(zz(0));
    assert_eq!(json(schema, &b), r#"{"k":5}"#);
}

/// § Unions (binary): ["null","string"] encodes null as 00 and "a" as 02 02 61.
/// § JSON Encoding: null as null, "a" as {"string": "a"}, a Foo as {"Foo": {...}}.
#[test]
fn union_examples() {
    assert_eq!(
        decode(r#"["null","string"]"#, &[0x00]),
        Datum::Union(0, Box::new(Datum::Null))
    );
    assert_eq!(
        decode(r#"["null","string"]"#, &[0x02, 0x02, 0x61]),
        Datum::Union(1, Box::new(Datum::String("a".into())))
    );
    let schema =
        r#"["null","string",{"type":"record","name":"Foo","fields":[{"name":"x","type":"int"}]}]"#;
    assert_eq!(json(schema, &[0x00]), "null");
    assert_eq!(json(schema, &[0x02, 0x02, 0x61]), r#"{"string":"a"}"#);
    assert_eq!(json(schema, &[0x04, 0x0e]), r#"{"Foo":{"x":7}}"#);
    // Named types use their fullname.
    let ns = r#"["null",{"type":"enum","name":"E","namespace":"org.x","symbols":["A"]}]"#;
    assert_eq!(json(ns, &[0x02, 0x00]), r#"{"org.x.E":"A"}"#);
}

/// § Fixed: {"type": "fixed", "size": 16, "name": "md5"}; § JSON Encoding:
/// bytes and fixed are strings of code points 0–255.
#[test]
fn fixed_and_bytes_json() {
    let schema = r#"{"type": "fixed", "size": 16, "name": "md5"}"#;
    let bytes: Vec<u8> = (0..16).map(|i| (i * 17) as u8).collect();
    let d = decode(schema, &bytes);
    assert_eq!(d, Datum::Fixed(bytes.clone()));
    let s = Schema::parse(schema).unwrap();
    let v = common::to_value(&s, s.root(), &d, &JsonOptions::COMPACT).unwrap();
    let units: Vec<u16> = v.as_str().unwrap().chars().map(|c| c as u16).collect();
    assert_eq!(
        units,
        bytes.iter().map(|&b| u16::from(b)).collect::<Vec<_>>()
    );
    assert_eq!(json("\"bytes\"", &[0x04, 0x00, 0xff]), "\"\\u0000\u{ff}\"");
}

/// § Records: the LongList example (recursive type, alias).
#[test]
fn long_list() {
    let schema = r#"{
      "type": "record",
      "name": "LongList",
      "aliases": ["LinkedLongs"],
      "fields" : [
        {"name": "value", "type": "long"},
        {"name": "next", "type": ["null", "LongList"]}
      ]
    }"#;
    let bytes = [0x02, 0x02, 0x04, 0x00];
    assert_eq!(
        json(schema, &bytes),
        r#"{"value":1,"next":{"LongList":{"value":2,"next":null}}}"#
    );
    let s = Schema::parse(schema).unwrap();
    let Type::Record(r) = s.get(s.root()) else {
        panic!()
    };
    assert_eq!(
        r.aliases.iter().map(|a| a.fullname()).collect::<Vec<_>>(),
        ["LinkedLongs"]
    );
}

/// § Names: the fullname example.
#[test]
fn names_example() {
    let schema = r#"{
      "type": "record",
      "name": "Example",
      "fields": [
        {"name": "inheritNull", "type": {"type": "enum", "name": "Simple", "symbols": ["a", "b"]}},
        {"name": "explicitNamespace", "type": {"type": "fixed", "name": "Simple", "namespace": "explicit", "size": 12}},
        {"name": "fullName", "type": {"type": "record", "name": "a.full.Name", "namespace": "ignored",
          "fields": [{"name": "inheritNamespace", "type": {"type": "enum", "name": "Understanding", "symbols": ["d", "e"]}}]}}
      ]
    }"#;
    let s = Schema::parse(schema).unwrap();
    for full in [
        "Example",
        "Simple",
        "explicit.Simple",
        "a.full.Name",
        "a.full.Understanding",
    ] {
        assert!(s.named(full).is_some(), "{full}");
    }
    let n = s.get(s.named("a.full.Name").unwrap()).name().unwrap();
    assert_eq!((n.namespace(), n.name()), ("a.full", "Name"));
    assert!(s.named("ignored.Name").is_none());
}

/// § Names: rules that make a schema invalid.
#[test]
fn invalid_names() {
    for bad in [
        r#"{"type":"record","name":"1x","fields":[]}"#,
        r#"{"type":"record","name":"a-b","fields":[]}"#,
        r#"{"type":"record","name":"R","namespace":"a..b","fields":[]}"#,
        r#"{"type":"record","name":".R","fields":[]}"#,
        r#"{"type":"record","name":"int","fields":[]}"#,
        r#"{"type":"record","name":"x.long","fields":[]}"#,
        r#"{"type":"enum","name":"E","symbols":["A","A"]}"#,
        r#"{"type":"enum","name":"E","symbols":["9"]}"#,
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"},{"name":"a","type":"long"}]}"#,
        r#"[{"type":"fixed","name":"F","size":1},{"type":"fixed","name":"F","size":2}]"#,
        // Defined before use.
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"S"},{"name":"b","type":{"type":"fixed","name":"S","size":1}}]}"#,
        // A simple-name reference uses the enclosing namespace.
        r#"{"type":"record","name":"R","namespace":"n","fields":[{"name":"a","type":{"type":"fixed","name":"F","namespace":"","size":1}},{"name":"b","type":"F"}]}"#,
    ] {
        assert!(Schema::parse(bad).is_err(), "{bad}");
    }
    // Fullname and simple-name references to a namespaced type.
    Schema::parse(r#"{"type":"record","name":"R","namespace":"n","fields":[{"name":"a","type":{"type":"fixed","name":"F","size":1}},{"name":"b","type":"n.F"},{"name":"c","type":"F"}]}"#).unwrap();
}

/// § Unions: no two branches of the same unnamed type; no nested unions.
#[test]
fn union_rules() {
    for bad in [
        r#"["int","int"]"#,
        r#"["null",["int"]]"#,
        r#"[{"type":"array","items":"int"},{"type":"array","items":"long"}]"#,
        r#"[{"type":"map","values":"int"},{"type":"map","values":"long"}]"#,
        r#"["int",{"type":"int","logicalType":"date"}]"#,
    ] {
        assert!(Schema::parse(bad).is_err(), "{bad}");
    }
    Schema::parse(r#"[{"type":"record","name":"A","fields":[]},{"type":"record","name":"B","fields":[]},"int","long"]"#).unwrap();
}

/// § Records: field default values (table) and § Fixing an invalid schema.
#[test]
fn default_values() {
    let ok = [
        (r#""null""#, "null"),
        (r#""boolean""#, "true"),
        (r#""int""#, "1"),
        (r#""long""#, "1"),
        (r#""float""#, "1.1"),
        (r#""double""#, "1.1"),
        (r#""bytes""#, "\"\\u00FF\""),
        (r#""string""#, "\"foo\""),
        (
            r#"{"type":"record","name":"S","fields":[{"name":"a","type":"int"}]}"#,
            r#"{"a": 1}"#,
        ),
        (r#"{"type":"enum","name":"E","symbols":["FOO"]}"#, "\"FOO\""),
        (r#"{"type":"array","items":"int"}"#, "[1]"),
        (r#"{"type":"map","values":"int"}"#, r#"{"a": 1}"#),
        (r#"{"type":"fixed","name":"F","size":1}"#, "\"\\u00ff\""),
        (r#"["null","int"]"#, "null"),
        // Avro 1.12: a union default may match any branch.
        (r#"["null","int"]"#, "5"),
    ];
    for (ty, default) in ok {
        let schema = format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":{ty},"default":{default}}}]}}"#
        );
        Schema::parse(&schema).unwrap_or_else(|e| panic!("{schema}: {e}"));
    }
    let bad = [
        (r#""int""#, "\"x\""),
        (r#""int""#, "1.5"),
        (r#""int""#, "2147483648"),
        (r#""long""#, "null"),
        (r#""bytes""#, "\"\\u0100\""),
        (r#""string""#, "5"),
        (r#"{"type":"fixed","name":"F","size":2}"#, "\"abc\""),
        (r#"{"type":"enum","name":"E","symbols":["X"]}"#, "\"Y\""),
        (
            r#"{"type":"record","name":"S","fields":[{"name":"a","type":"int"}]}"#,
            "{}",
        ),
        (r#"["null","int"]"#, "\"s\""),
    ];
    for (ty, default) in bad {
        let schema = format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":{ty},"default":{default}}}]}}"#
        );
        assert!(Schema::parse(&schema).is_err(), "{schema}");
    }
}

/// § Logical Types: the examples, and invalid annotations are ignored.
#[test]
fn logical_types() {
    let cases = [
        (
            r#"{"type": "bytes", "logicalType": "decimal", "precision": 4, "scale": 2}"#,
            Some(LogicalType::Decimal {
                precision: 4,
                scale: 2,
            }),
        ),
        (
            r#"{"type": "bytes", "logicalType": "big-decimal"}"#,
            Some(LogicalType::BigDecimal),
        ),
        (
            r#"{"type": "string", "logicalType": "uuid"}"#,
            Some(LogicalType::Uuid),
        ),
        (
            r#"{"type": "fixed", "size": 16, "name": "u", "logicalType": "uuid"}"#,
            Some(LogicalType::Uuid),
        ),
        (
            r#"{"type": "int", "logicalType": "date"}"#,
            Some(LogicalType::Date),
        ),
        (
            r#"{"type": "int", "logicalType": "time-millis"}"#,
            Some(LogicalType::TimeMillis),
        ),
        (
            r#"{"type": "long", "logicalType": "time-micros"}"#,
            Some(LogicalType::TimeMicros),
        ),
        (
            r#"{"type": "long", "logicalType": "timestamp-millis"}"#,
            Some(LogicalType::TimestampMillis),
        ),
        (
            r#"{"type": "long", "logicalType": "timestamp-micros"}"#,
            Some(LogicalType::TimestampMicros),
        ),
        (
            r#"{"type": "long", "logicalType": "timestamp-nanos"}"#,
            Some(LogicalType::TimestampNanos),
        ),
        (
            r#"{"type": "long", "logicalType": "local-timestamp-millis"}"#,
            Some(LogicalType::LocalTimestampMillis),
        ),
        (
            r#"{"type": "long", "logicalType": "local-timestamp-micros"}"#,
            Some(LogicalType::LocalTimestampMicros),
        ),
        (
            r#"{"type": "long", "logicalType": "local-timestamp-nanos"}"#,
            Some(LogicalType::LocalTimestampNanos),
        ),
        (
            r#"{"type": "fixed", "size": 12, "name": "d", "logicalType": "duration"}"#,
            Some(LogicalType::Duration),
        ),
        // Scale greater than precision: ignored (the spec's own example of an invalid logical type).
        (
            r#"{"type": "bytes", "logicalType": "decimal", "precision": 2, "scale": 3}"#,
            None,
        ),
        (r#"{"type": "bytes", "logicalType": "decimal"}"#, None),
        (
            r#"{"type": "bytes", "logicalType": "decimal", "precision": 0}"#,
            None,
        ),
        // 2 bytes hold at most floor(log10(2^15 - 1)) = 4 digits.
        (
            r#"{"type": "fixed", "size": 2, "name": "f", "logicalType": "decimal", "precision": 4}"#,
            Some(LogicalType::Decimal {
                precision: 4,
                scale: 0,
            }),
        ),
        (
            r#"{"type": "fixed", "size": 2, "name": "f", "logicalType": "decimal", "precision": 5}"#,
            None,
        ),
        (r#"{"type": "int", "logicalType": "uuid"}"#, None),
        (
            r#"{"type": "fixed", "size": 8, "name": "f", "logicalType": "uuid"}"#,
            None,
        ),
        (r#"{"type": "int", "logicalType": "no-such-type"}"#, None),
        (r#"{"type": "long", "logicalType": 5}"#, None),
    ];
    for (schema, want) in cases {
        let s = Schema::parse(schema).unwrap_or_else(|e| panic!("{schema}: {e}"));
        assert_eq!(s.logical_type(s.root()), want, "{schema}");
    }
    // Values use the underlying type's encoding and JSON encoding.
    assert_eq!(
        json(r#"{"type": "int", "logicalType": "date"}"#, &zz(19000)),
        "19000"
    );
    assert_eq!(
        json(
            r#"{"type": "bytes", "logicalType": "decimal", "precision": 4, "scale": 2}"#,
            &[0x04, 0x30, 0x39]
        ),
        "\"09\""
    );
}

/// § Object Container Files: header, metadata, sync markers, blocks; § Required
/// Codecs: null and deflate.
#[test]
fn container_files() {
    let schema = r#"{"type":"record","name":"test","fields":[{"name":"a","type":"long"},{"name":"b","type":"string"}]}"#;
    let rec = |a: i64, b: &str| [zz(a), bstr(b.as_bytes())].concat();
    let b1 = [rec(27, "foo"), rec(-1, "")].concat();
    let b2 = rec(3, "x");
    let file = container(schema, None, &[(2, &b1), (1, &b2)]);
    let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
    assert_eq!(c.records.len(), 3);
    assert_eq!(c.blocks, 2);
    assert_eq!(c.codec, utilify_avro::Codec::Null);
    assert_eq!(c.sync, common::SYNC);
    assert_eq!(c.metadata("avro.schema"), Some(schema.as_bytes()));
    let lines = avro_to_json(&file, &Options::SPEC.layout(Layout::Lines)).unwrap();
    assert_eq!(
        lines,
        "{\"a\":27,\"b\":\"foo\"}\n{\"a\":-1,\"b\":\"\"}\n{\"a\":3,\"b\":\"x\"}\n"
    );
    assert_eq!(
        avro_to_json(&file, &Options::SPEC).unwrap(),
        "[\n  {\n    \"a\": 27,\n    \"b\": \"foo\"\n  },\n  {\n    \"a\": -1,\n    \"b\": \"\"\n  },\n  {\n    \"a\": 3,\n    \"b\": \"x\"\n  }\n]"
    );

    // Deflate: raw RFC 1951 data. A stored (uncompressed) deflate block:
    // BFINAL=1, BTYPE=00, LEN, NLEN, data.
    let mut deflated = vec![0x01];
    deflated.extend((b1.len() as u16).to_le_bytes());
    deflated.extend((!(b1.len() as u16)).to_le_bytes());
    deflated.extend(&b1);
    let file = container(schema, Some("deflate"), &[(2, &deflated)]);
    let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
    assert_eq!(c.codec, utilify_avro::Codec::Deflate);
    assert_eq!(c.records.len(), 2);
    // "If codec is absent, it is assumed to be null"; "null" is explicit.
    let file = container("\"int\"", Some("null"), &[(1, &zz(5))]);
    assert_eq!(
        avro_to_json(&file, &Options::SPEC.layout(Layout::Lines)).unwrap(),
        "5\n"
    );
    // Unknown codecs are rejected, and optional ones without their feature.
    let file = container("\"int\"", Some("lzo"), &[(1, &zz(5))]);
    assert!(
        matches!(read_container(&file, &DecodeOptions::SPEC), Err(Error::UnsupportedCodec(c)) if c == "lzo")
    );
    #[cfg(not(feature = "xz"))]
    {
        let file = container("\"int\"", Some("xz"), &[(1, &zz(5))]);
        assert!(
            matches!(read_container(&file, &DecodeOptions::SPEC), Err(Error::UnsupportedCodec(c)) if c == "xz")
        );
    }
    // The header's magic is "Obj" followed by 1.
    let mut bad = container("\"int\"", None, &[]);
    bad[3] = 0;
    assert!(matches!(
        read_container(&bad, &DecodeOptions::SPEC),
        Err(Error::BadMagic)
    ));
    // avro.schema is required.
    let mut no_schema = b"Obj\x01".to_vec();
    no_schema.push(0);
    no_schema.extend(common::SYNC);
    assert!(matches!(
        read_container(&no_schema, &DecodeOptions::SPEC),
        Err(Error::BadHeader { .. })
    ));
}

/// § Object Container Files: a block must end with the file's sync marker,
/// and its data must hold exactly `count` objects.
#[test]
fn container_integrity() {
    let mut file = container("\"int\"", None, &[(1, &zz(1)), (1, &zz(2))]);
    let n = file.len();
    file[n - 1] ^= 1;
    match read_container(&file, &DecodeOptions::SPEC) {
        Err(Error::SyncMismatch { block: 1, offset }) => assert_eq!(offset, n - 16),
        other => panic!("{other:?}"),
    }
    let file = container("\"int\"", None, &[(1, &[zz(1), zz(2)].concat())]);
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::TrailingData { block: Some(0), .. })
    ));
    let file = container("\"int\"", None, &[(3, &[zz(1), zz(2)].concat())]);
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::UnexpectedEof { block: Some(0), .. })
    ));
    let file = container("\"int\"", None, &[(1, &zz(1))]);
    assert!(matches!(
        read_container(&file[..file.len() - 3], &DecodeOptions::SPEC),
        Err(Error::UnexpectedEof { .. })
    ));
    // A file with a header and no blocks holds no objects.
    let file = container("\"int\"", None, &[]);
    assert_eq!(
        read_container(&file, &DecodeOptions::SPEC)
            .unwrap()
            .records
            .len(),
        0
    );
}

/// § Parsing Canonical Form: the transformations, on a schema using all of them.
#[test]
fn canonical_form() {
    let s = Schema::parse(
        r#"{"namespace":"x.y","type":"record","name":"R","doc":"d","aliases":["Q"],
            "fields":[{"name":"a","type":{"type":"int"},"default":1,"order":"descending"},
                      {"name":"b","type":{"type":"fixed","name":"F","size":4,"doc":"x"}},
                      {"name":"c","type":["null","F",{"type":"enum","name":"\u0045","symbols":["A"]}]},
                      {"name":"d","type":{"type":"long","logicalType":"timestamp-millis"}}]}"#,
    )
    .unwrap();
    assert_eq!(
        s.canonical_form().unwrap(),
        r#"{"name":"x.y.R","type":"record","fields":[{"name":"a","type":"int"},{"name":"b","type":{"name":"x.y.F","type":"fixed","size":4}},{"name":"c","type":["null","x.y.F",{"name":"x.y.E","type":"enum","symbols":["A"]}]},{"name":"d","type":"long"}]}"#
    );
}

/// § Schema Fingerprints: fingerprint64 of the empty input is EMPTY.
#[test]
fn fingerprint_empty() {
    assert_eq!(utilify_avro::fingerprint64(b""), 0xc15d_213a_a4d7_a795);
}

/// § Schema Declaration: a schema is a string, an object or an array; named
/// types need a valid name (§ Names), `doc` is a string, and `bytes` defaults
/// are strings of code points U+0000–U+00FF (§ Records).
#[test]
fn schema_rejections() {
    for (schema, ok) in [
        (r#"{"type":"record","fields":[]}"#, false),
        (r#"{"type":"error","name":"E","fields":[]}"#, false),
        (r#"{"type":"record","name":".R","fields":[]}"#, false),
        (r#"{"type":"record","name":"R","doc":5,"fields":[]}"#, false),
        (
            r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int","aliases":"b"}]}"#,
            false,
        ),
        (
            r#"{"type":"record","name":"R","fields":[{"name":"a","type":"bytes","default":"\u0100"}]}"#,
            false,
        ),
        (
            r#"{"type":"record","name":"R","fields":[{"name":"a","type":"bytes","default":"\u00ff"}]}"#,
            true,
        ),
        (r#"{"type":{"type":"int"}}"#, false),
        (r#"5"#, false),
        (r#"[]"#, true),
    ] {
        assert_eq!(
            Schema::parse_with(schema, &SchemaOptions::SPEC).is_ok(),
            ok,
            "{schema}"
        );
    }
}
