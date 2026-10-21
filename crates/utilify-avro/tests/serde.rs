//! The serde data format and serde_json interoperation.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utilify_avro::serde::{
    from_datum, from_single_object, from_slice, from_slice_with, to_datum, to_single_object, to_vec,
};
use utilify_avro::{
    Datum, DecodeOptions, EncodeOptions, Error, Resolution, ResolveOptions, Schema,
    decode_datum_exact, encode_datum,
};

fn s(t: &str) -> Schema {
    Schema::parse(t).unwrap()
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
enum Shape {
    Null,
    Circle(Circle),
    #[serde(rename = "long")]
    Id(i64),
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Circle {
    r: f64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
enum Suit {
    Spades,
    Hearts,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Everything {
    b: bool,
    small: u8,
    i: i32,
    l: i64,
    f: f32,
    d: f64,
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
    s: String,
    md5: [u8; 4],
    suit: Suit,
    list: Vec<i32>,
    map: BTreeMap<String, String>,
    opt: Option<String>,
    shape: Shape,
    pair: (i32, String),
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default)]
    skipped: Option<i32>,
}

const SCHEMA: &str = r#"{"type":"record","name":"ns.Everything","fields":[
  {"name":"b","type":"boolean"},
  {"name":"small","type":"int"},
  {"name":"i","type":"int"},
  {"name":"l","type":"long"},
  {"name":"f","type":"float"},
  {"name":"d","type":"double"},
  {"name":"bytes","type":"bytes"},
  {"name":"s","type":"string"},
  {"name":"md5","type":{"type":"fixed","name":"MD5","size":4}},
  {"name":"suit","type":{"type":"enum","name":"Suit","symbols":["Spades","Hearts"]}},
  {"name":"list","type":{"type":"array","items":"int"}},
  {"name":"map","type":{"type":"map","values":"string"}},
  {"name":"opt","type":["null","string"]},
  {"name":"shape","type":["null",{"type":"record","name":"Circle","fields":[{"name":"r","type":"double"}]},"long"]},
  {"name":"pair","type":{"type":"record","name":"Pair","fields":[{"name":"a","type":"int"},{"name":"b","type":"string"}]}},
  {"name":"skipped","type":["null","int"],"default":null}
]}"#;

fn sample() -> Everything {
    Everything {
        b: true,
        small: 200,
        i: -5,
        l: i64::MIN,
        f: 0.5,
        d: -1e300,
        bytes: vec![0, 255],
        s: "héllo".into(),
        md5: [1, 2, 3, 4],
        suit: Suit::Hearts,
        list: vec![1, 2, 3],
        map: [("k".to_string(), "v".to_string())].into_iter().collect(),
        opt: Some("x".into()),
        shape: Shape::Circle(Circle { r: 2.0 }),
        pair: (7, "seven".into()),
        skipped: None,
    }
}

#[test]
fn derive_round_trip() {
    let schema = s(SCHEMA);
    for shape in [Shape::Null, Shape::Circle(Circle { r: 1.5 }), Shape::Id(9)] {
        let mut v = sample();
        v.shape = shape;
        let bytes = to_vec(&v, &schema).unwrap();
        // The same bytes as the Datum path.
        let d = decode_datum_exact(&schema, &bytes, &DecodeOptions::SPEC).unwrap();
        assert_eq!(
            encode_datum(&schema, &d, &EncodeOptions::SPEC).unwrap(),
            bytes
        );
        let back: Everything = from_slice(&bytes, &schema).unwrap();
        assert_eq!(back, v);
        assert_eq!(from_datum::<Everything>(&d, &schema).unwrap(), v);
        assert_eq!(to_datum(&v, &schema).unwrap(), d);
    }
    // A skipped field takes its default; a present one is written.
    let mut v = sample();
    v.skipped = Some(3);
    let back: Everything = from_slice(&to_vec(&v, &schema).unwrap(), &schema).unwrap();
    assert_eq!(back.skipped, Some(3));
}

#[test]
fn borrowed_strings_and_bytes() {
    #[derive(Deserialize, Debug, PartialEq)]
    struct B<'a> {
        s: &'a str,
        #[serde(borrow)]
        b: &'a [u8],
    }
    let schema = s(
        r#"{"type":"record","name":"B","fields":[{"name":"s","type":"string"},{"name":"b","type":"bytes"}]}"#,
    );
    let bytes = [0x04, b'h', b'i', 0x02, 0xff];
    let v: B = from_slice(&bytes, &schema).unwrap();
    assert_eq!(
        v,
        B {
            s: "hi",
            b: &[0xff]
        }
    );
    // Trailing bytes are an error.
    assert!(matches!(
        from_slice::<B>(&[0x04, b'h', b'i', 0x02, 0xff, 0], &schema),
        Err(Error::TrailingData { offset: 5, .. })
    ));
}

#[test]
fn mismatches_are_errors() {
    let schema = s(r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"}]}"#);
    #[derive(Serialize)]
    struct Wrong {
        a: String,
    }
    match to_vec(&Wrong { a: "x".into() }, &schema) {
        Err(Error::Mismatch { path, .. }) => assert_eq!(path, "/a"),
        other => panic!("{other:?}"),
    }
    #[derive(Serialize)]
    struct Extra {
        a: i32,
        b: i32,
    }
    assert!(to_vec(&Extra { a: 1, b: 2 }, &schema).is_err());
    #[derive(Serialize)]
    struct Missing {}
    assert!(to_vec(&Missing {}, &schema).is_err());
    // Out of range.
    assert!(to_vec(&(1u64 << 40), &s("\"int\"")).is_err());
    assert_eq!(
        to_vec(&(1u64 << 40), &s("\"long\"")).unwrap(),
        encode_datum(&s("\"long\""), &Datum::Long(1 << 40), &EncodeOptions::SPEC).unwrap()
    );
    assert!(from_slice::<u8>(&[0x80, 0x04], &s("\"int\"")).is_err());
    // Unknown enum symbol.
    assert!(
        to_vec(
            &"Clubs",
            &s(r#"{"type":"enum","name":"S","symbols":["A"]}"#)
        )
        .is_err()
    );
}

#[test]
fn unions_pick_branches_by_kind() {
    let schema = s(r#"["null","int","string",{"type":"array","items":"int"}]"#);
    assert_eq!(
        to_datum(&None::<i32>, &schema).unwrap(),
        Datum::Union(0, Box::new(Datum::Null))
    );
    assert_eq!(
        to_datum(&Some(5), &schema).unwrap(),
        Datum::Union(1, Box::new(Datum::Int(5)))
    );
    assert_eq!(
        to_datum(&"x", &schema).unwrap(),
        Datum::Union(2, Box::new(Datum::String("x".into())))
    );
    assert_eq!(
        to_datum(&vec![1], &schema).unwrap(),
        Datum::Union(3, Box::new(Datum::Array(vec![Datum::Int(1)])))
    );
    // Read untagged into a self-describing type.
    let bytes = to_vec(&"x", &schema).unwrap();
    let v: Datum = from_slice(&bytes, &schema).unwrap();
    assert_eq!(v, Datum::String("x".into()));
}

#[test]
fn limits_apply() {
    const STACK: usize = 512 * 1024;
    // Zero-size values count against the budget.
    let schema = s(r#"{"type":"array","items":"null"}"#);
    let bytes = encode_datum(
        &schema,
        &Datum::Array(vec![Datum::Null; 1000]),
        &EncodeOptions::SPEC,
    )
    .unwrap();
    assert_eq!(from_slice::<Vec<()>>(&bytes, &schema).unwrap().len(), 1000);
    let tight = DecodeOptions::SPEC.max_zero_size_items(999);
    assert!(matches!(
        from_slice_with::<Vec<()>>(&bytes, &schema, &tight),
        Err(Error::LimitExceeded { .. })
    ));
    // Nesting is limited to 128 by default; serde recursion stays on the stack.
    let t = r#"{"type":"record","name":"N","fields":[{"name":"c","type":["null","N"]}]}"#;
    let schema = s(t);
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct N {
        c: Option<Box<N>>,
    }
    let mut bytes = vec![2u8; 1000];
    bytes.push(0);
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            assert!(matches!(
                from_slice::<N>(&bytes, &schema),
                Err(Error::DepthLimitExceeded { .. })
            ));
            let ok = &bytes[bytes.len() - 60..];
            assert!(from_slice::<N>(ok, &schema).is_ok());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn single_object_and_resolution() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct V1 {
        id: i32,
    }
    #[derive(Deserialize, Debug, PartialEq)]
    struct V2 {
        id: i64,
        name: String,
    }
    let w = s(r#"{"type":"record","name":"V","fields":[{"name":"id","type":"int"}]}"#);
    let r = s(
        r#"{"type":"record","name":"V","fields":[{"name":"id","type":"long"},{"name":"name","type":"string","default":"?"}]}"#,
    );
    let msg = to_single_object(&V1 { id: 4 }, &w).unwrap();
    assert_eq!(from_single_object::<V1>(&msg, &w).unwrap(), V1 { id: 4 });
    assert!(matches!(
        from_single_object::<V1>(&msg, &r),
        Err(Error::FingerprintMismatch { .. })
    ));
    let plan = Resolution::new(&w, &r, &ResolveOptions::SPEC).unwrap();
    let v: V2 = utilify_avro::serde::from_slice_resolved(&msg[10..], &plan).unwrap();
    assert_eq!(
        v,
        V2 {
            id: 4,
            name: "?".into()
        }
    );
}

#[test]
fn datum_serde_is_schemaless() {
    let d = Datum::Record(vec![
        Datum::Long(1),
        Datum::Union(1, Box::new(Datum::String("a".into()))),
        Datum::Map(vec![("k".into(), Datum::Null)]),
    ]);
    assert_eq!(serde_json::to_string(&d).unwrap(), r#"[1,"a",{"k":null}]"#);
    let back: Datum = serde_json::from_str(r#"[1,"a",{"k":null},2.5,true]"#).unwrap();
    assert_eq!(
        back,
        Datum::Array(vec![
            Datum::Long(1),
            Datum::String("a".into()),
            Datum::Map(vec![("k".into(), Datum::Null)]),
            Datum::Double(2.5),
            Datum::Boolean(true)
        ])
    );
    let mut deep = Datum::Null;
    for _ in 0..200 {
        deep = Datum::Array(vec![deep]);
    }
    assert!(serde_json::to_string(&deep).is_err());
}

#[cfg(feature = "serde_json")]
#[test]
fn serde_json_values() {
    use utilify_avro::{JsonOptions, JsonReadOptions, datum_from_json_value, datum_to_json_value};
    let schema = s(r#"["null","long",{"type":"fixed","name":"F","size":2}]"#);
    let d = Datum::Union(2, Box::new(Datum::Fixed(vec![0, 200])));
    let v = datum_to_json_value(&schema, schema.root(), &d, &JsonOptions::COMPACT).unwrap();
    assert_eq!(v, serde_json::json!({"F": "\u{0}\u{c8}"}));
    assert_eq!(
        datum_from_json_value(&schema, schema.root(), &v, &JsonReadOptions::SPEC).unwrap(),
        d
    );
    let big = Datum::Union(1, Box::new(Datum::Long(i64::MAX)));
    let v = datum_to_json_value(&schema, schema.root(), &big, &JsonOptions::COMPACT).unwrap();
    assert_eq!(v, serde_json::json!({"long": i64::MAX}));
    let schema2 = Schema::from_serde_json(
        &serde_json::json!({"type":"array","items":"int"}),
        &utilify_avro::SchemaOptions::SPEC,
    )
    .unwrap();
    assert_eq!(
        schema2.canonical_form().unwrap(),
        r#"{"type":"array","items":"int"}"#
    );
}

#[test]
fn fuzz_regression_empty_map_in_union() {
    // Found by fuzzing: an empty map (count 0) read through deserialize_any
    // read a second block count.
    let union = s(
        r#"["null","boolean","int","long","float","double","bytes","string",{"type":"array","items":"int"},{"type":"map","values":"string"}]"#,
    );
    let d: Datum = from_slice(&[0x12, 0x00], &union).unwrap();
    assert_eq!(d, Datum::Map(vec![]));
    let d: Datum = from_slice(&[0x10, 0x00], &union).unwrap();
    assert_eq!(d, Datum::Array(vec![]));
}
