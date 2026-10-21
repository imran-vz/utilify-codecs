//! The serde data format: round trips, exact bytes, borrowing, bignums,
//! tags, `Value` exactness, validity, limits.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use utilify_cbor::{
    DEFAULT_MAX_DEPTH, DecodeOptions, Deserializer, EncodeOptions, ErrorKind, SERDE_MAX_DEPTH,
    Tagged, Value, decode, encode, from_slice, from_slice_with, from_value, to_value, to_vec,
    to_vec_with,
};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
enum Shape {
    Unit,
    Circle(f64),
    Rect(u32, u32),
    Named { w: i64, h: i64 },
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Record {
    id: u64,
    name: String,
    tags: Vec<String>,
    score: Option<f32>,
    #[serde(with = "serde_bytes")]
    blob: Vec<u8>,
    shapes: Vec<Shape>,
    map: BTreeMap<i32, bool>,
    big: i128,
    ubig: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<u8>,
}

fn record() -> Record {
    Record {
        id: 1 << 40,
        name: "zoë".into(),
        tags: vec!["a".into(), String::new()],
        score: Some(1.5),
        blob: vec![0, 255],
        shapes: vec![
            Shape::Unit,
            Shape::Circle(0.1),
            Shape::Rect(3, 4),
            Shape::Named { w: -1, h: 2 },
        ],
        map: [(-5, true), (7, false)].into(),
        big: -(1 << 100),
        ubig: u128::MAX,
        skipped: None,
    }
}

#[test]
fn derive_round_trip() {
    let r = record();
    let bytes = to_vec(&r).unwrap();
    // Strictly valid, and in preferred serialization.
    let v = DecodeOptions::STRICT
        .require(utilify_cbor::Conformance::Preferred)
        .decode(&bytes)
        .unwrap();
    assert_eq!(encode(&v), bytes);
    assert_eq!(from_slice::<Record>(&bytes).unwrap(), r);
    // Through Value, and through the reader.
    assert_eq!(from_value::<Record>(to_value(&r).unwrap()).unwrap(), r);
    #[cfg(feature = "std")]
    {
        assert_eq!(
            utilify_cbor::from_reader::<Record, _>(&bytes[..]).unwrap(),
            r
        );
        let mut w = Vec::new();
        utilify_cbor::to_writer(&mut w, &r).unwrap();
        assert_eq!(w, bytes);
    }
}

#[test]
fn exact_bytes() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (to_vec(&0u8).unwrap(), "00"),
        (to_vec(&-1i64).unwrap(), "20"),
        (to_vec(&u64::MAX).unwrap(), "1bffffffffffffffff"),
        (
            to_vec(&(u64::MAX as u128 + 1)).unwrap(),
            "c249010000000000000000",
        ),
        (
            to_vec(&(-(u64::MAX as i128) - 1)).unwrap(),
            "3bffffffffffffffff",
        ),
        (
            to_vec(&(-(u64::MAX as i128) - 2)).unwrap(),
            "c349010000000000000000",
        ),
        (to_vec(&1.5f64).unwrap(), "f93e00"),
        (to_vec(&100000.0f32).unwrap(), "fa47c35000"),
        (to_vec(&1.1f64).unwrap(), "fb3ff199999999999a"),
        (to_vec(&f64::NAN).unwrap(), "f97e00"),
        (to_vec(&'x').unwrap(), "6178"),
        (to_vec(&()).unwrap(), "f6"),
        (to_vec(&None::<u8>).unwrap(), "f6"),
        (to_vec(&Some(true)).unwrap(), "f5"),
        (to_vec(&serde_bytes::Bytes::new(b"ab")).unwrap(), "426162"),
        (to_vec(&vec![1u8, 2]).unwrap(), "820102"),
        (to_vec(&(1, "a")).unwrap(), "820161 61"),
        (to_vec(&Shape::Unit).unwrap(), "64556e6974"),
        (
            to_vec(&Shape::Circle(1.0)).unwrap(),
            "a166436972636c65f93c00",
        ),
        (to_vec(&Shape::Rect(1, 2)).unwrap(), "a164526563748201 02"),
        (
            to_vec(&Shape::Named { w: 1, h: 2 }).unwrap(),
            "a1654e616d6564a2617701616802",
        ),
        (to_vec(&Tagged::new(32, "x")).unwrap(), "d8206178"),
        (
            to_vec(&Tagged::new(55799, Tagged::new(1, 0))).unwrap(),
            "d9d9f7c100",
        ),
    ];
    for (got, want) in cases {
        assert_eq!(got, hex(want), "{want}");
    }
}

#[test]
fn unknown_lengths_are_indefinite() {
    struct Unsized;
    impl Serialize for Unsized {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeMap;
            let mut m = s.serialize_map(None)?;
            m.serialize_key("a")?;
            m.serialize_value(&WithSeq)?;
            m.end()
        }
    }
    struct WithSeq;
    impl Serialize for WithSeq {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;
            let mut q = s.serialize_seq(None)?;
            q.serialize_element(&1)?;
            q.end()
        }
    }
    assert_eq!(to_vec(&Unsized).unwrap(), hex("bf 6161 9f01ff ff"));
    // Definite lengths and sorted keys on request.
    assert_eq!(
        to_vec_with(&Unsized, &EncodeOptions::DETERMINISTIC).unwrap(),
        hex("a1 6161 8101")
    );
}

#[test]
fn announced_lengths_are_checked() {
    struct Liar;
    impl Serialize for Liar {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;
            let mut q = s.serialize_seq(Some(2))?;
            q.serialize_element(&1)?;
            q.end()
        }
    }
    let e = to_vec(&Liar).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Unsupported { .. }), "{e}");
}

#[test]
fn deterministic_maps() {
    let m: HashMap<String, u8> = [("bb".into(), 1), ("a".into(), 2), ("c".into(), 3)].into();
    let det = to_vec_with(&m, &EncodeOptions::DETERMINISTIC).unwrap();
    assert_eq!(det, hex("a3 6161 02 6163 03 626262 01"));
    DecodeOptions::DETERMINISTIC.decode(&det).unwrap();
    let lf = to_vec_with(&m, &EncodeOptions::LENGTH_FIRST_DETERMINISTIC).unwrap();
    assert_eq!(lf, hex("a3 6161 02 6163 03 626262 01"));
    let sd = to_vec_with(&1u8, &EncodeOptions::PREFERRED.self_described(true)).unwrap();
    assert_eq!(sd, hex("d9d9f7 01"));
}

#[test]
fn borrowed_strings_and_bytes() {
    #[derive(Deserialize)]
    struct B<'a> {
        #[serde(borrow)]
        s: &'a str,
        #[serde(borrow, with = "serde_bytes")]
        b: &'a [u8],
    }
    let bytes = hex("a2 6173 6268 69 6162 42 0102");
    let v: B<'_> = from_slice(&bytes).unwrap();
    assert_eq!(v.s, "hi");
    assert_eq!(v.b, [1, 2]);
    // The str points into the input.
    let start = bytes.as_ptr() as usize;
    let p = v.s.as_ptr() as usize;
    assert!(p >= start && p < start + bytes.len());
    // Indefinite-length strings cannot be borrowed, but can be owned.
    let chunked = hex("7f 6168 6169 ff");
    assert!(from_slice::<&str>(&chunked).is_err());
    assert_eq!(from_slice::<String>(&chunked).unwrap(), "hi");
    assert_eq!(
        from_slice::<serde_bytes::ByteBuf>(&hex("5f 4101 4102 ff")).unwrap(),
        serde_bytes::ByteBuf::from(vec![1, 2])
    );
}

#[test]
fn tags_are_transparent_except_bignums() {
    assert_eq!(from_slice::<String>(&hex("d903e8 6161")).unwrap(), "a");
    assert_eq!(from_slice::<u64>(&hex("d9d9f7 c1 01")).unwrap(), 1);
    // Bignums as integers.
    assert_eq!(from_slice::<u64>(&hex("c2 42 0100")).unwrap(), 256);
    assert_eq!(from_slice::<i64>(&hex("c3 41 00")).unwrap(), -1);
    assert_eq!(
        from_slice::<u128>(&hex("c2 49 010000000000000000")).unwrap(),
        1u128 << 64
    );
    assert_eq!(
        from_slice::<i128>(&hex("c3 49 010000000000000000")).unwrap(),
        -(1i128 << 64) - 1
    );
    assert_eq!(
        from_slice::<i128>(&hex("3bffffffffffffffff")).unwrap(),
        -(1i128 << 64)
    );
    assert!(from_slice::<u8>(&hex("c2 42 0100")).is_err());
    // Tagged keeps the tag; an untagged item is an error.
    let t: Tagged<String> = from_slice(&hex("d903e8 6161")).unwrap();
    assert_eq!(t, Tagged::new(1000, "a".to_string()));
    assert!(from_slice::<Tagged<u8>>(&hex("01")).is_err());
    let nested: Tagged<Tagged<u8>> = from_slice(&hex("d9d9f7 c1 01")).unwrap();
    assert_eq!(nested, Tagged::new(55799, Tagged::new(1, 1)));
}

#[test]
fn tagged_in_other_formats() {
    let t = Tagged::new(1, 1363896240u64);
    let j = serde_json::to_string(&t).unwrap();
    assert_eq!(j, "[1,1363896240]");
    assert_eq!(serde_json::from_str::<Tagged<u64>>(&j).unwrap(), t);
}

#[test]
fn value_is_exact_through_serde() {
    for h in [
        "9f 01 7f 6161 ff 5f ff ff",
        "bf 6161 f7 ff",
        "c1 fa47c35000",
        "f0",
        "f8 ff",
        "c2 49 010000000000000000",
        "a2 01 02 81 00 03",
        "f9 7e01",
        "d9d9f7 a0",
    ] {
        let b = hex(h);
        let v: Value = from_slice(&b).unwrap();
        assert_eq!(v, decode(&b).unwrap(), "{h}");
        // Inside other structures too.
        let wrapped = [vec![0x82, 0x01], b.clone()].concat();
        let (n, inner): (u8, Value) = from_slice(&wrapped).unwrap();
        assert_eq!((n, inner), (1, decode(&b).unwrap()), "{h}");
    }
    // Serialize gives the same item.
    for h in [
        "9f 01 bf 6161 f7 ff ff",
        "c1 fa47c35000",
        "f0",
        "f8 ff",
        "c3 49 010000000000000000",
        "3bffffffffffffffff",
        "a2 01 02 81 00 03",
    ] {
        let v = decode(&hex(h)).unwrap();
        assert_eq!(to_vec(&v).unwrap(), hex(h), "{h}");
    }
    // Bignums are written in preferred serialization, as `encode` does.
    for (h, want) in [
        ("c2 41 01", "01"),
        ("c3 42 0001", "21"),
        ("c2 4a 00 010000000000000000", "c2 49 010000000000000000"),
        (
            "c3 51 00 01000000000000000000000000000000",
            "c3 50 01000000000000000000000000000000",
        ),
        ("c2 5f 41 01 ff", "01"),
    ] {
        let v = DecodeOptions::LENIENT.decode(&hex(h)).unwrap();
        assert_eq!(encode(&v), hex(want), "{h}");
        assert_eq!(to_vec(&v).unwrap(), hex(want), "{h}");
        assert_eq!(
            to_vec_with(&v, &EncodeOptions::PREFERRED).unwrap(),
            hex(want),
            "{h}"
        );
    }
    // Text chunks are kept (through a reserved newtype name); other formats
    // get the joined string (§3.2.3). Byte chunks are joined everywhere
    // (serde passes contiguous bytes only).
    for h in ["7f 6161 6162 ff", "7f ff"] {
        let v = decode(&hex(h)).unwrap();
        assert_eq!(to_vec(&v).unwrap(), hex(h), "{h}");
    }
    let v = decode(&hex("5f 4101 40 ff")).unwrap();
    assert_eq!(to_vec(&v).unwrap(), hex("41 01"));
    let v = decode(&hex("7f 6161 6162 ff")).unwrap();
    assert_eq!(serde_json::to_string(&v).unwrap(), r#""ab""#);
}

#[test]
fn value_in_other_formats() {
    let v = decode(&hex(
        "a3 6161 c1 01 6162 f7 6163 83 f4 41ff 3bffffffffffffffff",
    ))
    .unwrap();
    let j = serde_json::to_string(&v).unwrap();
    assert_eq!(
        j,
        r#"{"a":[1,1],"b":null,"c":[false,[255],-18446744073709551616]}"#
    );
    // Without serde_json's `arbitrary_precision` feature, numbers arrive
    // as numbers; with it, as serde_json's own map form (documented).
    let back: Value = serde_json::from_str(r#"{"a":[1,-2.5,null,"x"]}"#).unwrap();
    let text = back.to_string();
    assert!(
        text == r#"{"a": [1, -2.5, null, "x"]}"# || text.contains("$serde_json::private::Number"),
        "{text}"
    );
    // A map with that key is an ordinary map here.
    let m: Value = serde_json::from_str(r#"{"$serde_json::private::Number":"123"}"#).unwrap();
    assert!(m.as_map().is_some(), "{m}");
}

#[test]
fn validity_follows_the_options() {
    // Duplicate keys are invalid by default (RFC 8949 §5.3.1).
    let dup = hex("a2 6161 01 6161 02");
    let e = from_slice::<HashMap<String, u8>>(&dup).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (&ErrorKind::DuplicateMapKey, Some(4))
    );
    let m: HashMap<String, u8> = from_slice_with(&dup, &DecodeOptions::LENIENT).unwrap();
    assert_eq!(m["a"], 2);
    // Tag content.
    let e = from_slice::<u64>(&hex("c1 6161")).unwrap_err();
    assert!(matches!(
        e.kind(),
        ErrorKind::InvalidTagContent { tag: 1, .. }
    ));
    // Invalid UTF-8, even when validation is off.
    let e = from_slice_with::<String>(&hex("62 c3 28"), &DecodeOptions::LENIENT).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::InvalidUtf8, Some(0)));
    let e = from_slice_with::<Value>(&hex("81 62 c3 28"), &DecodeOptions::LENIENT).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::InvalidUtf8, Some(1)));
    // Well-formedness and trailing data.
    let e = from_slice::<Vec<u8>>(&hex("83 01 02")).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::UnexpectedEof);
    let e = from_slice::<u8>(&hex("01 02")).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::TrailingData, Some(1)));
    let e = from_slice_with::<Vec<u8>>(&hex("9f 01 1c ff"), &DecodeOptions::LENIENT).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (&ErrorKind::ReservedAdditionalInfo { byte: 0x1c }, Some(2))
    );
    // Type mismatches carry the offset of the item.
    let e = from_slice::<(u8, String)>(&hex("82 01 02")).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::Message, Some(2)));
    // A tuple shorter than the array.
    let e = from_slice::<(u8,)>(&hex("82 01 02")).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Message);
    // The size limit.
    let e = from_slice_with::<String>(&hex("63 616263"), &DecodeOptions::STRICT.max_item_size(3))
        .unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::ItemTooLarge { limit: 3 });
}

#[test]
fn ignored_fields_are_checked_too() {
    #[derive(Deserialize, Debug)]
    #[allow(dead_code)]
    struct Only {
        a: u8,
    }
    let ok = hex("a2 6161 01 6162 82 63 616263 c1 00");
    assert_eq!(from_slice::<Only>(&ok).unwrap().a, 1);
    let bad = hex("a2 6161 01 6162 62 c328");
    let e = from_slice_with::<Only>(&bad, &DecodeOptions::LENIENT).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::InvalidUtf8, Some(6)));
}

#[test]
fn sequences() {
    let bytes = hex("01 6161 f6");
    let items: Vec<Value> = Deserializer::from_slice(&bytes)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        items,
        DecodeOptions::STRICT.decode_sequence(&bytes).unwrap()
    );
    let input = hex("01 02 6161");
    let mut it = Deserializer::from_slice(&input).into_iter::<u8>();
    assert_eq!(it.next().unwrap().unwrap(), 1);
    assert_eq!(it.next().unwrap().unwrap(), 2);
    assert!(it.next().unwrap().is_err());
    assert!(it.next().is_none());
}

#[test]
fn enums_accept_both_forms() {
    assert_eq!(
        from_slice::<Shape>(&hex("64556e6974")).unwrap(),
        Shape::Unit
    );
    assert_eq!(
        from_slice::<Shape>(&hex("a1 64556e6974 f6")).unwrap(),
        Shape::Unit
    );
    assert_eq!(
        from_slice::<Shape>(&hex("bf 66436972636c65 f93c00 ff")).unwrap(),
        Shape::Circle(1.0)
    );
    assert!(from_slice::<Shape>(&hex("a0")).is_err());
    assert!(from_slice::<Shape>(&hex("66436972636c65")).is_err());
}

/// Recursive serde paths stay within a 512 KiB stack at their limits,
/// and fail cleanly beyond them.
#[test]
fn recursion_limits_on_small_stack() {
    on_small_stack(|| {
        let limit = utilify_cbor::DEFAULT_RECURSION_LIMIT;
        // serde_json::Value from CBOR: recursive deserialization.
        let ok = [vec![0x81; limit], vec![0x00]].concat();
        let j: serde_json::Value = from_slice(&ok).unwrap();
        drop(j);
        let deep = [vec![0x81; limit + 1], vec![0x00]].concat();
        let e = from_slice::<serde_json::Value>(&deep).unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. }),
            "{e}"
        );
        // Tags nested beyond the limit.
        let tags = [vec![0xc6; limit + 1], vec![0x00]].concat();
        assert!(from_slice_with::<u8>(&tags, &DecodeOptions::LENIENT).is_err());
        // Value: no recursion when deserializing, up to max_depth.
        let v_bytes = [vec![0x81; DEFAULT_MAX_DEPTH], vec![0x00]].concat();
        let v: Value = from_slice(&v_bytes).unwrap();
        assert_eq!(encode(&v), v_bytes);
        // Serializing a Value recurses: limited.
        let e = to_vec(&v).unwrap_err();
        assert_eq!(e.kind(), &ErrorKind::Message);
        let shallow = [vec![0x81; SERDE_MAX_DEPTH], vec![0x00]].concat();
        let v = decode(&shallow).unwrap();
        assert_eq!(to_vec(&v).unwrap(), shallow);
        assert!(serde_json::to_string(&v).is_ok());
    });
}

#[test]
fn hostile_lengths_do_not_allocate() {
    // Arrays claiming 2^32-1 items: the size hint is capped by the input.
    let bytes = hex("9a ffffffff 00");
    assert!(from_slice_with::<Vec<u64>>(&bytes, &DecodeOptions::LENIENT).is_err());
    let bytes = hex("ba ffffffff 00");
    assert!(from_slice_with::<HashMap<u8, u8>>(&bytes, &DecodeOptions::LENIENT).is_err());
}
