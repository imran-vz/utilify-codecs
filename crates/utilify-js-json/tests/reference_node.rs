//! Replays the Node.js reference fixtures written by
//! `tools/reference/js-json/generate.mjs` (JSON.parse results and error
//! messages, JSON.stringify output, Number.prototype.toString, String()).
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod common;

use common::*;
use utilify_js_json::{
    Indent, JsString, ParseOptions, Value, number_to_string, stringify, stringify_to_js_string,
};

#[test]
fn json_parse_matches_node() {
    let doc = load("parse.json");
    let mut failures = Vec::new();
    let mut n = 0;
    for case in cases(&doc) {
        n += 1;
        let input = str_field(case, "input").expect("input");
        let opts = ParseOptions::JSON_PARSE.max_depth(usize::MAX);
        let got = opts.parse_utf16(input.as_code_units());
        match (case.get("value"), str_field(case, "error")) {
            (Some(expected), _) => {
                let expected = from_typed(expected);
                match &got {
                    Ok(v) if same(v, &expected) => {}
                    _ => failures.push(format!("{input:?}: expected {expected:?}, got {got:?}")),
                }
            }
            (None, Some(message)) => match &got {
                Err(e) if e.js_message_utf16() == Some(message) => {}
                _ => failures.push(format!(
                    "{input:?}: expected error {message:?}, got {got:?}"
                )),
            },
            _ => panic!("bad case"),
        }
        // The UTF-8 entry point must agree whenever the input is valid UTF-16.
        if let Ok(text) = input.to_rust_string() {
            let got8 = opts.parse(&text);
            match (&got, &got8) {
                (Ok(a), Ok(b)) if same(a, b) => {}
                (Err(a), Err(b)) if a.js_message_utf16() == b.js_message_utf16() => {}
                _ => failures.push(format!("{input:?}: UTF-8 {got8:?} vs UTF-16 {got:?}")),
            }
        }
    }
    assert!(n > 5000, "only {n} cases");
    assert!(
        failures.is_empty(),
        "{} of {n} failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn strict_accepts_what_json_parse_accepts_except_documented_differences() {
    let doc = load("parse.json");
    for case in cases(&doc) {
        let input = str_field(case, "input").expect("input");
        let strict = ParseOptions::STRICT
            .max_depth(usize::MAX)
            .parse_utf16(input.as_code_units());
        let compat_ok = case.get("value").is_some();
        match strict {
            Ok(_) => assert!(
                compat_ok,
                "strict accepted {input:?} that JSON.parse rejects"
            ),
            Err(utilify_js_json::Error::Syntax { .. }) => {
                assert!(
                    !compat_ok,
                    "strict rejected {input:?} that JSON.parse accepts"
                )
            }
            // Documented differences: overflow to Infinity, raw lone surrogates.
            Err(utilify_js_json::Error::NumberOutOfRange { .. })
            | Err(utilify_js_json::Error::InvalidUnicode { .. }) => {}
            Err(e) => panic!("{input:?}: unexpected {e:?}"),
        }
    }
}

fn indent_of(t: &Value) -> Indent {
    let a = t.as_array().expect("indent");
    match a[0].as_js_string().expect("tag").to_string_lossy().as_str() {
        "n" => Indent::v8_spaces(f64_from_hex(a[1].as_js_string().expect("bits"))),
        _ => Indent::string(a[1].as_js_string().expect("gap").clone()),
    }
}

#[test]
fn json_stringify_matches_node() {
    let doc = load("stringify.json");
    let mut n = 0;
    for case in cases(&doc) {
        n += 1;
        let value = from_typed(case.get("value").expect("value"));
        let compact = str_field(case, "compact").expect("compact");
        assert_eq!(
            &JsString::from(stringify(&value)),
            compact,
            "compact {value:?}"
        );
        let indent = indent_of(case.get("indent").expect("indent"));
        let pretty = str_field(case, "pretty").expect("pretty");
        assert_eq!(
            &stringify_to_js_string(&value, &indent),
            pretty,
            "pretty {value:?} {indent:?}"
        );
        if let Some(s) = str_field(case, "to_string") {
            assert_eq!(&value.to_js_string(), s, "String({value:?})");
        }
        // Clone and equality agree with the original.
        let c = value.clone();
        assert!(same(&c, &value));
    }
    assert!(n >= 2500);
}

#[test]
fn number_to_string_matches_node() {
    let doc = load("numbers.json");
    let mut n = 0;
    for case in cases(&doc) {
        n += 1;
        let x = f64_from_hex(str_field(case, "bits").expect("bits"));
        let expected = str_field(case, "string").expect("string");
        assert_eq!(
            number_to_string(x),
            expected.to_string_lossy(),
            "bits {:016x}",
            x.to_bits()
        );
    }
    assert!(n >= 6000);
}

/// Long number tokens (zero runs of up to a million digits, compensating
/// exponents, range edges): `JSON.parse` values from Node.js. Tokens are
/// stored as parts: strings are literal, a number n means n `"0"`s.
#[test]
fn long_number_tokens_match_node() {
    let doc = load("number_tokens.json");
    let mut n = 0;
    for case in cases(&doc) {
        n += 1;
        let mut token = String::new();
        for part in case.get("parts").and_then(Value::as_array).expect("parts") {
            match part {
                Value::String(s) => token.push_str(&s.to_rust_string().expect("ascii")),
                Value::Number(z) => token.push_str(&"0".repeat(*z as usize)),
                _ => panic!("bad part"),
            }
        }
        let want = f64_from_hex(str_field(case, "value").expect("value"));
        let short = format!("{}… ({} bytes)", &token[..token.len().min(40)], token.len());
        let units = JsString::from(token.as_str());
        for got in [
            ParseOptions::JSON_PARSE.parse(&token),
            ParseOptions::JSON_PARSE.parse_bytes(token.as_bytes()),
            ParseOptions::JSON_PARSE.parse_utf16(units.as_code_units()),
        ] {
            match got {
                Ok(Value::Number(x)) => {
                    assert_eq!(
                        x.to_bits(),
                        want.to_bits(),
                        "{short}: got {x:e}, want {want:e}"
                    )
                }
                other => panic!("{short}: {other:?}"),
            }
        }
        match ParseOptions::STRICT.parse(&token) {
            Ok(Value::Number(x)) => assert_eq!(x.to_bits(), want.to_bits(), "strict {short}"),
            Err(utilify_js_json::Error::NumberOutOfRange { .. }) => {
                assert!(want.is_infinite(), "strict {short}")
            }
            other => panic!("strict {short}: {other:?}"),
        }
    }
    assert!(n >= 150, "only {n} cases");
}
