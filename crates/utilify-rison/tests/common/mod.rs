//! Test helpers: JSON text to `Value` without depending on the crate's
//! `serde_json` feature.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use utilify_rison::{Map, Value};

fn convert(j: serde_json::Value) -> Value {
    match j {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                Value::from(u)
            } else if let Some(i) = n.as_i64() {
                Value::from(i)
            } else {
                Value::from(n.as_f64().unwrap())
            }
        }
        serde_json::Value::String(s) => Value::String(s),
        serde_json::Value::Array(a) => a.into_iter().map(convert).collect(),
        serde_json::Value::Object(o) => {
            Value::Object(o.into_iter().map(|(k, v)| (k, convert(v))).collect::<Map>())
        }
    }
}

/// Parses JSON text into a `Value`.
pub fn json(text: &str) -> Value {
    convert(serde_json::from_str(text).expect("test JSON"))
}
