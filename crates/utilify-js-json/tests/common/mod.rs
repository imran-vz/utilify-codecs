//! Shared helpers for the fixture tests.
#![allow(dead_code)]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::path::PathBuf;

use utilify_js_json::{JsString, Object, Value, parse};

pub fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

/// Loads a fixture file (parsed with this crate's strict parser).
pub fn load(name: &str) -> Value {
    let text = std::fs::read_to_string(fixture_path(name)).expect("fixture readable");
    parse(&text).expect("fixture is valid JSON")
}

pub fn cases(doc: &Value) -> &[Value] {
    doc.get("cases")
        .and_then(Value::as_array)
        .expect("cases")
        .as_slice()
}

pub fn str_field<'a>(case: &'a Value, key: &str) -> Option<&'a JsString> {
    case.get(key).and_then(Value::as_js_string)
}

pub fn f64_from_hex(h: &JsString) -> f64 {
    let s = h.to_rust_string().expect("hex");
    f64::from_bits(u64::from_str_radix(&s, 16).expect("hex bits"))
}

/// Typed tree (see the generator) → Value.
pub fn from_typed(t: &Value) -> Value {
    let a = t.as_array().expect("typed node");
    let tag = a[0].as_js_string().expect("tag").to_string_lossy();
    match tag.as_str() {
        "z" => Value::Null,
        "b" => Value::Bool(a[1].as_bool().expect("bool")),
        "n" => Value::Number(f64_from_hex(a[1].as_js_string().expect("bits"))),
        "s" => Value::String(a[1].as_js_string().expect("str").clone()),
        "a" => a[1]
            .as_array()
            .expect("items")
            .iter()
            .map(from_typed)
            .collect(),
        "o" => {
            let mut o = Object::new();
            for m in a[1].as_array().expect("members").iter() {
                let m = m.as_array().expect("member");
                o.insert(m[0].as_js_string().expect("key").clone(), from_typed(&m[1]));
            }
            Value::Object(o)
        }
        other => panic!("bad tag {other}"),
    }
}

/// Exact equality: numbers by bits (so -0 and NaN are checked), objects by
/// ECMAScript order.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan())
        }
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
