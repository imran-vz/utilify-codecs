//! Loading emitted YAML back with the `saphyr` crate (a YAML 1.2 parser
//! using the core schema) and comparing with the original value.

use saphyr::{LoadableYamlNode, Scalar, Yaml};
use utilify_js_json::{JsString, Object, Value};

/// Parses `yaml` (one document) into a [`Value`].
pub fn load(yaml: &str) -> Result<Value, String> {
    let docs = Yaml::load_from_str(yaml).map_err(|e| format!("saphyr: {e}"))?;
    if docs.len() != 1 {
        return Err(format!("expected one document, got {}", docs.len()));
    }
    convert(&docs[0])
}

fn convert(y: &Yaml<'_>) -> Result<Value, String> {
    // Recursive: the test inputs are shallow.
    Ok(match y {
        Yaml::Value(Scalar::Null) => Value::Null,
        Yaml::Value(Scalar::Boolean(b)) => Value::Bool(*b),
        Yaml::Value(Scalar::Integer(i)) => Value::Number(*i as f64),
        Yaml::Value(Scalar::FloatingPoint(f)) => Value::Number(f.into_inner()),
        Yaml::Value(Scalar::String(s)) => Value::String(JsString::from(s.as_ref())),
        Yaml::Sequence(items) => {
            let mut a = utilify_js_json::Array::new();
            for item in items {
                a.push(convert(item)?);
            }
            Value::Array(a)
        }
        Yaml::Mapping(map) => {
            let mut o = Object::new();
            for (k, v) in map {
                let Yaml::Value(Scalar::String(key)) = k else {
                    return Err(format!("non-string key {k:?}"));
                };
                if o.insert(JsString::from(key.as_ref()), convert(v)?)
                    .is_some()
                {
                    return Err(format!("duplicate key {key:?}"));
                }
            }
            Value::Object(o)
        }
        other => return Err(format!("unexpected node {other:?}")),
    })
}

/// Structural equality that also distinguishes `-0` from `0`, treats NaN as
/// equal to NaN, and (with `ordered`) requires the same key order.
pub fn same(a: &Value, b: &Value, ordered: bool) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
        }
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| same(p, q, ordered))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && if ordered {
                    x.iter_insertion_order()
                        .zip(y.iter_insertion_order())
                        .all(|((k1, v1), (k2, v2))| k1 == k2 && same(v1, v2, ordered))
                } else {
                    x.iter()
                        .all(|(k, v)| y.get(k).is_some_and(|w| same(v, w, ordered)))
                }
        }
        _ => false,
    }
}

/// Whether every string in `v` is valid Unicode (no lone surrogates), so
/// that a YAML parser producing Rust strings can represent it.
pub fn well_formed(v: &Value) -> bool {
    match v {
        Value::String(s) => s.is_well_formed(),
        Value::Array(a) => a.iter().all(well_formed),
        Value::Object(o) => o.iter().all(|(k, v)| k.is_well_formed() && well_formed(v)),
        _ => true,
    }
}
