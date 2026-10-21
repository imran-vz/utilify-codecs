//! Work stays linear in the input size (these would take minutes if any
//! step were quadratic).
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::{Array, JsString, Object, Value};
use utilify_yaml_emit::{Options, to_yaml_with};

fn s(text: &str) -> Value {
    Value::String(JsString::from(text))
}

#[test]
fn long_strings() {
    let words = "lorem ipsum dolor ".repeat(200_000);
    let out = to_yaml_with(&s(&words), &Options::YAML_1_2).expect("emits");
    assert!(out.starts_with(">\n") || out.starts_with(">-\n"));
    assert!(out.lines().all(|l| l.len() <= 80));

    let unbreakable = "x".repeat(3_000_000);
    assert_eq!(
        to_yaml_with(&s(&unbreakable), &Options::YAML_1_2)
            .expect("emits")
            .len(),
        3_000_001
    );

    let mut mixed = "ab ".repeat(1000);
    mixed.push_str(&"y".repeat(2_000_000));
    mixed.push_str(" z");
    let out = to_yaml_with(&s(&mixed), &Options::YAML_1_1_SAFE).expect("emits");
    assert!(out.starts_with(">-\n"));

    let lines = "a line\n".repeat(300_000);
    let out = to_yaml_with(&s(&lines), &Options::YAML_1_2).expect("emits");
    assert!(out.starts_with("|\n"));
    let in_flow = Value::Array(Array::from(vec![s(&lines)]));
    let out = to_yaml_with(&in_flow, &Options::YAML_1_2.flow_level(Some(0))).expect("emits");
    assert!(out.starts_with("[\"a line\\n"));

    let spaces = format!("a{}b", " ".repeat(2_000_000));
    to_yaml_with(&s(&spaces), &Options::YAML_1_2).expect("emits");
}

#[test]
fn wide_collections() {
    let mut o = Object::new();
    for i in 0..200_000 {
        o.insert(
            format!("key {i}"),
            Value::Array(Array::from(vec![Value::Number(i as f64), s("yes")])),
        );
    }
    let out = to_yaml_with(&Value::Object(o), &Options::YAML_1_1_SAFE).expect("emits");
    assert_eq!(out.lines().count(), 600_000);
}
