//! RFC 8949 §6 for `serde_json::Value`.
//!
//! The results do not depend on serde_json's optional features
//! (`preserve_order`, `arbitrary_precision`), except for the order of
//! object members, which follows `serde_json::Map`.

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

use serde_json::{Map as JsonMap, Number as JsonNumber, Value as Json};

use super::{FromJsonOptions, Number, Sink, Source, ToJsonOptions, View};
use crate::error::{Error, ErrorKind};
use crate::value::Value;

struct Sj;

impl Sink for Sj {
    type Json = Json;
    type Object = JsonMap<String, Json>;

    fn null() -> Json {
        Json::Null
    }
    fn bool(b: bool) -> Json {
        Json::Bool(b)
    }
    fn integer(v: i128, exact: bool) -> Result<Json, Error> {
        if let Ok(u) = u64::try_from(v) {
            return Ok(Json::Number(u.into()));
        }
        if let Ok(i) = i64::try_from(v) {
            return Ok(Json::Number(i.into()));
        }
        if exact {
            return Err(Error::without_offset(ErrorKind::InexactInteger));
        }
        Ok(JsonNumber::from_f64(v as f64).map_or(Json::Null, Json::Number))
    }
    fn float(f: f64) -> Json {
        JsonNumber::from_f64(f).map_or(Json::Null, Json::Number)
    }
    fn string(s: String) -> Json {
        Json::String(s)
    }
    fn array(items: Vec<Json>) -> Json {
        Json::Array(items)
    }
    fn object(_capacity: usize) -> Self::Object {
        JsonMap::new()
    }
    fn contains(o: &Self::Object, key: &str) -> bool {
        o.contains_key(key)
    }
    fn insert(o: &mut Self::Object, key: String, v: Json) -> Option<Json> {
        o.insert(key, v)
    }
    fn finish_object(o: Self::Object) -> Json {
        Json::Object(o)
    }
    fn to_text(j: &Json) -> String {
        to_text(j)
    }
    fn dismantle(j: Json) {
        dismantle(j);
    }
}

/// Drops a `serde_json::Value` without recursion (its own `Drop`
/// recurses).
pub(crate) fn dismantle(j: Json) {
    let mut stack = vec![j];
    while let Some(v) = stack.pop() {
        match v {
            Json::Array(items) => stack.extend(items),
            Json::Object(map) => stack.extend(map.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Compact JSON text, without recursion, with object members sorted by
/// name (so the text does not depend on `preserve_order`).
fn to_text(j: &Json) -> String {
    enum Task<'a> {
        Value(&'a Json),
        Lit(&'static str),
        Key(&'a str),
    }
    let mut out = String::new();
    let mut tasks = vec![Task::Value(j)];
    while let Some(t) = tasks.pop() {
        match t {
            Task::Lit(s) => out.push_str(s),
            Task::Key(k) => {
                push_json_string(&mut out, k);
                out.push(':');
            }
            Task::Value(v) => match v {
                Json::Null => out.push_str("null"),
                Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                Json::Number(n) => out.push_str(&n.to_string()),
                Json::String(s) => push_json_string(&mut out, s),
                Json::Array(a) => {
                    out.push('[');
                    tasks.push(Task::Lit("]"));
                    for (i, item) in a.iter().enumerate().rev() {
                        tasks.push(Task::Value(item));
                        if i > 0 {
                            tasks.push(Task::Lit(","));
                        }
                    }
                }
                Json::Object(m) => {
                    out.push('{');
                    tasks.push(Task::Lit("}"));
                    let mut entries: Vec<(&String, &Json)> = m.iter().collect();
                    entries.sort_by(|a, b| a.0.cmp(b.0));
                    for (i, (k, v)) in entries.into_iter().enumerate().rev() {
                        tasks.push(Task::Value(v));
                        tasks.push(Task::Key(k));
                        if i > 0 {
                            tasks.push(Task::Lit(","));
                        }
                    }
                }
            },
        }
    }
    out
}

fn number(n: &JsonNumber) -> Number {
    // `-0` is the float -0 (§6.2), whatever serde_json's
    // `arbitrary_precision` feature makes of it.
    if (n.as_u64() == Some(0) || n.as_i64() == Some(0)) && n.to_string().starts_with('-') {
        return Number::Float(-0.0);
    }
    if let Some(u) = n.as_u64() {
        return Number::Unsigned(u);
    }
    if let Some(i) = n.as_i64() {
        return Number::Signed(i);
    }
    match n.as_f64() {
        Some(f) if f.is_finite() => Number::Float(f),
        _ => Number::Unsupported,
    }
}

impl Source for Json {
    fn view(&self) -> View<'_, Json> {
        match self {
            Json::Null => View::Null,
            Json::Bool(b) => View::Bool(*b),
            Json::Number(n) => View::Number(number(n)),
            Json::String(s) => View::String(Ok(s.clone())),
            Json::Array(a) => View::Array(a.iter().collect()),
            Json::Object(o) => View::Object(o.iter().map(|(k, v)| (Ok(k.clone()), v)).collect()),
        }
    }
}

/// Converts a CBOR value to a `serde_json::Value` (RFC 8949 §6.1).
///
/// Integers that fit `i64` or `u64` stay exact; others become doubles (or
/// fail with [`ToJsonOptions::exact_integers`]). Object members follow
/// `serde_json`'s map order (sorted unless its `preserve_order` feature is
/// on). Partial results are taken apart without recursion, but dropping a
/// deeply nested result is up to the caller: `serde_json::Value`'s `Drop`
/// recurses.
///
/// ```
/// use utilify_cbor::json::{to_serde_json, ToJsonOptions};
/// use utilify_cbor::decode;
///
/// // {1: h'0102', "b": [18446744073709551615, -1.5]}
/// let v = decode(&[0xa2, 0x01, 0x42, 1, 2, 0x61, b'b', 0x82, 0x1b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xf9, 0xbe, 0x00])?;
/// let j = to_serde_json(&v, &ToJsonOptions::RFC8949)?;
/// assert_eq!(j["b"][0], serde_json::json!(u64::MAX));
/// assert_eq!(j["1"], "AQI");
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn to_serde_json(value: &Value, opts: &ToJsonOptions) -> Result<Json, Error> {
    super::to_json::<Sj>(value, opts, true)
}

/// Converts a `serde_json::Value` to CBOR (RFC 8949 §6.2). Integers within
/// the [`IntegerRange`](super::IntegerRange) become CBOR integers (exactly);
/// other numbers become floats; `-0` stays the float -0; numbers outside
/// the binary64 range (possible with serde_json's `arbitrary_precision`)
/// fail with [`ErrorKind::Unsupported`]. Map entries follow the iteration
/// order of `serde_json::Map` (sorted by key, or insertion order with
/// serde_json's `preserve_order` feature); use a deterministic encoding
/// (§4.2) when the bytes must not depend on it.
///
/// ```
/// use utilify_cbor::json::{from_serde_json, FromJsonOptions, IntegerRange};
///
/// let j: serde_json::Value = serde_json::from_str(r#"[1, 1.5, 9007199254740993]"#).unwrap();
/// let v = from_serde_json(&j, &FromJsonOptions::RFC8949)?;
/// assert_eq!(v.to_string(), "[1, 1.5, 9007199254740992.0]");
/// let v = from_serde_json(&j, &FromJsonOptions::RFC8949.integers(IntegerRange::U64))?;
/// assert_eq!(v.to_string(), "[1, 1.5, 9007199254740993]");
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn from_serde_json(json: &Json, opts: &FromJsonOptions) -> Result<Value, Error> {
    super::from_json(json, opts)
}

impl TryFrom<&Value> for Json {
    type Error = Error;

    /// [`to_serde_json`] with [`ToJsonOptions::RFC8949`].
    fn try_from(v: &Value) -> Result<Json, Error> {
        to_serde_json(v, &ToJsonOptions::RFC8949)
    }
}

impl TryFrom<&Json> for Value {
    type Error = Error;

    /// [`from_serde_json`] with [`FromJsonOptions::RFC8949`].
    fn try_from(j: &Json) -> Result<Value, Error> {
        from_serde_json(j, &FromJsonOptions::RFC8949)
    }
}
