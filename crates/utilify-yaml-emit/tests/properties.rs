//! Property tests: the emitter never panics, and its output
//! loads back to the same value with saphyr.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod common;

use common::saphyr_load::{load, same};
use proptest::prelude::*;
use utilify_js_json::{Array, JsString, Object, Value};
use utilify_yaml_emit::{
    KeyOrder, MAX_INDENT, Options, QuoteStyle, Schema, to_yaml_into, to_yaml_with,
};

/// Characters that exercise the style decisions.
const CHARS: &[char] = &[
    'a',
    'b',
    'z',
    'Y',
    'e',
    'E',
    'x',
    'o',
    'n',
    '0',
    '1',
    '7',
    '9',
    ' ',
    ' ',
    ' ',
    '\n',
    '\n',
    '\t',
    '\r',
    '-',
    '?',
    ':',
    ',',
    '[',
    ']',
    '{',
    '}',
    '#',
    '&',
    '*',
    '!',
    '|',
    '>',
    '\'',
    '"',
    '%',
    '@',
    '`',
    '.',
    '_',
    '+',
    '~',
    '=',
    '<',
    '\\',
    'é',
    '😀',
    '\u{85}',
    '\u{a0}',
    '\u{2028}',
    '\u{feff}',
    '\u{3000}',
    '\u{0}',
    '\u{1}',
    '\u{7f}',
    '\u{fffe}',
    '\u{10ffff}',
];

fn string_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::collection::vec(prop::sample::select(CHARS), 0..12)
            .prop_map(|v| v.into_iter().collect()),
        prop::collection::vec(
            prop::sample::select(
                &[
                    "word",
                    " ",
                    "  ",
                    "\n",
                    "x",
                    "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
                    "- ",
                    "#",
                    "\n\n"
                ][..]
            ),
            0..40
        )
        .prop_map(|v| v.concat()),
        prop::sample::select(
            &[
                "yes",
                "no",
                "null",
                "~",
                "true",
                "0777",
                "0x1F",
                "1:20",
                "2001-12-14",
                ".inf",
                "1e3",
                "1_0",
                "++3",
                "+-96",
                "0x-3",
                "0o+7",
                "---",
                "...",
                "<<",
                "="
            ][..]
        )
        .prop_map(String::from),
        any::<String>(),
    ]
}

fn number_strategy() -> impl Strategy<Value = f64> {
    prop_oneof![
        any::<f64>(),
        (-1000i32..1000).prop_map(f64::from),
        prop::sample::select(
            &[
                0.0,
                -0.0,
                1e21,
                1e-7,
                0.1,
                f64::MAX,
                f64::MIN_POSITIVE,
                5e-324
            ][..]
        ),
    ]
}

fn value_strategy(lone_surrogates: bool) -> impl Strategy<Value = Value> {
    let string = move || {
        (string_strategy(), any::<bool>(), any::<u16>()).prop_map(move |(s, lone, unit)| {
            let mut j = JsString::from(s.as_str());
            if lone_surrogates && lone {
                j.push_code_unit(0xD800 | (unit & 0x7FF));
            }
            j
        })
    };
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        number_strategy().prop_map(Value::Number),
        string().prop_map(Value::String),
    ];
    leaf.prop_recursive(5, 64, 6, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(|v| Value::Array(Array::from(v))),
            prop::collection::vec((string(), inner), 0..6).prop_map(|entries| {
                let mut o = Object::new();
                for (k, v) in entries {
                    o.insert(k, v);
                }
                Value::Object(o)
            }),
        ]
    })
}

fn options_strategy() -> impl Strategy<Value = Options> {
    (
        1usize..12,
        prop::option::of(0usize..200),
        prop::option::of(0usize..4),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(indent, width, flow, y11, double, block, ecma)| {
            Options::YAML_1_2
                .indent(indent)
                .line_width(width)
                .flow_level(flow)
                .schema(if y11 {
                    Schema::Yaml11Safe
                } else {
                    Schema::Core
                })
                .quote_style(if double {
                    QuoteStyle::Double
                } else {
                    QuoteStyle::Single
                })
                .block_scalars(block)
                .key_order(if ecma {
                    KeyOrder::EcmaScript
                } else {
                    KeyOrder::Insertion
                })
        })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn never_panics(v in value_strategy(true), opts in options_strategy()) {
        let out = to_yaml_with(&v, &opts).expect("within the depth limit");
        prop_assert!(out.ends_with('\n'));
        let mut buf = String::from("prefix");
        to_yaml_into(&mut buf, &v, &opts).expect("emits");
        prop_assert_eq!(&buf[6..], out.as_str());
    }

    #[test]
    fn round_trips_through_saphyr(v in value_strategy(false), opts in options_strategy()) {
        let yaml = to_yaml_with(&v, &opts).expect("emits");
        let back = load(&yaml).map_err(|e| TestCaseError::fail(format!("{e}\n{yaml:?}")))?;
        prop_assert!(same(&v, &back, opts.get_key_order() == KeyOrder::Insertion), "{v}\n{yaml:?}\n{back}");
    }

    #[test]
    fn any_indent_is_an_error_or_valid(indent in any::<usize>(), v in value_strategy(true)) {
        let r = to_yaml_with(&v, &Options::YAML_1_2.indent(indent));
        prop_assert_eq!(r.is_ok(), (1..=MAX_INDENT).contains(&indent));
    }

    #[test]
    fn depth_limit_is_an_error_not_a_panic(depth in 1usize..40, limit in 0usize..40, flow in any::<bool>()) {
        let mut v = Value::Null;
        for i in 0..depth {
            v = if i % 2 == 0 { Value::Array(Array::from(vec![v])) } else {
                let mut o = Object::new();
                o.insert("k", v);
                Value::Object(o)
            };
        }
        let opts = Options::YAML_1_2.max_depth(limit).flow_level(flow.then_some(0));
        let r = to_yaml_with(&v, &opts);
        prop_assert_eq!(r.is_ok(), depth <= limit);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 20000, ..ProptestConfig::default() })]

    /// JSON numbers are written as ECMAScript prints them (the crate's own
    /// formatter, checked against `utilify_js_json::number_to_string`).
    #[test]
    fn json_numbers_match_ecmascript_formatting(bits in any::<u64>(), small in -1e6f64..1e6) {
        for x in [f64::from_bits(bits), small, small.round()] {
            if !x.is_finite() || (x == 0.0 && x.is_sign_negative()) {
                continue;
            }
            let want = format!("{}\n", utilify_js_json::number_to_string(x));
            prop_assert_eq!(to_yaml_with(&Value::Number(x), &Options::YAML_1_2).unwrap(), want);
        }
    }
}
