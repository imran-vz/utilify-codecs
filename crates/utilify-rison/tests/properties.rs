//! Property tests: round trips in all forms, sorted and unsorted, URI
//! encoding reversibility, serde agreeing with the `Value` path, and no
//! panics on arbitrary input.

#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
use utilify_rison::{DecodeOptions, EncodeOptions, Form, Map, Value, uri_decode, uri_encode};

/// Strings biased towards Rison syntax characters.
fn string() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z]{0,6}",
        "[-a-zA-Z0-9_./~ '!:(),*@$;&=+%#?\"\\\\]{0,8}",
        any::<String>(),
        Just("__proto__".to_owned()),
    ]
}

fn number() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        // Integral floats in [2^53, 1e21) are written as integer digits
        // and decode as that (different) exact integer; see
        // `float_text_is_stable` for those.
        any::<f64>()
            .prop_filter("finite, exact as text", |f| f.is_finite()
                && (f.fract() != 0.0
                    || f.abs() < 9007199254740992.0
                    || f.abs() >= 1e21))
            .prop_map(Value::from),
        Just(Value::from(1e21)),
        Just(Value::from(5e-324)),
    ]
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        number(),
        string().prop_map(Value::from),
    ];
    leaf.prop_recursive(6, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::from),
            prop::collection::vec((string(), inner), 0..6)
                .prop_map(|members| Value::Object(members.into_iter().collect::<Map>())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn round_trip(v in value()) {
        let text = utilify_rison::encode(&v).unwrap();
        let back = utilify_rison::decode(&text).unwrap();
        prop_assert_eq!(&back, &v, "{}", text);
        prop_assert_eq!(utilify_rison::encode(&back).unwrap(), text);
        let unsorted = EncodeOptions::SPEC.sort_keys(false).encode(&v).unwrap();
        prop_assert_eq!(utilify_rison::decode(&unsorted).unwrap(), v);
    }

    #[test]
    fn float_text_is_stable(bits in any::<u64>()) {
        let f = f64::from_bits(bits);
        prop_assume!(f.is_finite());
        let text = utilify_rison::encode(&Value::from(f)).unwrap();
        let back = utilify_rison::decode(&text).unwrap();
        prop_assert_eq!(utilify_rison::encode(&back).unwrap(), text.clone());
        // The text means the same f64 (shortest round trip).
        prop_assert_eq!(back.as_f64().unwrap().to_bits(), if f == 0.0 { 0 } else { f.to_bits() }, "{}", text);
    }

    #[test]
    fn round_trip_o_and_a_rison(members in prop::collection::vec((string(), value()), 0..5), items in prop::collection::vec(value(), 0..5)) {
        let obj = Value::Object(members.into_iter().collect());
        let arr = Value::from(items);
        let enc = EncodeOptions::SPEC;
        let dec = DecodeOptions::SPEC;
        let text = enc.form(Form::ORison).encode(&obj).unwrap();
        prop_assert_eq!(dec.form(Form::ORison).decode(&text).unwrap(), obj.clone());
        // O-Rison is Rison without the outer parentheses.
        prop_assert_eq!(format!("({text})"), utilify_rison::encode(&obj).unwrap());
        let text = enc.form(Form::ARison).encode(&arr).unwrap();
        prop_assert_eq!(dec.form(Form::ARison).decode(&text).unwrap(), arr.clone());
        prop_assert_eq!(format!("!({text})"), utilify_rison::encode(&arr).unwrap());
    }

    #[test]
    fn uri_encoding_is_reversible(s in any::<String>()) {
        let q = uri_encode(&s);
        prop_assert!(q.bytes().all(|b| b.is_ascii_graphic()));
        prop_assert_eq!(uri_decode(&q).unwrap(), s);
    }

    #[test]
    fn encode_uri_round_trips(v in value()) {
        let plain = utilify_rison::encode(&v).unwrap();
        let uri = utilify_rison::encode_uri(&v).unwrap();
        prop_assert_eq!(uri_decode(&uri).unwrap(), plain);
    }

    #[test]
    fn never_panics(s in any::<String>(), syntax in "[-a-z0-9.eE'!(),:*@$ %+]{0,24}") {
        for text in [&s, &syntax] {
            for form in [Form::Rison, Form::ORison, Form::ARison] {
                let opts = DecodeOptions::SPEC.form(form).max_depth(8);
                if let Err(e) = opts.decode(text) {
                    let p = e.offset().unwrap();
                    prop_assert!(p <= text.len() && text.is_char_boundary(p), "{:?} {:?}", text, e);
                    let _ = e.to_string();
                }
            }
            if let Err(e) = uri_decode(text) {
                prop_assert!(e.offset().unwrap() < text.len());
            }
        }
    }
}

#[cfg(feature = "serde")]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The serde paths agree with the `Value` paths.
    #[test]
    fn serde_agrees_with_value(v in value()) {
        let text = utilify_rison::encode(&v).unwrap();
        prop_assert_eq!(utilify_rison::to_string(&v).unwrap(), text.clone());
        let back: Value = utilify_rison::from_str(&text).unwrap();
        prop_assert_eq!(&back, &v);
        prop_assert_eq!(utilify_rison::to_value(&v).unwrap(), v.clone());
        prop_assert_eq!(utilify_rison::from_value::<Value>(&v).unwrap(), v.clone());
        // Streaming (unsorted) output decodes to the same value.
        let streamed = utilify_rison::to_string_with(&v, &EncodeOptions::SPEC.sort_keys(false)).unwrap();
        prop_assert_eq!(utilify_rison::decode(&streamed).unwrap(), v.clone());
        // serde_json::Value through serde.
        let j: serde_json::Value = utilify_rison::from_str(&text).unwrap();
        prop_assert_eq!(utilify_rison::to_string(&j).unwrap(), text);
    }

    #[test]
    fn serde_never_panics(s in any::<String>(), syntax in "[-a-z0-9.e'!(),:]{0,24}") {
        for text in [&s, &syntax] {
            for form in [Form::Rison, Form::ORison, Form::ARison] {
                let opts = DecodeOptions::SPEC.form(form);
                let a = utilify_rison::from_str_with::<Value>(text, &opts);
                let b = opts.decode(text);
                // Same acceptance, same value, same error position.
                match (a, b) {
                    (Ok(x), Ok(y)) => prop_assert_eq!(x, y),
                    (Err(x), Err(y)) => prop_assert_eq!(x.offset(), y.offset(), "{:?}", text),
                    (x, y) => prop_assert!(false, "{:?}: {:?} vs {:?}", text, x, y),
                }
            }
        }
    }
}
