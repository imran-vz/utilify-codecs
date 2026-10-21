//! Property tests: round trips, canonical encodings, and no panics on
//! arbitrary input.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
use utilify_js_json as js;
use utilify_msgpack::{
    DecodeOptions, EncodeOptions, Extension, FromJsonOptions, Integer, Map, Str, Timestamp,
    ToJsonOptions, Value, decode, encode, from_json, to_json,
};

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Nil),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        (-200i64..200).prop_map(Value::from),
        any::<u64>().prop_map(|b| Value::Float(f64::from_bits(b))),
        any::<f32>().prop_map(Value::from),
        ".{0,40}".prop_map(Value::from),
        proptest::collection::vec(any::<u8>(), 0..40)
            .prop_map(|b| Value::String(Str::from_bytes(b))),
        proptest::collection::vec(any::<u8>(), 0..300).prop_map(Value::Binary),
        (
            any::<i8>().prop_filter("not a timestamp", |t| *t != -1),
            proptest::collection::vec(any::<u8>(), 0..20)
        )
            .prop_map(|(type_id, data)| Value::Extension(Extension { type_id, data })),
        (any::<i64>(), 0u32..=999_999_999)
            .prop_map(|(s, n)| Value::Timestamp(Timestamp::new(s, n).unwrap())),
        (0i64..1 << 35, 0u32..=999_999_999)
            .prop_map(|(s, n)| Value::Timestamp(Timestamp::new(s, n).unwrap())),
    ]
}

fn value() -> impl Strategy<Value = Value> {
    leaf().prop_recursive(6, 200, 20, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..20).prop_map(Value::from),
            proptest::collection::vec((inner.clone(), inner), 0..18)
                .prop_map(|e| Value::Map(Map::from(e))),
        ]
    })
}

/// Values JSON holds exactly.
fn json_like() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Nil),
        any::<bool>().prop_map(Value::Bool),
        (-(1i64 << 53)..=(1i64 << 53)).prop_map(Value::from),
        any::<f64>()
            .prop_filter("finite, fractional", |f| f.is_finite() && f.fract() != 0.0)
            .prop_map(Value::Float),
        ".{0,20}".prop_map(Value::from),
    ];
    leaf.prop_recursive(5, 100, 10, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..10).prop_map(Value::from),
            proptest::collection::btree_map("[a-z_]{1,6}", inner, 0..10).prop_map(|m| {
                Value::Map(m.into_iter().map(|(k, v)| (Value::from(k), v)).collect())
            }),
        ]
    })
}

fn smallest_int_len(n: i128) -> usize {
    match n {
        -32..=127 => 1,
        128..=255 | -128..=-33 => 2,
        256..=65535 | -32768..=-129 => 3,
        65536..=0xffff_ffff | -0x8000_0000..=-32769 => 5,
        _ => 9,
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn round_trip(v in value()) {
        // Values may hold invalid UTF-8: encode them as they are.
        let raw = EncodeOptions::new().allow_invalid_utf8(true);
        let bytes = raw.encode(&v).unwrap();
        // The default encoder refuses exactly what the default decoder does.
        prop_assert_eq!(encode(&v).is_ok(), decode(&bytes).is_ok());
        let lenient = DecodeOptions::new().allow_invalid_utf8(true);
        let back = lenient.decode(&bytes).unwrap();
        prop_assert_eq!(&back, &v);
        // Canonical: encoding the decoded value gives the same bytes.
        prop_assert_eq!(raw.encode(&back).unwrap(), bytes.clone());
        let (_, used) = lenient.decode_prefix(&bytes).unwrap();
        prop_assert_eq!(used, bytes.len());
        // Strict decoding only rejects invalid UTF-8 in this corpus.
        if let Err(e) = decode(&bytes) {
            prop_assert_eq!(e.kind(), utilify_msgpack::DecodeErrorKind::InvalidUtf8, "{}", e);
        }
    }

    #[test]
    fn integers_use_the_smallest_format(n in any::<i64>(), u in any::<u64>()) {
        prop_assert_eq!(encode(&Value::from(n)).unwrap().len(), smallest_int_len(n.into()));
        prop_assert_eq!(encode(&Value::from(u)).unwrap().len(), smallest_int_len(u.into()));
        prop_assert_eq!(Integer::from(n).as_i64(), Some(n));
    }

    #[test]
    fn json_round_trip(v in json_like()) {
        let j = to_json(&v, &ToJsonOptions::STRICT).unwrap();
        let back = from_json(&j, &FromJsonOptions::new()).unwrap();
        prop_assert_eq!(back, v);
        // And through text.
        let text = js::stringify(&j);
        let again = utilify_msgpack::json_to_msgpack(&text).unwrap();
        prop_assert_eq!(utilify_msgpack::msgpack_to_json(&again).unwrap(), text);
    }

    #[test]
    fn lenient_json_never_fails(v in value()) {
        let j = to_json(&v, &ToJsonOptions::LENIENT).unwrap();
        let _ = js::stringify(&j);
        let _ = to_json(&v, &ToJsonOptions::STRICT);
    }

    #[test]
    fn decoders_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        if let Ok(v) = decode(&bytes) {
            prop_assert_eq!(decode(&encode(&v).unwrap()).unwrap(), v);
        }
        let _ = DecodeOptions::new().allow_invalid_utf8(true).timestamps(false).decode(&bytes);
    }

    #[test]
    fn structured_garbage_never_panics(v in value(), cut in any::<prop::sample::Index>(), flip in any::<(prop::sample::Index, u8)>()) {
        let mut bytes = EncodeOptions::new().allow_invalid_utf8(true).encode(&v).unwrap();
        let mut cut_bytes = bytes.clone();
        cut_bytes.truncate(cut.index(bytes.len() + 1));
        let _ = decode(&cut_bytes);
        if !bytes.is_empty() {
            let i = flip.0.index(bytes.len());
            bytes[i] ^= flip.1;
        }
        let _ = decode(&bytes);
    }

    #[test]
    fn json_text_never_panics(text in "[\\[\\]{}\",:0-9a-z\\\\u.e-]{0,60}") {
        if let Ok(bytes) = utilify_msgpack::json_to_msgpack(&text) {
            utilify_msgpack::msgpack_to_json(&bytes).unwrap();
        }
    }
}
