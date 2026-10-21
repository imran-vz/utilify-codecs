//! Property tests: round trips and "never panics".
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
use utilify_js_json::{
    Error, Indent, JsString, Object, ParseOptions, Value, number_to_string, parse, parse_bytes,
    parse_utf16, stringify, stringify_pretty, stringify_to_js_string,
};

fn js_string() -> impl Strategy<Value = JsString> {
    prop::collection::vec(
        prop_oneof![
            4 => 0x20u16..0x7F,
            1 => 0u16..0x20,
            1 => Just(0x22u16),
            1 => Just(0x5Cu16),
            1 => 0xD800u16..0xE000,
            2 => any::<u16>(),
        ],
        0..12,
    )
    .prop_map(JsString::from)
}

fn key() -> impl Strategy<Value = JsString> {
    prop_oneof![
        3 => js_string(),
        1 => (0u64..5_000_000_000).prop_map(|n| JsString::from(n.to_string())),
        1 => prop::sample::select(vec!["0", "1", "01", "-1", "4294967294", "4294967295", "a", "b", "__proto__"]).prop_map(JsString::from),
    ]
}

fn number() -> impl Strategy<Value = f64> {
    prop_oneof![
        any::<f64>(),
        (-1000i64..1000).prop_map(|n| n as f64),
        prop::num::f64::NORMAL | prop::num::f64::SUBNORMAL | prop::num::f64::ZERO,
    ]
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        number().prop_map(Value::Number),
        js_string().prop_map(Value::String),
    ];
    leaf.prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::from),
            prop::collection::vec((key(), inner), 0..6)
                .prop_map(|m| Value::Object(m.into_iter().collect::<Object>())),
        ]
    })
}

/// What JSON.stringify → JSON.parse does to a value: non-finite numbers
/// become null and -0 becomes 0.
fn normalise(v: &Value) -> Value {
    match v {
        Value::Number(n) if !n.is_finite() => Value::Null,
        Value::Number(n) if *n == 0.0 => Value::Number(0.0),
        Value::Array(a) => a.iter().map(normalise).collect(),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), normalise(v))).collect())
        }
        other => other.clone(),
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && same(va, vb))
        }
        _ => a == b,
    }
}

fn json_ish() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::sample::select(vec![
            "[",
            "]",
            "{",
            "}",
            ",",
            ":",
            "\"",
            "\\",
            "\\u",
            "0",
            "1",
            "-",
            ".",
            "e",
            "+",
            " ",
            "\n",
            "true",
            "null",
            "fals",
            "\"a\"",
            "x",
            "\u{e9}",
            "\u{1F600}",
            "\u{1}",
            "00",
            "1e400",
        ]),
        0..24,
    )
    .prop_map(|parts| parts.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// V8 messages are built from a bounded window of the input; the UTF-8
    /// path (which counts and decodes around the error) must give exactly
    /// what the UTF-16 path (which slices code units) gives, including pairs
    /// cut at the window edges and multi-line positions.
    #[test]
    fn v8_messages_agree_for_utf8_and_utf16_input(
        parts in prop::collection::vec(prop_oneof![
            Just("\u{1F600}"), Just("\u{e9}"), Just("a"), Just(" "), Just("\n"), Just("\r\n"),
            Just("["), Just("]"), Just("\"s\""), Just("1"), Just(","), Just("x"), Just("\"\u{1F600}\\"),
        ], 0..60),
    ) {
        let text: String = parts.concat();
        let units: Vec<u16> = text.encode_utf16().collect();
        let a = utilify_js_json::json_parse(&text);
        let b = utilify_js_json::ParseOptions::JSON_PARSE.parse_utf16(&units);
        match (a, b) {
            (Ok(x), Ok(y)) => prop_assert_eq!(utilify_js_json::stringify(&x), utilify_js_json::stringify(&y)),
            (Err(x), Err(y)) => prop_assert_eq!(x.js_message_utf16(), y.js_message_utf16()),
            (x, y) => prop_assert!(false, "{:?} vs {:?}", x, y),
        }
    }

    #[test]
    fn stringify_then_parse_round_trips(v in value()) {
        let text = stringify(&v);
        let back = parse(&text).unwrap();
        prop_assert!(same(&back, &normalise(&v)), "{text}");
        // Output is always well-formed (lone surrogates are escaped).
        prop_assert!(JsString::from(text.as_str()).is_well_formed());
        prop_assert_eq!(stringify(&back), text.clone());
        // UTF-16 path and Display agree.
        prop_assert_eq!(stringify_to_js_string(&v, Indent::NONE), JsString::from(text.as_str()));
        prop_assert_eq!(v.to_string(), text);
    }

    #[test]
    fn pretty_output_parses_to_the_same_value(v in value(), n in -2.0f64..12.0, s in "[ \t\n\r]{0,12}") {
        for indent in [Indent::spaces(n), Indent::v8_spaces(n), Indent::from(s.as_str())] {
            let text = stringify_pretty(&v, &indent);
            let back = parse(&text).unwrap();
            prop_assert!(same(&back, &normalise(&v)));
        }
    }

    #[test]
    fn clone_equals_original(v in value()) {
        let c = v.clone();
        prop_assert!(same(&c, &v));
        prop_assert_eq!(stringify(&c), stringify(&v));
    }

    #[test]
    fn number_strings_round_trip(x in any::<f64>()) {
        let s = number_to_string(x);
        if x.is_finite() {
            let back: f64 = parse(&s).unwrap().as_f64().unwrap();
            prop_assert!(back == x, "{} -> {}", x, s);
        } else {
            prop_assert!(s == "NaN" || s == "Infinity" || s == "-Infinity");
        }
    }

    #[test]
    fn parse_never_panics_on_strings(s in any::<String>()) {
        let _ = parse(&s);
        let _ = ParseOptions::JSON_PARSE.parse(&s);
    }

    #[test]
    fn parse_never_panics_on_bytes(b in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = parse_bytes(&b);
        let _ = ParseOptions::JSON_PARSE.allow_bom(true).parse_bytes(&b);
    }

    #[test]
    fn parse_never_panics_on_utf16(u in prop::collection::vec(any::<u16>(), 0..64)) {
        let _ = parse_utf16(&u);
        let _ = ParseOptions::JSON_PARSE.reject_lone_surrogate_escapes(true).parse_utf16(&u);
    }

    #[test]
    fn modes_agree_on_json_like_text(s in json_ish()) {
        let strict = ParseOptions::STRICT.parse(&s);
        let compat = ParseOptions::JSON_PARSE.parse(&s);
        match (&strict, &compat) {
            (Ok(a), Ok(b)) => prop_assert!(same(a, b)),
            // Strict stops at an out-of-range number that JSON.parse accepts.
            (Err(Error::NumberOutOfRange { .. }), _) => {}
            (Err(a), Err(b)) => {
                prop_assert_eq!(a.position(), b.position());
                prop_assert!(b.js_message().is_some());
                // UTF-8 and UTF-16 inputs give the same JS message.
                let units: Vec<u16> = s.encode_utf16().collect();
                let c16 = ParseOptions::JSON_PARSE.parse_utf16(&units).unwrap_err();
                prop_assert_eq!(c16.js_message(), b.js_message());
            }
            _ => prop_assert!(false, "{:?} vs {:?}", strict, compat),
        }
    }

    #[test]
    fn object_behaves_like_an_ordered_map(ops in prop::collection::vec((key(), any::<i32>(), any::<bool>()), 0..40)) {
        let mut o = Object::new();
        let mut model: Vec<(JsString, i32)> = Vec::new();
        for (k, v, remove) in ops {
            if remove {
                let got = o.remove(&k).and_then(|x| x.as_f64());
                let pos = model.iter().position(|(mk, _)| *mk == k);
                let want = pos.map(|p| model.remove(p).1 as f64);
                prop_assert_eq!(got, want);
            } else {
                o.insert(k.clone(), v);
                match model.iter_mut().find(|(mk, _)| *mk == k) {
                    Some(e) => e.1 = v,
                    None => model.push((k, v)),
                }
            }
            prop_assert_eq!(o.len(), model.len());
        }
        for (k, v) in &model {
            prop_assert_eq!(o.get(k).and_then(Value::as_f64), Some(*v as f64));
        }
        let insertion: Vec<JsString> = o.iter_insertion_order().map(|(k, _)| k.clone()).collect();
        let model_keys: Vec<JsString> = model.iter().map(|(k, _)| k.clone()).collect();
        prop_assert_eq!(insertion, model_keys);
        // ES order: array indices ascending, then the rest in insertion order.
        let mut idx: Vec<(u32, JsString)> = model.iter().filter_map(|(k, _)| utilify_js_json::array_index(k.as_code_units()).map(|i| (i, k.clone()))).collect();
        idx.sort();
        let mut expected: Vec<JsString> = idx.into_iter().map(|(_, k)| k).collect();
        expected.extend(model.iter().filter(|(k, _)| utilify_js_json::array_index(k.as_code_units()).is_none()).map(|(k, _)| k.clone()));
        let es: Vec<JsString> = o.keys().cloned().collect();
        prop_assert_eq!(&es, &expected);
        let owned: Vec<JsString> = o.clone().into_iter().map(|(k, _)| k).collect();
        prop_assert_eq!(&owned, &expected);
        let via_mut: Vec<JsString> = o.iter_mut().map(|(k, _)| k.clone()).collect();
        prop_assert_eq!(via_mut, expected);
    }

    #[test]
    fn js_string_conversions(units in prop::collection::vec(any::<u16>(), 0..16), s in any::<String>()) {
        let js = JsString::from(units.clone());
        prop_assert_eq!(js.is_well_formed(), String::from_utf16(&units).is_ok());
        prop_assert_eq!(js.to_rust_string().ok(), String::from_utf16(&units).ok());
        prop_assert_eq!(js.to_string_lossy(), String::from_utf16_lossy(&units));
        let from_s = JsString::from(s.as_str());
        prop_assert_eq!(from_s.to_rust_string().unwrap(), s.clone());
        prop_assert!(from_s == s.as_str());
    }
}
