//! Differential test against the npm `rison` 0.1.1 package (the original
//! JavaScript implementation), replaying fixtures generated black-box by
//! `tools/reference/rison/gen.mjs`.
//!
//! The library accepts more than the specification's grammar (wider id
//! characters, any value as an object key, looser numbers), so only valid
//! Rison is compared:
//!
//! * **Decoding**: every text this crate's spec decoder accepts must decode
//!   to exactly the library's value. Texts containing `__proto__` are
//!   skipped: the library builds objects by JavaScript assignment, where that
//!   key replaces the prototype instead of creating a member.
//! * **Encoding**: wherever the library's output is valid Rison (this crate
//!   decodes it), this crate's encoder must produce the same text. Elsewhere
//!   the library writes ids the specification does not allow (`a;b`), which
//!   this crate quotes. JSON numbers that overflow to `±Infinity` (`1e400`)
//!   and strings with lone surrogates are outside the `Value` data model
//!   and are skipped.

//!
//! The fixtures hold lone surrogates, so they are read with `utilify-js-json`
//! (JavaScript semantics); the test needs the `utilify-js-json` feature.

#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic, deprecated)] // test code

use utilify_js_json::{JsString, Object, Value, json_parse, number_to_string, stringify};
use utilify_rison::{DecodeOptions, EncodeOptions, ErrorKind, Form};

fn load() -> Value {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reference.json"
    ))
    .expect("fixture file");
    utilify_js_json::parse(&text).expect("fixture JSON")
}

fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.as_object()
        .and_then(|o| o.get(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn js(v: &Value) -> &JsString {
    v.as_js_string().expect("string")
}

/// The generator's tagged form: numbers become "#" + String(n) ("#-0" for
/// negative zero), strings "$" + s, so -0 is exact.
fn tagged(v: &utilify_rison::Value) -> Value {
    tagged_js(&Value::from(v))
}

fn tagged_js(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            let s = if *n == 0.0 && n.is_sign_negative() {
                "-0".to_owned()
            } else {
                number_to_string(*n)
            };
            Value::from(format!("#{s}"))
        }
        Value::String(s) => {
            let mut t = JsString::from("$");
            t.push_js_str(s);
            Value::String(t)
        }
        Value::Array(a) => a.iter().map(tagged_js).collect(),
        Value::Object(o) => {
            let mut out = Object::new();
            for (k, v) in o.iter() {
                out.insert(k.clone(), tagged_js(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Rebuilds objects inserting keys in sorted order, so two objects with
/// the same members print the same.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(a) => a.iter().map(sorted).collect(),
        Value::Object(o) => {
            let mut entries: Vec<(&JsString, &Value)> = o.iter().collect();
            entries.sort_by(|a, b| a.0.as_code_units().cmp(b.0.as_code_units()));
            let mut out = Object::new();
            for (k, x) in entries {
                out.insert(k.clone(), sorted(x));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

const FORMS: [(&str, Form); 3] = [
    ("", Form::Rison),
    ("_object", Form::ORison),
    ("_array", Form::ARison),
];

#[test]
fn spec_valid_text_decodes_like_the_reference() {
    let doc = load();
    let cases = get(&doc, "decode").as_array().expect("cases");
    assert!(cases.len() > 5000, "{} cases", cases.len());
    let mut compared = 0;
    let mut failures = Vec::new();
    for case in cases.iter() {
        let Ok(input) = js(get(case, "input")).to_rust_string() else {
            continue; // a lone surrogate: not a Rust string
        };
        if input.contains("__proto__") {
            continue;
        }
        for (suffix, form) in FORMS {
            let Ok(got) = DecodeOptions::SPEC.form(form).decode(&input) else {
                continue; // not valid Rison
            };
            compared += 1;
            let want = get(case, &format!("decode{suffix}"));
            let ok = want
                .as_object()
                .and_then(|o| o.get("exact"))
                .is_some_and(|exact| {
                    // Compare by key set, not key order: `Map` is sorted.
                    let want =
                        utilify_js_json::parse(&js(exact).to_string_lossy()).expect("tagged");
                    stringify(&sorted(&tagged(&got))) == stringify(&sorted(&want))
                });
            if !ok {
                failures.push(format!("decode{suffix}({input:?}): want {want}, got {got}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures[..failures.len().min(40)].join("\n")
    );
    assert!(compared > 3000, "only {compared} spec-valid cases");
    eprintln!("decode: {compared} spec-valid cases compared");
}

#[test]
fn encoding_matches_the_reference_where_it_writes_valid_rison() {
    let doc = load();
    let cases = get(&doc, "encode").as_array().expect("cases");
    assert!(cases.len() > 2000, "{} cases", cases.len());
    let mut compared = 0;
    let mut failures = Vec::new();
    for case in cases.iter() {
        let json = js(get(case, "json")).to_rust_string().expect("JSON text");
        let Ok(js_value) = json_parse(&json) else {
            continue;
        };
        // Lone surrogates and numbers that overflow to infinity are outside
        // the Value data model.
        let Ok(value) = utilify_rison::Value::try_from(&js_value) else {
            continue;
        };
        for (suffix, form) in FORMS {
            let want = get(case, &format!("encode{suffix}"));
            let Some(out) = want.as_object().and_then(|o| o.get("output")) else {
                continue;
            };
            let Ok(out) = js(out).to_rust_string() else {
                continue; // a lone surrogate passed through
            };
            if DecodeOptions::SPEC.form(form).decode(&out).is_err() {
                continue; // the reference wrote an id the spec does not allow
            }
            let got = EncodeOptions::SPEC.form(form).encode(&value);
            if let Err(e) = &got {
                assert!(
                    matches!(e.kind(), ErrorKind::NotAnObject | ErrorKind::NotAnArray),
                    "{e:?}"
                );
            }
            compared += 1;
            if got.as_deref().ok() != Some(out.as_str()) {
                failures.push(format!("encode{suffix}({json}): want {out:?}, got {got:?}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures[..failures.len().min(40)].join("\n")
    );
    assert!(compared > 1500, "only {compared} spec-valid cases");
    eprintln!("encode: {compared} spec-valid cases compared");
}
