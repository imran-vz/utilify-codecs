//! Property tests: round trips of both encoders and of the JSON conversion,
//! and no panics on arbitrary input.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::strategies::*;

#[allow(unused_imports)]
use common::{err, kinds};
#[allow(unused_imports)]
use utilify_amf::ErrorKind;

use proptest::prelude::*;
use utilify_amf::amf0;
use utilify_amf::amf3::{self, Vector};
use utilify_amf::{DecodeOptions, EncodeOptions};
#[cfg(feature = "utilify-js-json")]
use utilify_amf::{JsonOptions, decode_to_json, json};
#[cfg(feature = "utilify-js-json")]
use utilify_js_json::{Object as JObject, Value as JValue};

#[cfg(feature = "utilify-js-json")]
fn json_value() -> impl Strategy<Value = JValue> {
    let leaf = prop_oneof![
        Just(JValue::Null),
        any::<bool>().prop_map(JValue::Bool),
        double()
            .prop_filter("finite", |d| d.is_finite())
            .prop_map(JValue::Number),
        (-1000i32..1000).prop_map(|i| JValue::Number(i.into())),
        text().prop_map(JValue::from),
    ];
    leaf.prop_recursive(4, 40, 5, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..5).prop_map(|v| JValue::Array(v.into())),
            proptest::collection::vec((text(), inner), 0..5).prop_map(|m| {
                let mut o = JObject::new();
                for (k, v) in m {
                    o.insert(k, v);
                }
                JValue::Object(o)
            }),
        ]
    })
}

const OPTIONS: [EncodeOptions; 2] = [
    EncodeOptions::DEFAULT,
    EncodeOptions::DEFAULT
        .string_references(false)
        .traits_references(false),
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn amf3_round_trip(v in amf3_value()) {
        for opts in &OPTIONS {
            // References with an index not yet in the table are rejected.
            if let Ok(bytes) = amf3::encode_with(&v, opts) {
                let back = amf3::decode_with(&bytes, &DecodeOptions::FLEX).unwrap();
                prop_assert_eq!(&back, &v);
                prop_assert_eq!(amf3::encode_with(&back, opts).unwrap(), bytes);
                prop_assert_eq!(&v.clone(), &v);
            }
        }
    }

    #[test]
    fn amf0_round_trip(v in amf0_value()) {
        for opts in &OPTIONS {
            if let Ok(bytes) = amf0::encode_with(&v, opts) {
                let back = amf0::decode_with(&bytes, &DecodeOptions::FLEX).unwrap();
                // Long strings are kept; short strings past 65535 bytes would
                // come back long, but the strategy does not make them.
                prop_assert_eq!(&back, &v);
                prop_assert_eq!(amf0::encode_with(&back, opts).unwrap(), bytes);
            }
        }
    }

    #[test]
    fn re_encoding_is_stable_with_nan(bits in any::<u64>(), tz in any::<i16>()) {
        let d = f64::from_bits(bits);
        let v0 = amf0::Value::Date(amf0::Date { millis: d, time_zone: tz });
        let b0 = amf0::encode(&v0).unwrap();
        prop_assert_eq!(amf0::encode(&amf0::decode(&b0).unwrap()).unwrap(), b0);
        let v3 = amf3::Value::VectorDouble(Vector { fixed: false, items: vec![d] });
        let b3 = amf3::encode(&v3).unwrap();
        prop_assert_eq!(amf3::encode(&amf3::decode(&b3).unwrap()).unwrap(), b3);
    }

    #[cfg(feature = "utilify-js-json")]
    #[test]
    fn json_round_trip(j in json_value()) {
        let a3 = json::amf3_from_json(&j).unwrap();
        let back = json::amf3_to_json(&amf3::decode(&amf3::encode(&a3).unwrap()).unwrap()).unwrap();
        prop_assert_eq!(&back, &j);
        let a0 = json::amf0_from_json(&j).unwrap();
        let back = json::amf0_to_json(&amf0::decode(&amf0::encode(&a0).unwrap()).unwrap()).unwrap();
        prop_assert_eq!(&back, &j);
    }

    #[test]
    fn decoders_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        for opts in [DecodeOptions::STRICT, DecodeOptions::FLEX.lossy_utf8(true).max_depth(8)] {
            if let Ok(v) = amf0::decode_with(&bytes, &opts) {
                #[cfg(feature = "utilify-js-json")]
                let _ = json::amf0_to_json_with(&v, &json::ToJsonOptions::DEFAULT.max_values(10_000));
                let _ = amf0::encode(&v);
            }
            if let Ok((v, _)) = amf3::decode_prefix(&bytes, &opts) {
                #[cfg(feature = "utilify-js-json")]
                let _ = json::amf3_to_json_with(&v, &json::ToJsonOptions::DEFAULT.max_values(10_000));
                let _ = amf3::encode(&v);
            }
        }
        #[cfg(feature = "utilify-js-json")]
        for opts in [JsonOptions::AMF0, JsonOptions::AMF3] {
            let _ = decode_to_json(&bytes, &opts);
        }
    }

    #[test]
    fn structured_garbage_never_panics(v in amf3_value(), cut in any::<usize>(), flip in any::<u8>()) {
        // Mutated valid encodings reach deeper than random bytes.
        if let Ok(mut bytes) = amf3::encode(&v) {
            let mut wrapped = vec![0x11];
            wrapped.extend_from_slice(&bytes);
            if !bytes.is_empty() {
                let i = cut % bytes.len();
                bytes[i] ^= flip;
                bytes.truncate(bytes.len().saturating_sub(cut % 3));
            }
            let _ = amf3::decode_with(&bytes, &DecodeOptions::FLEX);
            let _ = amf0::decode(&wrapped);
        }
    }
}
