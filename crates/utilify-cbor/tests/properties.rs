//! Property tests: round trips, deterministic encoding, duplicate-key
//! detection against a reference definition, and "never panics".
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
#[cfg(feature = "utilify-js-json")]
use utilify_cbor::json::js_json::{self, Value as Json};
#[cfg(feature = "utilify-js-json")]
use utilify_cbor::json::{
    DuplicateNames, FromJsonOptions, KeyConversion, LoneSurrogates, ToJsonOptions,
    from_js_json as from_json, to_js_json as to_json,
};
use utilify_cbor::{
    Array, Conformance, DecodeOptions, EncodeOptions, ErrorKind, Map, Simple,
    TaggedValue as Tagged, Value, check_well_formed, encode,
};

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<u64>().prop_map(Value::Unsigned),
        (0u64..30).prop_map(Value::Unsigned),
        any::<u64>().prop_map(Value::Negative),
        proptest::collection::vec(any::<u8>(), 0..12).prop_map(Value::Bytes),
        proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..4), 0..3)
            .prop_map(Value::IndefiniteBytes),
        ".{0,6}".prop_map(Value::Text),
        proptest::collection::vec(".{0,3}", 0..3).prop_map(Value::IndefiniteText),
        any::<bool>().prop_map(Value::Bool),
        Just(Value::Null),
        Just(Value::Undefined),
        any::<u8>().prop_filter_map("assigned", |n| Simple::new(n).map(Value::Simple)),
        any::<u64>().prop_map(|b| Value::Float(f64::from_bits(b))),
        any::<u16>().prop_map(|h| Value::Float(utilify_cbor::float::f16_to_f64(h))),
        prop_oneof![
            Just(0.0),
            Just(-0.0),
            Just(1.5),
            Just(f64::NAN),
            Just(f64::INFINITY)
        ]
        .prop_map(Value::Float),
    ]
}

/// Tag numbers that the strict decoder does not interpret, and that the
/// preferred encoder does not rewrite.
fn free_tag() -> impl Strategy<Value = u64> {
    prop_oneof![
        6u64..21,
        25u64..32,
        37u64..40,
        // 40, 41 and 64..=87 are RFC 8746 typed arrays.
        42u64..64,
        88u64..1000,
        Just(55799),
        Just(u64::MAX - 1)
    ]
}

/// Bignums (tags 2 and 3 on a byte string, RFC 8949 §3.4.3): magnitudes
/// around the 8/9-byte boundary between basic integers and bignums, with
/// and without leading zero bytes, as definite or chunked byte strings.
fn bignum() -> impl Strategy<Value = Value> {
    let magnitude = prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..12),
        proptest::collection::vec(any::<u8>(), 7..11),
        (0usize..3, proptest::collection::vec(any::<u8>(), 7..11)).prop_map(|(zeros, b)| [
            vec![0; zeros],
            b
        ]
        .concat()),
        (0usize..3, 0usize..3).prop_map(|(zeros, ones)| [vec![0; zeros], vec![1; ones]].concat()),
    ];
    (
        2u64..=3,
        magnitude,
        proptest::collection::vec(0usize..12, 0..3),
        any::<bool>(),
    )
        .prop_map(|(tag, bytes, cuts, chunked)| {
            let content = if chunked {
                let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.min(bytes.len())).collect();
                cuts.sort_unstable();
                let mut chunks = Vec::new();
                let mut at = 0;
                for c in cuts {
                    chunks.push(bytes[at..c].to_vec());
                    at = c;
                }
                chunks.push(bytes[at..].to_vec());
                Value::IndefiniteBytes(chunks)
            } else {
                Value::Bytes(bytes)
            };
            Value::Tag(Tagged::new(tag, content))
        })
}

fn value() -> impl Strategy<Value = Value> {
    tree(leaf().boxed())
}

/// Values that may contain bignums anywhere, map keys (and keys nested in
/// keys) included.
fn value_with_bignums() -> impl Strategy<Value = Value> {
    tree(prop_oneof![2 => leaf(), 1 => bignum()].boxed())
}

fn tree(leaf: BoxedStrategy<Value>) -> impl Strategy<Value = Value> {
    leaf.prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..6)
                .prop_map(|v| Value::Array(Array::from(v))),
            proptest::collection::vec(inner.clone(), 0..6)
                .prop_map(|v| Value::IndefiniteArray(Array::from(v))),
            proptest::collection::vec((inner.clone(), inner.clone()), 0..5)
                .prop_map(|v| Value::Map(Map::from(v))),
            proptest::collection::vec((inner.clone(), inner.clone()), 0..4)
                .prop_map(|v| Value::IndefiniteMap(Map::from(v))),
            (free_tag(), inner).prop_map(|(n, v)| Value::Tag(Tagged::new(n, v))),
        ]
    })
}

/// Encoding that writes exactly what a value holds (bignums as given).
fn lossless() -> EncodeOptions {
    EncodeOptions::PREFERRED.preferred_bignums(false)
}

/// The canonical form used to define key equality (RFC 8949 §5.6.1):
/// definite lengths, -0.0 as 0.0, NaN without its sign; compared through
/// the deterministic encoding (which sorts nested maps).
fn normalise(v: &Value) -> Value {
    match v {
        Value::Float(f) if *f == 0.0 => Value::Float(0.0),
        Value::Float(f) if f.is_nan() => Value::Float(f64::from_bits(f.to_bits() & !(1 << 63))),
        Value::IndefiniteBytes(c) => Value::Bytes(c.concat()),
        Value::IndefiniteText(c) => Value::Text(c.concat()),
        Value::Array(a) | Value::IndefiniteArray(a) => {
            Value::Array(a.iter().map(normalise).collect())
        }
        Value::Map(m) | Value::IndefiniteMap(m) => Value::Map(
            m.iter()
                .map(|(k, v)| (normalise(k), normalise(v)))
                .collect(),
        ),
        Value::Tag(t) => Value::Tag(Tagged::new(t.number, normalise(&t.content))),
        other => other.clone(),
    }
}

fn lenient() -> DecodeOptions {
    DecodeOptions::LENIENT
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn decode_inverts_encode(v in value()) {
        let bytes = encode(&v);
        prop_assert_eq!(&lenient().decode(&bytes).unwrap(), &v);
        // Preferred serialization is what was written.
        prop_assert!(lenient().require(Conformance::Preferred).decode(&bytes).is_ok());
        prop_assert_eq!(&v.clone(), &v);
        let _ = v.to_diagnostic();
    }

    #[test]
    fn deterministic_encoding_is_canonical(v in value_with_bignums()) {
        let det = EncodeOptions::DETERMINISTIC.encode(&v);
        let opts = DecodeOptions::DETERMINISTIC.allow_duplicate_keys(true).validate_tags(false);
        let back = opts.decode(&det).unwrap();
        prop_assert_eq!(&EncodeOptions::DETERMINISTIC.encode(&back), &det);
        prop_assert_eq!(&EncodeOptions::DETERMINISTIC.encode(&v.to_definite()), &det);
        let lf = EncodeOptions::LENGTH_FIRST_DETERMINISTIC.encode(&v);
        let lf_opts = opts.clone().require(Conformance::LengthFirstDeterministic);
        prop_assert!(lf_opts.decode(&lf).is_ok());
        prop_assert_eq!(lf.len(), det.len());
    }

    #[test]
    fn to_definite_changes_only_lengths(v in value_with_bignums()) {
        let d = v.to_definite();
        let definite = EncodeOptions::PREFERRED.preferred_bignums(false).definite_lengths(true);
        prop_assert_eq!(definite.encode(&d), definite.encode(&v));
        prop_assert_eq!(&d.to_definite(), &d);
    }

    #[test]
    fn bignums_round_trip(v in value_with_bignums()) {
        // Lossless encoding gives the value back.
        let bytes = lossless().encode(&v);
        prop_assert_eq!(&lenient().decode(&bytes).unwrap(), &v);
        // The default encoder writes preferred serialization, and preferred
        // input comes back unchanged (chunked bignums included).
        let preferred = encode(&v);
        let back = lenient().require(Conformance::Preferred).decode(&preferred).unwrap();
        prop_assert_eq!(&encode(&back), &preferred);
        if lenient().require(Conformance::Preferred).decode(&bytes).is_ok() {
            prop_assert_eq!(&preferred, &bytes);
        }
    }

    /// The basic generic data model (§5.6.1): bignums are tags like any
    /// other, so `2(h'01')` and `1` are distinct keys.
    #[test]
    fn duplicate_keys_follow_the_data_model(k1 in value_with_bignums(), k2 in value_with_bignums()) {
        let m = Value::Map(Map::from(vec![(k1.clone(), Value::Null), (k2.clone(), Value::Null)]));
        let basic = DecodeOptions::STRICT.validate_tags(false);
        let got = basic.decode(&lossless().encode(&m));
        let det = EncodeOptions::DETERMINISTIC.preferred_bignums(false);
        let same = det.encode(&normalise(&k1)) == det.encode(&normalise(&k2));
        // Keys may themselves contain duplicate keys.
        let inner_dup = |k: &Value| basic.decode(&lossless().encode(k)).is_err();
        if inner_dup(&k1) || inner_dup(&k2) {
            prop_assert!(got.is_err());
        } else if same {
            prop_assert!(matches!(got, Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateMapKey)), "{:?}", got);
        } else {
            prop_assert!(got.is_ok(), "{:?}", got);
        }
    }

    /// The extended generic data model (§3.4.3), which the strict decoder
    /// applies: a bignum equals the basic integer of the same value, so
    /// keys are compared after bignums are made preferred.
    #[test]
    fn duplicate_keys_follow_the_extended_data_model(k1 in value_with_bignums(), k2 in value_with_bignums()) {
        let m = Value::Map(Map::from(vec![(k1.clone(), Value::Null), (k2.clone(), Value::Null)]));
        let got = DecodeOptions::STRICT.decode(&lossless().encode(&m));
        let same = EncodeOptions::DETERMINISTIC.encode(&normalise(&k1)) == EncodeOptions::DETERMINISTIC.encode(&normalise(&k2));
        let inner_dup = |k: &Value| DecodeOptions::STRICT.decode(&lossless().encode(k)).is_err();
        if inner_dup(&k1) || inner_dup(&k2) {
            prop_assert!(got.is_err());
        } else if same {
            prop_assert!(matches!(got, Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateMapKey)), "{:?}", got);
        } else {
            prop_assert!(got.is_ok(), "{:?}", got);
        }
    }

    #[cfg(feature = "utilify-js-json")]
    #[test]
    fn json_conversion_never_panics(v in value()) {
        if let Ok(j) = to_json(&v, &ToJsonOptions::RFC8949) {
            let _ = from_json(&j, &FromJsonOptions::RFC8949);
        }
        let _ = to_json(&v, &ToJsonOptions::RFC8949.duplicate_names(DuplicateNames::LastWins).keys(KeyConversion::Reject).exact_integers(true));
    }

    #[test]
    fn decoders_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        for opts in [DecodeOptions::STRICT, DecodeOptions::LENIENT, DecodeOptions::DETERMINISTIC] {
            let _ = opts.decode(&bytes);
            let _ = opts.decode_sequence(&bytes);
        }
        let _ = check_well_formed(&bytes);
        #[cfg(feature = "utilify-js-json")]
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Ok(j) = js_json::json_parse(text) {
                let _ = from_json(&j, &FromJsonOptions::RFC8949.lone_surrogates(LoneSurrogates::Replace));
            }
        }
    }

    #[test]
    fn mutated_encodings_never_panic(v in value(), edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..4)) {
        let mut bytes = encode(&v);
        for (at, b) in edits {
            if bytes.is_empty() { break; }
            let i = at % bytes.len();
            bytes[i] = b;
        }
        for opts in [DecodeOptions::STRICT, DecodeOptions::LENIENT, DecodeOptions::DETERMINISTIC] {
            if let Ok(v) = opts.decode(&bytes) {
                let _ = v.to_diagnostic();
                #[cfg(feature = "utilify-js-json")]
                {
                    let _ = to_json(&v, &ToJsonOptions::RFC8949);
                    let _ = to_json(&v, &ToJsonOptions::RFC8949.duplicate_names(DuplicateNames::LastWins).keys(KeyConversion::Reject).exact_integers(true));
                }
            }
        }
    }
}

#[cfg(feature = "utilify-js-json")]
mod json_props {
    use super::*;
    use utilify_cbor::decode;

    fn json_value() -> impl Strategy<Value = Json> {
        let leaf = prop_oneof![
            Just(Json::Null),
            any::<bool>().prop_map(Json::Bool),
            any::<f64>()
                .prop_filter("finite", |f| f.is_finite())
                .prop_map(Json::Number),
            (-1_000_000i64..1_000_000).prop_map(|n| Json::Number(n as f64)),
            "[^\u{0}]{0,6}".prop_map(|s| Json::String(s.as_str().into())),
        ];
        leaf.prop_recursive(4, 48, 6, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 0..5).prop_map(|v| Json::Array(v.into())),
                proptest::collection::vec(("[a-z0-9]{0,4}", inner), 0..5)
                    .prop_map(|v| Json::Object(v.into_iter().collect())),
            ]
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

        #[test]
        fn json_round_trips(j in json_value()) {
            let v = from_json(&j, &FromJsonOptions::RFC8949).unwrap();
            let back = to_json(&decode(&encode(&v)).unwrap(), &ToJsonOptions::RFC8949).unwrap();
            prop_assert_eq!(js_json::stringify(&back), js_json::stringify(&j));
            // From JSON text, the deterministic encoding passes the
            // deterministic decoder and re-encodes to the same bytes.
            let text = js_json::stringify(&j);
            let reparsed = from_json(&js_json::json_parse(&text).unwrap(), &FromJsonOptions::RFC8949).unwrap();
            let det = EncodeOptions::DETERMINISTIC.encode(&reparsed);
            let d = DecodeOptions::DETERMINISTIC.decode(&det).unwrap();
            prop_assert_eq!(EncodeOptions::DETERMINISTIC.encode(&d), det);
        }
    }
}
