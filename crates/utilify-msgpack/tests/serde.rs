//! The serde data format: mapping of the serde data model (DESIGN.md),
//! struct and variant representations, borrowing, extensions, `Value`,
//! errors and limits.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::borrow::Cow;
use std::collections::BTreeMap;

use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use utilify_msgpack::{
    DecodeErrorKind, DecodeOptions, Deserializer, EncodeErrorKind, EncodeOptions, Ext, Extension,
    ExtensionError, ExtensionType, FloatFormat, Map, Payload, Str, StructRepr, Timestamp, Value,
    VariantRepr, decode, encode, from_slice, from_slice_with, from_value, to_value, to_vec,
    to_vec_with,
};

fn round<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(
    v: T,
    bytes: &[u8],
) {
    assert_eq!(to_vec(&v).unwrap(), bytes, "{v:?}");
    assert_eq!(from_slice::<T>(bytes).unwrap(), v);
}

#[test]
fn primitives_use_the_smallest_formats() {
    round(true, b"\xc3");
    round((), b"\xc0");
    round(None::<u8>, b"\xc0");
    round(Some(5u8), b"\x05");
    round(-1i8, b"\xff");
    round(-33i32, b"\xd0\xdf");
    round(200u8, b"\xcc\xc8");
    round(65535u16, b"\xcd\xff\xff");
    round(-2147483648i64, b"\xd2\x80\x00\x00\x00");
    round(u64::MAX, b"\xcf\xff\xff\xff\xff\xff\xff\xff\xff");
    round(i64::MIN, b"\xd3\x80\x00\x00\x00\x00\x00\x00\x00");
    round(1u128 << 63, b"\xcf\x80\x00\x00\x00\x00\x00\x00\x00");
    round(-5i128, b"\xfb");
    round(1.5f32, b"\xca\x3f\xc0\x00\x00");
    round(1.5f64, b"\xca\x3f\xc0\x00\x00");
    round(0.1f64, b"\xcb\x3f\xb9\x99\x99\x99\x99\x99\x9a");
    round('é', b"\xa2\xc3\xa9");
    round(String::from("hi"), b"\xa2hi");
    round(serde_bytes::ByteBuf::from(vec![1, 2]), b"\xc4\x02\x01\x02");
    round(vec![1u8, 2], b"\x92\x01\x02");
    round((1u8, "a".to_string()), b"\x92\x01\xa1a");
    round(BTreeMap::from([(1u8, false)]), b"\x81\x01\xc2");
    let wide = EncodeOptions::new().float_format(FloatFormat::Float64);
    assert_eq!(
        to_vec_with(&1.5f32, &wide).unwrap(),
        b"\xcb\x3f\xf8\0\0\0\0\0\0"
    );
    assert_eq!(
        to_vec(&(1u128 << 64)).unwrap_err().kind(),
        EncodeErrorKind::IntegerOutOfRange
    );
    assert_eq!(
        to_vec(&i128::MIN).unwrap_err().kind(),
        EncodeErrorKind::IntegerOutOfRange
    );
}

#[test]
fn integers_and_floats_convert_on_the_way_in() {
    // Any integer format reaches any integer type that holds the value.
    assert_eq!(from_slice::<u8>(b"\xd3\0\0\0\0\0\0\0\x07").unwrap(), 7);
    assert_eq!(from_slice::<i16>(b"\xcc\xff").unwrap(), 255);
    assert!(from_slice::<u8>(b"\xcd\x01\x00").is_err());
    assert!(from_slice::<u32>(b"\xff").is_err());
    assert_eq!(from_slice::<f64>(b"\x05").unwrap(), 5.0);
    assert_eq!(from_slice::<f64>(b"\xca\x3f\xc0\x00\x00").unwrap(), 1.5);
    assert_eq!(
        from_slice::<i128>(b"\xcf\xff\xff\xff\xff\xff\xff\xff\xff").unwrap(),
        u64::MAX as i128
    );
}

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
enum Shape {
    Empty,
    Circle(u8),
    Pair(u8, u8),
    Rect { w: u8, h: u8 },
}

#[test]
fn structs_as_maps_or_arrays() {
    let p = Point { x: 1, y: -1 };
    assert_eq!(to_vec(&p).unwrap(), b"\x82\xa1x\x01\xa1y\xff");
    let arr = EncodeOptions::new().struct_repr(StructRepr::Array);
    assert_eq!(to_vec_with(&p, &arr).unwrap(), b"\x92\x01\xff");
    // The deserializer reads both, and maps in any order or keyed by index.
    for bytes in [
        &b"\x82\xa1x\x01\xa1y\xff"[..],
        b"\x92\x01\xff",
        b"\x82\xa1y\xff\xa1x\x01",
        b"\x82\x00\x01\x01\xff",
        b"\x83\xa1x\x01\xa5extra\xc0\xa1y\xff",
    ] {
        assert_eq!(from_slice::<Point>(bytes).unwrap(), p, "{bytes:02x?}");
    }
    assert!(from_slice::<Point>(b"\x81\xa1x\x01").is_err()); // missing y
    assert!(from_slice::<Point>(b"\x93\x01\xff\x00").is_err()); // too many
}

#[test]
fn skipped_fields() {
    #[derive(Serialize)]
    struct S {
        a: u8,
        #[serde(skip_serializing_if = "Option::is_none")]
        b: Option<u8>,
    }
    let s = S { a: 1, b: None };
    assert_eq!(to_vec(&s).unwrap(), b"\x81\xa1a\x01");
    let arr = EncodeOptions::new().struct_repr(StructRepr::Array);
    assert_eq!(
        to_vec_with(&s, &arr).unwrap_err().kind(),
        EncodeErrorKind::SkippedFieldInArray
    );
    assert_eq!(
        to_vec_with(&S { a: 1, b: Some(2) }, &arr).unwrap(),
        b"\x92\x01\x02"
    );
}

#[test]
fn enums_by_name_or_index() {
    let cases: [(Shape, &[u8], &[u8]); 4] = [
        (Shape::Empty, b"\xa5Empty", b"\x00"),
        (Shape::Circle(3), b"\x81\xa6Circle\x03", b"\x81\x01\x03"),
        (
            Shape::Pair(1, 2),
            b"\x81\xa4Pair\x92\x01\x02",
            b"\x81\x02\x92\x01\x02",
        ),
        (
            Shape::Rect { w: 1, h: 2 },
            b"\x81\xa4Rect\x82\xa1w\x01\xa1h\x02",
            b"\x81\x03\x92\x01\x02",
        ),
    ];
    for (v, named, compact) in cases {
        assert_eq!(to_vec(&v).unwrap(), named);
        assert_eq!(to_vec_with(&v, &EncodeOptions::COMPACT).unwrap(), compact);
        assert_eq!(from_slice::<Shape>(named).unwrap(), v);
        assert_eq!(from_slice::<Shape>(compact).unwrap(), v);
    }
    let by_index = EncodeOptions::new().variant_repr(VariantRepr::Index);
    assert_eq!(to_vec_with(&Shape::Empty, &by_index).unwrap(), b"\x00");
    // Unit variants also as {name: nil}.
    assert_eq!(
        from_slice::<Shape>(b"\x81\xa5Empty\xc0").unwrap(),
        Shape::Empty
    );
    assert!(from_slice::<Shape>(b"\xa6Circle").is_err()); // content missing
    assert!(from_slice::<Shape>(b"\xa4Nope").is_err());
    assert!(from_slice::<Shape>(b"\x82\xa5Empty\xc0\xa5Empty\xc0").is_err());
    assert!(from_slice::<Shape>(b"\x90").is_err());
}

#[test]
fn internally_tagged_and_untagged_enums() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    #[serde(tag = "t")]
    enum Tagged {
        A { n: u8 },
    }
    let v = Tagged::A { n: 1 };
    let bytes = to_vec(&v).unwrap();
    assert_eq!(bytes, b"\x82\xa1t\xa1A\xa1n\x01");
    assert_eq!(from_slice::<Tagged>(&bytes).unwrap(), v);

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    #[serde(untagged)]
    enum Loose {
        Num(u64),
        Text(String),
        Ext(Extension),
    }
    for v in [
        Loose::Num(5),
        Loose::Text("x".into()),
        Loose::Ext(Extension::new(4, vec![9])),
    ] {
        let bytes = to_vec(&v).unwrap();
        assert_eq!(from_slice::<Loose>(&bytes).unwrap(), v);
    }
}

#[test]
fn flatten_and_unknown_lengths_are_buffered() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Outer {
        a: u8,
        #[serde(flatten)]
        rest: BTreeMap<String, u8>,
    }
    let v = Outer {
        a: 1,
        rest: BTreeMap::from([("b".into(), 2)]),
    };
    let bytes = to_vec(&v).unwrap();
    assert_eq!(bytes, b"\x82\xa1a\x01\xa1b\x02");
    assert_eq!(from_slice::<Outer>(&bytes).unwrap(), v);

    struct Unsized(usize);
    impl Serialize for Unsized {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;
            let mut seq = s.serialize_seq(None)?;
            for i in 0..self.0 {
                seq.serialize_element(&i)?;
            }
            seq.end()
        }
    }
    assert_eq!(to_vec(&Unsized(2)).unwrap(), b"\x92\x00\x01");
    let big = to_vec(&Unsized(20)).unwrap();
    assert_eq!(&big[..3], b"\xdc\x00\x14");
    assert_eq!(
        from_slice::<Vec<usize>>(&big).unwrap(),
        (0..20).collect::<Vec<_>>()
    );
}

#[test]
fn borrowed_strings_and_bytes() {
    #[derive(Deserialize)]
    struct B<'a> {
        #[serde(borrow)]
        s: &'a str,
        #[serde(borrow)]
        b: &'a [u8],
        #[serde(borrow)]
        c: Cow<'a, str>,
    }
    let input = to_vec(&serde_json::json!({})).unwrap(); // smoke: a map
    assert_eq!(input, b"\x80");
    let bytes = b"\x83\xa1s\xa2hi\xa1b\xc4\x01\x07\xa1c\xa1z";
    let v: B = from_slice(bytes).unwrap();
    assert_eq!(v.s, "hi");
    assert_eq!(v.b, [7]);
    assert!(matches!(v.c, Cow::Borrowed("z")));
    assert!(std::ptr::eq(v.s.as_ptr(), bytes[4..].as_ptr()));
}

#[test]
fn invalid_utf8() {
    let e = from_slice::<String>(b"\xa2a\xff").unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::InvalidUtf8, Some(2))
    );
    // Lenient: the bytes reach the visitor as bytes.
    let lenient = DecodeOptions::new().allow_invalid_utf8(true);
    let b: serde_bytes::ByteBuf = from_slice_with(b"\xa2a\xff", &lenient).unwrap();
    assert_eq!(b.as_slice(), b"a\xff");
    let v: Value = from_slice_with(b"\xa2a\xff", &lenient).unwrap();
    assert_eq!(v, Value::String(Str::from_bytes(b"a\xff".to_vec())));
    let raw = EncodeOptions::new().allow_invalid_utf8(true);
    assert_eq!(to_vec_with(&v, &raw).unwrap(), b"\xa2a\xff"); // still a str
    assert_eq!(to_vec(&v).unwrap_err().kind(), EncodeErrorKind::InvalidUtf8);
}

#[test]
fn errors_have_kinds_and_offsets() {
    let e = from_slice::<(u8, u8)>(b"\x92\x01\xa1x").unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::Custom);
    assert_eq!(e.offset(), Some(2));
    assert!(e.to_string().contains("invalid type"), "{e}");
    let e = from_slice::<u8>(b"\x01\x02").unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::TrailingBytes, Some(1))
    );
    let e = from_slice::<Vec<u8>>(b"\x92\x01").unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::UnexpectedEnd, Some(2))
    );
    let e = from_slice::<Vec<u8>>(b"\x92\x01\xc1").unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::ReservedMarker, Some(2))
    );
    let e = from_slice::<Timestamp>(b"\xd5\xff\x00\x00").unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (
            DecodeErrorKind::InvalidTimestampLength { length: 2 },
            Some(0)
        )
    );
    // Hostile declared lengths: no allocation, an error at the end.
    let e = from_slice::<Vec<u8>>(b"\xdd\xff\xff\xff\xff\x01").unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::UnexpectedEnd);
    let e = from_slice::<BTreeMap<u8, u8>>(b"\xdf\xff\xff\xff\xff").unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::UnexpectedEnd);
}

#[test]
fn depth_limit() {
    let mut bytes = vec![0x91; 10];
    bytes.push(0xc0);
    // Iterative paths: max_depth.
    let opts = DecodeOptions::new().max_depth(9);
    for e in [
        from_slice_with::<Value>(&bytes, &opts).unwrap_err(),
        from_slice_with::<serde_json::Value>(&bytes, &opts).unwrap_err(),
        from_slice_with::<serde::de::IgnoredAny>(&bytes, &opts).unwrap_err(),
    ] {
        assert_eq!(e.kind(), DecodeErrorKind::DepthLimitExceeded { limit: 9 });
        assert_eq!(e.offset(), Some(9));
    }
    assert!(from_slice_with::<Value>(&bytes, &opts.max_depth(10)).is_ok());
    assert!(from_slice_with::<serde::de::IgnoredAny>(&bytes, &opts.max_depth(10)).is_ok());
    // Recursive serde visitors: max_recursion; Value stays iterative.
    let opts = DecodeOptions::new().max_recursion(9);
    let e = from_slice_with::<serde_json::Value>(&bytes, &opts).unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::DepthLimitExceeded { limit: 9 });
    assert!(from_slice_with::<Value>(&bytes, &opts).is_ok());
    assert!(from_slice_with::<serde::de::IgnoredAny>(&bytes, &opts).is_ok());
    let e = from_slice_with::<(Vec<Vec<u8>>,)>(
        b"\x91\x91\x91\x01",
        &DecodeOptions::new().max_recursion(2),
    )
    .unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::DepthLimitExceeded { limit: 2 }, Some(2))
    );
    // Ignored content is validated too.
    assert!(from_slice::<serde::de::IgnoredAny>(b"\x92\xa1\xff\x00").is_err());
    assert!(from_slice::<Point>(b"\x83\xa1x\x01\xa1y\xff\xa1z\xc1").is_err());
}

#[test]
fn extensions_and_timestamps() {
    let e = Extension::new(7, vec![1, 2]);
    round(e.clone(), b"\xd5\x07\x01\x02");
    round(Extension::new(-5, vec![0; 3]), b"\xc7\x03\xfb\0\0\0");
    let t = Timestamp::new(1514862245, 678901234).unwrap();
    round(t, b"\xd7\xff\xa1\xdc\xd7\xc8\x5a\x4a\xf6\xa5");
    round(
        Timestamp::from_seconds(-1),
        b"\xc7\x0c\xff\0\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff",
    );
    // Extension reads timestamps as raw extensions; Timestamp reads
    // [seconds, nanoseconds] arrays too.
    assert_eq!(
        from_slice::<Extension>(b"\xd6\xff\0\0\0\x01").unwrap(),
        Extension::new(-1, vec![0, 0, 0, 1])
    );
    assert_eq!(
        from_slice::<Timestamp>(b"\x92\x01\x02").unwrap(),
        Timestamp::new(1, 2).unwrap()
    );
    assert!(from_slice::<Timestamp>(b"\xd5\x05\0\0").is_err()); // another type
    assert!(from_slice::<Timestamp>(b"\x92\x01\xce\x3b\x9a\xca\x00").is_err()); // 10^9 ns
    // Other formats see (type, data) and (seconds, nanoseconds).
    assert_eq!(serde_json::to_string(&e).unwrap(), "[7,[1,2]]");
    assert_eq!(serde_json::to_string(&t).unwrap(), "[1514862245,678901234]");
    assert_eq!(serde_json::from_str::<Extension>("[7,[1,2]]").unwrap(), e);
    assert_eq!(
        serde_json::from_str::<Timestamp>("[1514862245,678901234]").unwrap(),
        t
    );
    // deserialize_any sees an extension as a newtype of (type, bytes).
    assert!(from_slice::<serde_json::Value>(b"\xd4\x01\x00").is_err());
}

#[derive(Debug, PartialEq, Clone, Copy)]
struct Celsius(i16);

impl ExtensionType for Celsius {
    const TYPE_ID: i8 = 12;
    fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
        out.write(&self.0.to_be_bytes())
    }
    fn from_payload(data: &[u8]) -> Result<Self, ExtensionError> {
        <[u8; 2]>::try_from(data)
            .map(|b| Celsius(i16::from_be_bytes(b)))
            .map_err(|_| ExtensionError::new("2 bytes expected"))
    }
}

#[test]
fn typed_extensions() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Reading {
        #[serde(with = "utilify_msgpack::ext")]
        temp: Celsius,
        other: Ext<Celsius>,
    }
    let r = Reading {
        temp: Celsius(-2),
        other: Ext(Celsius(300)),
    };
    let bytes = to_vec(&r).unwrap();
    assert_eq!(
        bytes,
        b"\x82\xa4temp\xd5\x0c\xff\xfe\xa5other\xd5\x0c\x01\x2c"
    );
    assert_eq!(from_slice::<Reading>(&bytes).unwrap(), r);
    let e = from_slice::<Ext<Celsius>>(b"\xd5\x0d\x00\x00").unwrap_err();
    assert!(e.to_string().contains("expected extension type 12"), "{e}");
    let e = from_slice::<Ext<Celsius>>(b"\xd4\x0c\x00").unwrap_err();
    assert!(e.to_string().contains("2 bytes expected"), "{e}");
    assert_eq!(
        from_slice::<Ext<Timestamp>>(b"\xd6\xff\0\0\0\x05")
            .unwrap()
            .0,
        Timestamp::from_seconds(5)
    );
    assert_eq!(
        Extension::from_typed(&Celsius(1))
            .unwrap()
            .to_typed::<Celsius>()
            .unwrap(),
        Celsius(1)
    );
    let e = Extension::new(1, vec![]).to_typed::<Celsius>().unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::InvalidExtension { type_id: 1 });
}

#[test]
fn values_through_serde() {
    let bytes = b"\x89\xc0\xc3\x01\xcb\x3f\xb9\x99\x99\x99\x99\x99\x9a\xa1s\xc4\x01\x00\x91\x80\
                  \xd4\x05\x01\xd6\xff\0\0\0\x01\xcf\xff\xff\xff\xff\xff\xff\xff\xff\xd3\x80\0\0\0\0\0\0\0\
                  \xca\x3f\xc0\0\0\xc2\xa0\x90\x81\x01\x02\xd7\xff\0\0\0\x04\0\0\0\x01\xc0";
    let v = decode(bytes).unwrap();
    assert_eq!(from_slice::<Value>(bytes).unwrap(), v);
    assert_eq!(to_vec(&v).unwrap(), encode(&v).unwrap());
    assert_eq!(to_value(&v).unwrap(), v);
    assert_eq!(from_value::<Value>(&v).unwrap(), v);
    // Value inside a user type.
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Envelope {
        id: u8,
        body: Value,
    }
    let env = Envelope {
        id: 1,
        body: v.clone(),
    };
    let bytes = to_vec(&env).unwrap();
    assert_eq!(from_slice::<Envelope>(&bytes).unwrap(), env);
    // timestamps(false) keeps ext -1 raw, as `decode` does.
    let opts = DecodeOptions::new().timestamps(false);
    assert_eq!(
        from_slice_with::<Value>(b"\xd4\xff\x00", &opts).unwrap(),
        Value::Extension(Extension::new(-1, vec![0]))
    );
    // To and from other formats.
    let j: serde_json::Value = serde_json::from_str(r#"{"a":[1,-2,1.5,"x",null,true]}"#).unwrap();
    let mv: Value = serde_json::from_value(j.clone()).unwrap();
    let mut m = Map::new();
    m.push(
        "a".into(),
        Value::from(vec![
            1.into(),
            (-2).into(),
            1.5.into(),
            "x".into(),
            Value::Nil,
            true.into(),
        ]),
    );
    assert_eq!(mv, Value::Map(m));
    assert_eq!(serde_json::to_value(&mv).unwrap(), j);
    // Deeper than the serde guard: an error, not a stack overflow.
    let mut deep = Value::Nil;
    for _ in 0..200 {
        deep = Value::from(vec![deep]);
    }
    assert_eq!(to_vec(&deep).unwrap_err().kind(), EncodeErrorKind::Custom);
    assert!(encode(&deep).is_ok());
}

#[test]
fn concatenated_objects() {
    let mut bytes = to_vec(&1u8).unwrap();
    bytes.extend(to_vec(&"two").unwrap());
    let mut de = Deserializer::from_slice(&bytes);
    assert_eq!(u8::deserialize(&mut de).unwrap(), 1);
    assert_eq!(de.position(), 1);
    assert_eq!(String::deserialize(&mut de).unwrap(), "two");
    assert!(de.end().is_ok());
}

#[test]
fn writer_and_reader() {
    let p = Point { x: 3, y: 4 };
    let mut out = Vec::new();
    utilify_msgpack::to_writer(&mut out, &p).unwrap();
    out.push(0xc0);
    let mut input = &out[..];
    let back: Point = utilify_msgpack::from_reader(&mut input).unwrap();
    assert_eq!(back, p);
    assert_eq!(input, [0xc0]);
    let e = utilify_msgpack::from_reader::<_, Point>(&b""[..]).unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::UnexpectedEnd);
    let limited = DecodeOptions::new().max_message_len(4);
    let e = utilify_msgpack::from_reader_with::<_, Point>(&to_vec(&p).unwrap()[..], &limited)
        .unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit: 4 });
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Nil),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<u64>().prop_map(|b| Value::Float(f64::from_bits(b))),
        ".{0,20}".prop_map(Value::from),
        proptest::collection::vec(any::<u8>(), 0..20)
            .prop_map(|b| Value::String(Str::from_bytes(b))),
        proptest::collection::vec(any::<u8>(), 0..40).prop_map(Value::Binary),
        (
            any::<i8>().prop_filter("not -1", |t| *t != -1),
            proptest::collection::vec(any::<u8>(), 0..20)
        )
            .prop_map(|(t, d)| Value::Extension(Extension::new(t, d))),
        (any::<i64>(), 0u32..=999_999_999)
            .prop_map(|(s, n)| Value::Timestamp(Timestamp::new(s, n).unwrap())),
    ];
    leaf.prop_recursive(5, 100, 10, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..10).prop_map(Value::from),
            proptest::collection::vec((inner.clone(), inner), 0..8)
                .prop_map(|e| Value::Map(Map::from(e))),
        ]
    })
}

proptest! {
    #[test]
    fn value_serde_matches_the_core(v in value()) {
        let raw = EncodeOptions::new().allow_invalid_utf8(true);
        let bytes = raw.encode(&v).unwrap();
        prop_assert_eq!(&to_vec_with(&v, &raw).unwrap(), &bytes);
        prop_assert_eq!(to_vec(&v).is_ok(), encode(&v).is_ok());
        let lenient = DecodeOptions::new().allow_invalid_utf8(true);
        prop_assert_eq!(from_slice_with::<Value>(&bytes, &lenient).unwrap(), v.clone());
        prop_assert_eq!(to_value(&v).unwrap(), v);
    }

    #[test]
    fn derived_round_trip(x in any::<i32>(), y in any::<i32>(), s in ".{0,10}", n in any::<Option<u16>>(), c in 0u8..4) {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct T { p: Point, s: String, n: Option<u16>, shape: Shape, list: Vec<Shape> }
        let shape = match c { 0 => Shape::Empty, 1 => Shape::Circle(c), 2 => Shape::Pair(c, c), _ => Shape::Rect { w: c, h: c } };
        let t = T { p: Point { x, y }, s, n, shape: shape.clone(), list: vec![shape; 2] };
        for opts in [EncodeOptions::SMALLEST, EncodeOptions::COMPACT] {
            let bytes = to_vec_with(&t, &opts).unwrap();
            prop_assert_eq!(&from_slice::<T>(&bytes).unwrap(), &t);
        }
    }

    #[test]
    fn from_slice_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = from_slice::<Value>(&bytes);
        let _ = from_slice::<serde_json::Value>(&bytes);
        let _ = from_slice::<(Point, Shape)>(&bytes);
        let _ = from_slice::<serde::de::IgnoredAny>(&bytes);
        let lenient = DecodeOptions::new().allow_invalid_utf8(true).timestamps(false);
        if let Ok(v) = from_slice_with::<Value>(&bytes, &lenient) {
            prop_assert_eq!(Ok(v), lenient.decode(&bytes));
        }
    }
}
