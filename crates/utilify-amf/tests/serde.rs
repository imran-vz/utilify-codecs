//! serde data format: round trips, mapping, sealed traits, zero copy,
//! transparent references, limits.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};

use common::err;
use serde::{Deserialize, Serialize};
use utilify_amf::amf3::Externalized;
use utilify_amf::{Date, DecodeOptions, EncodeOptions, ErrorKind, TableKind, amf0, amf3};

fn h(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Shape {
    Empty,
    Circle(f64),
    Pair(i32, String),
    Rect { w: u32, h: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Inner {
    id: u64,
    tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    name: String,
    count: i64,
    ratio: f32,
    ok: bool,
    maybe: Option<i8>,
    none: Option<String>,
    inner: Inner,
    inners: Vec<Inner>,
    shapes: Vec<Shape>,
    map: BTreeMap<String, i32>,
    by_number: BTreeMap<u32, bool>,
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
    tuple: (u8, char, ()),
    when: Date,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    skipped: Option<u8>,
}

fn record() -> Record {
    Record {
        name: "AMF".into(),
        count: -(1 << 40),
        ratio: 0.5,
        ok: true,
        maybe: Some(-3),
        none: None,
        inner: Inner {
            id: 1 << 50,
            tags: vec!["a".into(), "b".into(), "a".into()],
        },
        inners: vec![
            Inner {
                id: 2,
                tags: vec![],
            },
            Inner {
                id: 3,
                tags: vec!["c".into()],
            },
        ],
        shapes: vec![
            Shape::Empty,
            Shape::Circle(1.5),
            Shape::Pair(-1, "p".into()),
            Shape::Rect { w: 2, h: 3 },
        ],
        map: [("x".to_string(), 1), ("y".to_string(), 2)].into(),
        by_number: [(7, true), (300_000_000, false)].into(),
        bytes: vec![0, 1, 255],
        tuple: (9, 'é', ()),
        when: Date::from_millis(1_000_000.0),
        skipped: None,
    }
}

#[test]
fn round_trips_in_both_versions() {
    let r = record();
    let bytes = amf3::to_vec(&r).unwrap();
    assert_eq!(amf3::from_slice::<Record>(&bytes).unwrap(), r);
    // The bytes are plain AMF 3.
    let v = amf3::decode(&bytes).unwrap();
    assert_eq!(amf3::from_value::<Record>(&v).unwrap(), r);
    let bytes0 = amf0::to_vec(&r).unwrap();
    assert_eq!(amf0::from_slice::<Record>(&bytes0).unwrap(), r);
    assert!(amf0::decode(&bytes0).is_ok());
    // AMF 0 with the AVM+ switch, and typed objects.
    for opts in [
        EncodeOptions::DEFAULT.avm_plus(true),
        EncodeOptions::DEFAULT.struct_class_names(true),
        EncodeOptions::DEFAULT
            .string_references(false)
            .traits_references(false),
    ] {
        let b = amf0::to_vec_with(&r, &opts).unwrap();
        assert_eq!(amf0::from_slice::<Record>(&b).unwrap(), r, "{opts:?}");
        let b = amf3::to_vec_with(&r, &opts).unwrap();
        assert_eq!(amf3::from_slice::<Record>(&b).unwrap(), r, "{opts:?}");
    }
    // Readers and writers.
    let mut out = Vec::new();
    amf3::to_writer(&mut out, &r).unwrap();
    assert_eq!(out, bytes);
    out.extend_from_slice(&bytes);
    let mut input = out.as_slice();
    assert_eq!(amf3::from_reader::<_, Record>(&mut input).unwrap(), r);
    assert_eq!(amf3::from_reader::<_, Record>(&mut input).unwrap(), r);
    assert_eq!(
        amf0::from_reader::<_, Record>(bytes0.as_slice()).unwrap(),
        r
    );
}

#[test]
fn structs_have_sealed_traits_sent_by_reference() {
    let v = amf3::decode(&amf3::to_vec(&record().inners).unwrap()).unwrap();
    let a = v.as_array().unwrap();
    let (amf3::Value::Object(x), amf3::Value::Object(y)) = (&a.dense[0], &a.dense[1]) else {
        panic!()
    };
    assert!(std::sync::Arc::ptr_eq(&x.traits, &y.traits));
    assert!(!x.traits.dynamic);
    assert_eq!(x.traits.sealed_names.len(), 2);
    // With class names.
    let opts = EncodeOptions::DEFAULT.struct_class_names(true);
    let v = amf3::decode(&amf3::to_vec_with(&record().inner, &opts).unwrap()).unwrap();
    assert_eq!(&*v.as_object().unwrap().traits.class_name, "Inner");
    let v = amf0::decode(&amf0::to_vec_with(&record().inner, &opts).unwrap()).unwrap();
    assert_eq!(v.as_object().unwrap().class_name.as_deref(), Some("Inner"));
}

#[test]
fn skipped_fields_change_the_traits() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct S {
        #[serde(skip_serializing_if = "Option::is_none", default)]
        a: Option<u8>,
        b: u8,
    }
    let list = vec![
        S { a: None, b: 1 },
        S { a: Some(2), b: 3 },
        S { a: None, b: 4 },
    ];
    let bytes = amf3::to_vec(&list).unwrap();
    assert_eq!(amf3::from_slice::<Vec<S>>(&bytes).unwrap(), list);
}

#[test]
fn the_public_serializer_seals_unprobed_structs_too() {
    let r = record();
    let mut ser = amf3::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
    r.serialize(&mut ser).unwrap();
    let bytes = ser.into_inner();
    assert_eq!(amf3::from_slice::<Record>(&bytes).unwrap(), r);
    let v = amf3::decode(&bytes).unwrap();
    assert!(!v.as_object().unwrap().traits.dynamic);
    assert_eq!(v, amf3::decode(&amf3::to_vec(&r).unwrap()).unwrap());
    let mut ser = amf0::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
    r.serialize(&mut ser).unwrap();
    assert_eq!(amf0::from_slice::<Record>(&ser.into_inner()).unwrap(), r);
}

#[test]
fn inconsistent_serialize_is_an_error() {
    struct Flaky(Cell<bool>);
    impl Serialize for Flaky {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let first = !self.0.replace(true);
            let mut st = s.serialize_struct("Flaky", 1)?;
            st.serialize_field(if first { "a" } else { "b" }, &1)?;
            st.end()
        }
    }
    let e = amf3::to_vec(&[Flaky(Cell::new(false))]).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Message(_)), "{e:?}");
}

#[test]
fn unknown_lengths_are_buffered() {
    struct Odd;
    impl Serialize for Odd {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(
                (0..10)
                    .filter(|i| i % 2 == 1)
                    .map(|i| format!("s{}", i % 3)),
            )
        }
    }
    struct OddMap;
    impl Serialize for OddMap {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_map((0..4).filter(|i| i % 2 == 1).map(|i| (i, "v")))
        }
    }
    let expected = vec!["s1", "s0", "s2", "s1", "s0"];
    assert_eq!(
        amf3::from_slice::<Vec<String>>(&amf3::to_vec(&Odd).unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        amf0::from_slice::<Vec<String>>(&amf0::to_vec(&Odd).unwrap()).unwrap(),
        expected
    );
    let m: HashMap<u8, String> = amf0::from_slice(&amf0::to_vec(&OddMap).unwrap()).unwrap();
    assert_eq!(m, [(1, "v".to_string()), (3, "v".to_string())].into());
}

#[test]
fn borrows_strings_and_bytes_through_references() {
    #[derive(Deserialize)]
    struct Borrowed<'a> {
        #[serde(borrow)]
        names: Vec<&'a str>,
        #[serde(borrow)]
        bytes: &'a [u8],
        #[serde(borrow)]
        cow: Cow<'a, str>,
    }
    let v = amf3::Value::Object(amf3::Object::anonymous(vec![
        (
            "names".into(),
            amf3::Value::from(vec![amf3::Value::from("long name"); 3]),
        ),
        ("bytes".into(), amf3::Value::ByteArray(b"raw".to_vec())),
        ("cow".into(), amf3::Value::from("long name")),
    ]));
    let bytes = amf3::encode(&v).unwrap();
    let b: Borrowed = amf3::from_slice(&bytes).unwrap();
    assert_eq!(b.names, ["long name"; 3]);
    assert_eq!(b.bytes, b"raw");
    assert!(matches!(b.cow, Cow::Borrowed("long name")));
    // Every name is the same slice of the input.
    assert!(b.names.iter().all(|n| std::ptr::eq(*n, b.names[0])));
}

#[test]
fn object_references_are_transparent() {
    // AMF 3: [{x: 1}, ref 1, ref 1].
    let bytes = h("09 07 01 0A 0B 01 03 78 04 01 01 0A 02 0A 02");
    #[derive(Deserialize, Debug, PartialEq)]
    struct P {
        x: i32,
    }
    assert_eq!(
        amf3::from_slice::<Vec<P>>(&bytes).unwrap(),
        [P { x: 1 }, P { x: 1 }, P { x: 1 }]
    );
    // AMF 0: [{x: 1}, ref 1].
    let bytes0 = h("0A 00000002 03 0001 78 00 3FF0000000000000 000009 07 0001");
    assert_eq!(
        amf0::from_slice::<Vec<P>>(&bytes0).unwrap(),
        [P { x: 1 }, P { x: 1 }]
    );
    // Budgets: each expansion costs.
    let tight = DecodeOptions::STRICT.max_expanded_values(3);
    assert_eq!(
        amf3::from_slice_with::<Vec<P>>(&bytes, &tight)
            .unwrap_err()
            .kind(),
        &ErrorKind::ExpansionLimitExceeded { limit: 3 }
    );
    assert!(
        amf3::from_slice_with::<Vec<P>>(&bytes, &DecodeOptions::STRICT.max_expanded_values(4))
            .is_ok()
    );
}

#[test]
fn cycles_and_bad_references() {
    // An array holding a reference to itself.
    let e = amf3::from_slice::<serde_json::Value>(&h("09 03 01 09 00")).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::CyclicReference {
            table: TableKind::Amf3Object,
            index: 0
        }
    );
    let e = amf0::from_slice::<serde_json::Value>(&h("0A 00000001 07 0000")).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::CyclicReference { .. }));
    // Same checks as the value decoder.
    assert_eq!(
        amf3::from_slice::<serde::de::IgnoredAny>(&h("09 05 01 0C 03 61 08 02")).map(|_| ()),
        Err(err(
            ErrorKind::ReferenceTypeMismatch {
                marker: 0x08,
                target_marker: 0x0C,
                index: 1
            },
            7
        ))
    );
    assert_eq!(
        amf3::from_slice::<String>(&h("06 00")),
        Err(err(
            ErrorKind::InvalidReference {
                table: TableKind::Amf3String,
                index: 0
            },
            1
        ))
    );
}

#[test]
fn exponential_references_hit_the_budget() {
    // [[], [a1, a1], [a2, a2], ...]: level i + 1 holds two references to
    // level i, so the last level expands to 2^40 values.
    let levels = 40u8;
    let mut input = vec![0x09, ((levels + 1) << 1) | 1, 0x01];
    input.extend_from_slice(&[0x09, 0x01, 0x01]); // object 1: []
    for i in 0..levels {
        let r = (i + 1) << 1;
        input.extend_from_slice(&[0x09, 0x05, 0x01, 0x09, r, 0x09, r]);
    }
    let e = amf3::from_slice::<serde_json::Value>(&input).unwrap_err();
    assert!(
        matches!(e.kind(), ErrorKind::ExpansionLimitExceeded { .. }),
        "{e:?}"
    );
    // String references are charged too.
    let s = "x".repeat(1000);
    let list = amf3::Value::from(vec![amf3::Value::from(s.as_str()); 2000]);
    let bytes = amf3::encode(&list).unwrap();
    let opts = DecodeOptions::STRICT.max_expanded_bytes(100_000);
    let e = amf3::from_slice_with::<Vec<String>>(&bytes, &opts).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::StringExpansionLimitExceeded { limit: 100_000 }
    );
}

#[test]
fn dates_and_externalized() {
    let d = Date::from_millis(86_400_000.0);
    let b3 = amf3::to_vec(&d).unwrap();
    assert_eq!(b3, h("08 01 4194997000000000"));
    assert_eq!(amf3::from_slice::<Date>(&b3).unwrap(), d);
    let b0 = amf0::to_vec(&d).unwrap();
    assert_eq!(amf0::decode(&b0).unwrap(), amf0::Value::Date(d));
    assert_eq!(amf0::from_slice::<Date>(&b0).unwrap(), d);
    // Other formats see milliseconds.
    assert_eq!(serde_json::to_string(&d).unwrap(), "86400000.0");

    let e = Externalized {
        class_name: "flex.messaging.io.ArrayCollection".to_string(),
        body: vec!["a".to_string()],
    };
    let bytes = amf3::to_vec(&e).unwrap();
    let v = amf3::decode_with(&bytes, &DecodeOptions::FLEX).unwrap();
    assert!(v.as_object().unwrap().traits.externalizable);
    assert_eq!(
        amf3::from_slice_with::<Externalized<Vec<String>>>(&bytes, &DecodeOptions::FLEX).unwrap(),
        e
    );
    // Without the class registered, decoding fails.
    assert!(matches!(
        amf3::from_slice::<Vec<String>>(&bytes).unwrap_err().kind(),
        ErrorKind::Externalizable { .. }
    ));
    // AMF 0 switches to AMF 3 for it.
    let b0 = amf0::to_vec(&vec![e.clone(), e.clone()]).unwrap();
    assert_eq!(b0[5], 0x11);
    assert_eq!(
        amf0::from_slice_with::<Vec<Externalized<Vec<String>>>>(&b0, &DecodeOptions::FLEX).unwrap(),
        [e.clone(), e]
    );
}

#[test]
fn numbers_convert_exactly() {
    // AMF 0 numbers are doubles: integers must be exact.
    assert!(amf0::to_vec(&(1u64 << 53)).is_ok());
    assert!(matches!(
        amf0::to_vec(&u64::MAX).unwrap_err().kind(),
        ErrorKind::Unencodable { .. }
    ));
    assert!(matches!(
        amf3::to_vec(&((1i64 << 53) + 1)).unwrap_err().kind(),
        ErrorKind::Unencodable { .. }
    ));
    // AMF 3 integers in range, doubles outside.
    assert_eq!(amf3::to_vec(&-1i32).unwrap(), h("04 FFFFFFFF"));
    assert_eq!(
        amf3::decode(&amf3::to_vec(&(1u32 << 28)).unwrap()).unwrap(),
        amf3::Value::Double(268_435_456.0)
    );
    // Doubles read into integers when integral and in range.
    assert_eq!(
        amf3::from_slice::<u8>(&amf3::to_vec(&255.0).unwrap()).unwrap(),
        255
    );
    assert!(amf3::from_slice::<u8>(&amf3::to_vec(&256.0).unwrap()).is_err());
    assert!(amf0::from_slice::<i32>(&amf0::to_vec(&1.5).unwrap()).is_err());
    assert_eq!(
        amf0::from_slice::<i64>(&amf0::to_vec(&-7).unwrap()).unwrap(),
        -7
    );
}

#[test]
fn values_through_serde_json() {
    let v = amf3::decode(&h("09 07 01 0A 0B 01 03 78 04 01 01 0A 02 0C 05 0102")).unwrap();
    assert_eq!(
        serde_json::to_value(&v).unwrap(),
        serde_json::json!([{"x": 1}, {"x": 1}, [1, 2]])
    );
    let j = serde_json::json!({"a": [1, 2.5, "s", null, true]});
    let a3: amf3::Value = serde_json::from_value(j.clone()).unwrap();
    assert_eq!(serde_json::to_value(&a3).unwrap(), j);
    let a0: amf0::Value = serde_json::from_value(j).unwrap();
    assert_eq!(a0.as_object().unwrap().properties[0].0, "a");
    // AMF values deserialise from AMF too (the serde view).
    let back: amf3::Value = amf3::from_slice(&amf3::encode(&a3).unwrap()).unwrap();
    assert_eq!(back, a3);
}

#[test]
fn trailing_bytes_and_unread_elements() {
    let mut bytes = amf3::to_vec(&1).unwrap();
    bytes.push(0x01);
    assert_eq!(
        amf3::from_slice::<i32>(&bytes).unwrap_err().kind(),
        &ErrorKind::TrailingBytes
    );
    // A 2-tuple from a 3-element array.
    let three = amf3::to_vec(&[1, 2, 3]).unwrap();
    assert!(amf3::from_slice::<(i32, i32)>(&three).is_err());
    assert!(amf0::from_slice::<(i32, i32)>(&amf0::to_vec(&[1, 2, 3]).unwrap()).is_err());
}

#[derive(Serialize, Deserialize)]
struct Nest(Vec<Nest>);

fn nest(depth: usize) -> Nest {
    let mut n = Nest(vec![]);
    for _ in 1..depth {
        n = Nest(vec![n]);
    }
    n
}

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn serde_depth_limit_on_a_small_stack() {
    on_small_stack(|| {
        let limit = utilify_amf::DEFAULT_SERDE_MAX_DEPTH;
        for depth in [limit, limit + 1] {
            let n = nest(depth);
            let r3 = amf3::to_vec(&n);
            let r0 = amf0::to_vec(&n);
            if depth > limit {
                assert!(matches!(
                    r3.unwrap_err().kind(),
                    ErrorKind::DepthLimitExceeded { .. }
                ));
                assert!(r0.is_err());
                std::mem::forget(n);
                continue;
            }
            let (b3, b0) = (r3.unwrap(), r0.unwrap());
            assert!(amf3::from_slice::<Nest>(&b3).is_ok());
            assert!(amf0::from_slice::<Nest>(&b0).is_ok());
            assert!(amf3::from_slice::<serde_json::Value>(&b3).is_ok());
            let v = amf3::decode(&b3).unwrap();
            assert!(serde_json::to_vec(&v).is_ok());
            std::mem::forget(n);
        }
        // Deeper input is rejected, not recursed into.
        let mut deep = [0x09, 0x03, 0x01].repeat(100_000);
        deep.push(0x01);
        let e = amf3::from_slice::<serde_json::Value>(&deep).unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. }));
        let mut deep0 = [0x0A, 0, 0, 0, 1].repeat(100_000);
        deep0.push(0x05);
        assert!(amf0::from_slice::<serde_json::Value>(&deep0).is_err());
        let v = amf3::decode_with(&deep, &DecodeOptions::STRICT.max_depth(usize::MAX)).unwrap();
        assert!(serde_json::to_vec(&v).is_err());
    });
}

mod props {
    use std::collections::BTreeMap;

    use proptest::prelude::*;
    use serde_bytes::ByteBuf;
    use utilify_amf::{DecodeOptions, amf0, amf3};

    type Row = (
        String,
        i32,
        Option<f64>,
        ByteBuf,
        BTreeMap<String, bool>,
        Vec<super::Shape>,
    );

    fn shape() -> impl Strategy<Value = super::Shape> {
        prop_oneof![
            Just(super::Shape::Empty),
            (-1e9f64..1e9).prop_map(super::Shape::Circle),
            (any::<i32>(), "[a-c]{0,4}").prop_map(|(a, b)| super::Shape::Pair(a, b)),
            (any::<u32>(), any::<u32>()).prop_map(|(w, h)| super::Shape::Rect { w, h }),
        ]
    }

    fn row() -> impl Strategy<Value = Row> {
        (
            any::<String>(),
            any::<i32>(),
            proptest::option::of(-1e300f64..1e300),
            proptest::collection::vec(any::<u8>(), 0..8).prop_map(ByteBuf::from),
            proptest::collection::btree_map("[a-z]{1,3}", any::<bool>(), 0..4),
            proptest::collection::vec(shape(), 0..3),
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn rows_round_trip(rows in proptest::collection::vec(row(), 0..6)) {
            let b3 = amf3::to_vec(&rows).unwrap();
            prop_assert_eq!(&amf3::from_slice::<Vec<Row>>(&b3).unwrap(), &rows);
            prop_assert!(amf3::decode(&b3).is_ok());
            let b0 = amf0::to_vec(&rows).unwrap();
            prop_assert_eq!(&amf0::from_slice::<Vec<Row>>(&b0).unwrap(), &rows);
        }

        #[test]
        fn garbage_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
            let opts = DecodeOptions::FLEX.lossy_utf8(true).serde_max_depth(16);
            if amf3::from_slice_with::<serde::de::IgnoredAny>(&bytes, &opts).is_ok() {
                prop_assert!(amf3::decode_with(&bytes, &opts).is_ok());
            }
            if amf0::from_slice_with::<serde::de::IgnoredAny>(&bytes, &opts).is_ok() {
                prop_assert!(amf0::decode_with(&bytes, &opts).is_ok());
            }
            let _ = amf3::from_slice_with::<serde_json::Value>(&bytes, &opts);
            let _ = amf0::from_slice_with::<amf0::Value>(&bytes, &opts);
        }

        #[test]
        fn decoded_values_deserialize(v in super::common::strategies::amf3_value()) {
            // Whatever encodes deserialises as IgnoredAny unless it has a
            // cycle (which the Value model allows).
            if let Ok(bytes) = amf3::encode(&v) {
                match amf3::from_slice_with::<serde::de::IgnoredAny>(&bytes, &DecodeOptions::FLEX) {
                    Ok(_) => {}
                    Err(e) => prop_assert!(matches!(e.kind(), utilify_amf::ErrorKind::CyclicReference { .. }), "{e:?}"),
                }
            }
        }
    }
}
