//! RFC 8746 typed arrays, the tag registry, `Value` hashing and the
//! diagnostic notation round trip.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::HashSet;

use proptest::prelude::*;
use utilify_cbor::tag::TypedArray;
use utilify_cbor::{DecodeOptions, ErrorKind, TagRegistry, Value, decode, diag, encode};

fn d(text: &str) -> Vec<u8> {
    encode(&diag::parse(text).unwrap())
}

#[test]
fn typed_arrays() {
    // RFC 8746 §2.1: element sizes.
    for (tag, size, float, signed, le) in [
        (64, 1, false, false, false),
        (65, 2, false, false, false),
        (67, 8, false, false, false),
        (68, 1, false, false, false),
        (69, 2, false, false, true),
        (72, 1, false, true, false),
        (75, 8, false, true, false),
        (79, 8, false, true, true),
        (80, 2, true, false, false),
        (83, 16, true, false, false),
        (85, 4, true, false, true),
        (87, 16, true, false, true),
    ] {
        let t = TypedArray::from_tag(tag).unwrap();
        assert_eq!(
            (
                t.element_size(),
                t.is_float(),
                t.is_signed(),
                t.is_little_endian()
            ),
            (size, float, signed, le),
            "{tag}"
        );
    }
    assert!(TypedArray::from_tag(68).unwrap().is_clamped());
    for n in [63, 76, 88] {
        assert!(TypedArray::from_tag(n).is_none());
    }
    // Validity: byte strings whose length is a multiple of the size.
    for ok in [
        "64(h'0102')",
        "65(h'0102')",
        "86(h'')",
        "70((_ h'0102', h'0304'))",
        "76(1)",
    ] {
        assert!(decode(&d(ok)).is_ok(), "{ok}");
    }
    for bad in ["65(h'01')", "66(h'010203')", "87(h'00')", "64([1])"] {
        let e = decode(&d(bad)).unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::InvalidTagContent { .. }),
            "{bad}"
        );
        assert!(DecodeOptions::LENIENT.decode(&d(bad)).is_ok());
    }
    // Multi-dimensional and homogeneous arrays (§3).
    for ok in [
        "40([[2, 3], [1, 2, 3, 4, 5, 6]])",
        "40([[2, 3], 65(h'000100020003000400050006')])",
        "1040([[3, 2], [1, 2, 3, 4, 5, 6]])",
        "40([[], [7]])",
        "40([[2], 41([1, 2])])",
        "41([1, 2])",
    ] {
        assert!(decode(&d(ok)).is_ok(), "{ok}");
    }
    for bad in [
        "40([[2, 3], [1, 2]])",
        "40([[2, -1], [1]])",
        "40([[2, 3]])",
        "40([2, [1, 2]])",
        "40([[1], 1])",
        "41(h'00')",
    ] {
        let e = decode(&d(bad)).unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::InvalidTagContent { .. }),
            "{bad}"
        );
    }
}

#[test]
fn registry_and_closures() {
    let reg = TagRegistry::new()
        .with(1000, |v: &Value| v.as_text().map(drop).ok_or("text"))
        .with(1001, |_: &Value| Err("never"));
    assert_eq!(reg.tags().collect::<Vec<_>>(), [1000, 1001]);
    assert!(reg.contains(1000) && !reg.contains(1));
    let opts = DecodeOptions::LENIENT.tag_validator(reg);
    assert!(opts.decode(&d("1000(\"a\")")).is_ok());
    assert!(opts.decode(&d("1000(1)")).is_err());
    let e = opts.decode(&d("[1, 1001(1)]")).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (
            &ErrorKind::InvalidTagContent {
                tag: 1001,
                reason: "never"
            },
            Some(2)
        )
    );
    // Options with a validator stay Clone + Send + Sync.
    fn assert_traits<T: Clone + Send + Sync>(_: &T) {}
    assert_traits(&opts);
}

#[test]
fn value_hash_agrees_with_eq() {
    let items = [
        "1",
        "[1]",
        "[_ 1]",
        "1.0",
        "-0.0",
        "0.0",
        "h''",
        "''_",
        "{1: 2}",
        "{_ 1: 2}",
        "1(1)",
        "simple(1)",
    ];
    let set: HashSet<Value> = items.iter().map(|t| diag::parse(t).unwrap()).collect();
    assert_eq!(set.len(), items.len());
    for t in items {
        assert!(set.contains(&diag::parse(t).unwrap()));
    }
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        any::<u64>().prop_map(Value::Unsigned),
        any::<u64>().prop_map(Value::Negative),
        any::<i128>().prop_map(Value::from),
        proptest::collection::vec(any::<u8>(), 0..8).prop_map(Value::Bytes),
        proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..3), 0..3)
            .prop_map(Value::IndefiniteBytes),
        any::<String>().prop_map(Value::Text),
        proptest::collection::vec(".{0,3}", 0..3).prop_map(Value::IndefiniteText),
        any::<bool>().prop_map(Value::Bool),
        Just(Value::Null),
        Just(Value::Undefined),
        any::<u8>().prop_filter_map("assigned", |n| utilify_cbor::Simple::new(n)
            .map(Value::Simple)),
        any::<f64>()
            .prop_filter("not NaN", |f| !f.is_nan())
            .prop_map(Value::Float),
    ];
    leaf.prop_recursive(4, 32, 5, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
            proptest::collection::vec(inner.clone(), 0..4)
                .prop_map(|v| Value::IndefiniteArray(v.into())),
            proptest::collection::vec((inner.clone(), inner.clone()), 0..4)
                .prop_map(|v| Value::Map(v.into())),
            proptest::collection::vec((inner.clone(), inner.clone()), 0..3)
                .prop_map(|v| Value::IndefiniteMap(v.into())),
            (any::<u64>(), inner)
                .prop_map(|(n, v)| Value::Tag(utilify_cbor::TaggedValue::new(n, v))),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    /// Printing then parsing gives the value back (bignums the parser
    /// produces are in preferred form, so compare encodings).
    #[test]
    fn diagnostic_round_trip(v in value()) {
        let text = v.to_string();
        let back = diag::parse(&text).unwrap();
        prop_assert_eq!(encode(&back), encode(&v), "{}", text);
    }

    #[test]
    fn parser_never_panics(s in "\\PC{0,40}") {
        let _ = diag::parse(&s);
    }

    #[test]
    fn hash_is_consistent(a in value(), b in value()) {
        use std::hash::{BuildHasher, RandomState};
        let s = RandomState::new();
        if a == b {
            prop_assert_eq!(s.hash_one(&a), s.hash_one(&b));
        }
        prop_assert_eq!(s.hash_one(&a), s.hash_one(a.clone()));
    }
}
