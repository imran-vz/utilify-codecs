//! `serde_json` conversions (feature `serde_json`).

use alloc::string::String;
use alloc::vec::Vec;

use serde_json::{Map, Number, Value as JValue};

use super::{Build, Source, SourceKind, ToJsonOptions, js_number_to_string};
use crate::{Error, Result, amf0, amf3};

pub(crate) struct SerdeJson;

/// Largest magnitude below which every integer is a double (2^53).
const EXACT: f64 = 9_007_199_254_740_992.0;

fn number(n: f64) -> JValue {
    if (-EXACT..=EXACT).contains(&n) && (n as i64) as f64 == n {
        // Integral: an integer, as `JSON.stringify` prints it (-0 is 0).
        return JValue::Number(Number::from(n as i64));
    }
    Number::from_f64(n).map_or(JValue::Null, JValue::Number)
}

impl Build for SerdeJson {
    type V = JValue;
    type Obj = Map<String, JValue>;

    fn null() -> JValue {
        JValue::Null
    }

    fn boolean(b: bool) -> JValue {
        JValue::Bool(b)
    }

    fn number(n: f64) -> JValue {
        number(n)
    }

    fn string(s: &str) -> JValue {
        JValue::String(s.into())
    }

    fn array(items: Vec<JValue>) -> JValue {
        JValue::Array(items)
    }

    fn object(_capacity: usize) -> Map<String, JValue> {
        Map::new()
    }

    fn insert(o: &mut Map<String, JValue>, key: &str, v: JValue) {
        o.insert(key.into(), v);
    }

    fn finish(o: Map<String, JValue>) -> JValue {
        JValue::Object(o)
    }

    fn js_string_len(v: &JValue) -> usize {
        let mut n = 0usize;
        js_string_walk(v, &mut |s| n = n.saturating_add(s.len()));
        n
    }

    fn max_depth(options: &ToJsonOptions) -> usize {
        options.serde_json_max_depth
    }

    fn dismantle(values: Vec<JValue>) {
        dismantle(values);
    }

    fn js_string(v: &JValue) -> String {
        let mut out = String::new();
        js_string_walk(v, &mut |s| out.push_str(s));
        out
    }
}

/// Drops `serde_json` values without recursion (their own drop recurses).
fn dismantle(mut stack: Vec<JValue>) {
    while let Some(v) = stack.pop() {
        match v {
            JValue::Array(items) => stack.extend(items),
            JValue::Object(map) => stack.extend(map.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// The pieces of `String(v)` (JavaScript `ToString`; arrays are
/// `join(",")` with `null` elements empty), iteratively.
fn js_string_walk(v: &JValue, emit: &mut dyn FnMut(&str)) {
    fn scalar(v: &JValue, emit: &mut dyn FnMut(&str)) {
        match v {
            JValue::Null => emit("null"),
            JValue::Bool(b) => emit(if *b { "true" } else { "false" }),
            JValue::Number(n) => emit(&js_number_to_string(n.as_f64().unwrap_or(f64::NAN))),
            JValue::String(s) => emit(s),
            JValue::Object(_) => emit("[object Object]"),
            JValue::Array(_) => {}
        }
    }
    let JValue::Array(root) = v else {
        return scalar(v, emit);
    };
    let mut stack = vec![(root.iter(), true)];
    while let Some((top, first)) = stack.last_mut() {
        let Some(item) = top.next() else {
            stack.pop();
            continue;
        };
        if *first {
            *first = false;
        } else {
            emit(",");
        }
        match item {
            JValue::Null => {}
            JValue::Array(inner) => stack.push((inner.iter(), true)),
            other => scalar(other, emit),
        }
    }
}

impl Source for JValue {
    fn kind(&self) -> SourceKind<'_, Self> {
        match self {
            JValue::Null => SourceKind::Null,
            JValue::Bool(b) => SourceKind::Bool(*b),
            JValue::Number(n) => SourceKind::Number(n.as_f64().unwrap_or(f64::NAN)),
            JValue::String(s) => SourceKind::String(Ok(s.clone())),
            JValue::Array(a) => SourceKind::Array(a.iter().collect()),
            JValue::Object(o) => {
                SourceKind::Object(o.iter().map(|(k, v)| (Ok(k.clone()), v)).collect())
            }
        }
    }
}

/// Converts an AMF 0 value to `serde_json`, with [`ToJsonOptions::DEFAULT`].
///
/// ```
/// use utilify_amf::{amf0, json};
///
/// let v = amf0::decode(b"\x03\x00\x01a\x00\x3F\xF0\0\0\0\0\0\0\x00\x00\x09")?;
/// assert_eq!(json::amf0_to_serde_json(&v)?, serde_json::json!({"a": 1}));
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn amf0_to_serde_json(value: &amf0::Value) -> Result<JValue> {
    amf0_to_serde_json_with(value, &ToJsonOptions::DEFAULT)
}

/// Converts an AMF 0 value to `serde_json`.
pub fn amf0_to_serde_json_with(value: &amf0::Value, options: &ToJsonOptions) -> Result<JValue> {
    super::amf0_to::<SerdeJson>(value, options)
}

/// Converts an AMF 3 value to `serde_json`, with [`ToJsonOptions::DEFAULT`].
pub fn amf3_to_serde_json(value: &amf3::Value) -> Result<JValue> {
    amf3_to_serde_json_with(value, &ToJsonOptions::DEFAULT)
}

/// Converts an AMF 3 value to `serde_json`.
pub fn amf3_to_serde_json_with(value: &amf3::Value, options: &ToJsonOptions) -> Result<JValue> {
    super::amf3_to::<SerdeJson>(value, options)
}

/// Converts `serde_json` to an AMF 0 value (see the [module](super)).
///
/// ```
/// use utilify_amf::{amf0, json};
///
/// let v = json::amf0_from_serde_json(&serde_json::json!({"a": [true]}));
/// assert_eq!(amf0::encode(&v)?, b"\x03\x00\x01a\x0A\0\0\0\x01\x01\x01\x00\x00\x09");
/// # Ok::<(), utilify_amf::Error>(())
/// ```
#[must_use]
pub fn amf0_from_serde_json(value: &JValue) -> amf0::Value {
    // serde_json strings are UTF-8, so the conversion cannot fail.
    super::to_amf0(value).unwrap_or_default()
}

/// Converts `serde_json` to an AMF 3 value (see the [module](super)).
#[must_use]
pub fn amf3_from_serde_json(value: &JValue) -> amf3::Value {
    super::to_amf3(value).unwrap_or_default()
}

/// [`amf0_to_serde_json`].
impl TryFrom<&amf0::Value> for JValue {
    type Error = Error;

    fn try_from(value: &amf0::Value) -> Result<Self> {
        amf0_to_serde_json(value)
    }
}

/// [`amf3_to_serde_json`].
impl TryFrom<&amf3::Value> for JValue {
    type Error = Error;

    fn try_from(value: &amf3::Value) -> Result<Self> {
        amf3_to_serde_json(value)
    }
}

/// [`amf0_from_serde_json`].
impl From<&JValue> for amf0::Value {
    fn from(value: &JValue) -> Self {
        amf0_from_serde_json(value)
    }
}

/// [`amf3_from_serde_json`].
impl From<&JValue> for amf3::Value {
    fn from(value: &JValue) -> Self {
        amf3_from_serde_json(value)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn round_trips_and_mapping() {
        let j = json!({"list": [1, 2.5, "x", null, true, {"": 1}], "ok": false, "n": -0.0});
        let a3 = amf3_from_serde_json(&j);
        let back = amf3_to_serde_json(&amf3::decode(&amf3::encode(&a3).unwrap()).unwrap()).unwrap();
        assert_eq!(
            back,
            json!({"list": [1, 2.5, "x", null, true, {"": 1}], "ok": false, "n": 0})
        );
        let a0 = amf0_from_serde_json(&j);
        assert_eq!(
            serde_json::Value::try_from(&a0).unwrap()["list"][1],
            json!(2.5)
        );
    }

    #[test]
    fn dictionary_keys_are_js_strings() {
        let d = amf3::Value::Dictionary(amf3::Dictionary {
            weak_keys: false,
            entries: vec![
                (amf3::Value::Double(1.5), amf3::Value::Null),
                (amf3::Value::Double(1e21), amf3::Value::Null),
                (amf3::Value::Boolean(true), amf3::Value::Null),
                (
                    amf3::Value::from(vec![
                        amf3::Value::Integer(1),
                        amf3::Value::Null,
                        amf3::Value::from("x"),
                    ]),
                    amf3::Value::Null,
                ),
            ],
        });
        let j = amf3_to_serde_json(&d).unwrap();
        let keys: Vec<&str> = j.as_object().unwrap().keys().map(String::as_str).collect();
        for k in ["1.5", "1e+21", "true", "1,,x"] {
            assert!(keys.contains(&k), "{keys:?}");
        }
        let budget = ToJsonOptions::DEFAULT.max_string_bytes(3 + 5 + 4 + 3);
        assert!(amf3_to_serde_json_with(&d, &budget).is_err());
        let budget = ToJsonOptions::DEFAULT.max_string_bytes(3 + 5 + 4 + 4 + 1);
        assert!(amf3_to_serde_json_with(&d, &budget).is_ok());
    }
}
