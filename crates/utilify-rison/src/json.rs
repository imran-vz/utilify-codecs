//! Conversions between [`Value`] and `serde_json::Value` (feature
//! `serde_json`). Rison's data model is JSON's, so the mapping is one to
//! one, apart from integers beyond 64 bits, which `serde_json::Value`
//! cannot hold. Both directions are iterative.
//!
//! `serde_json::Value` itself clones, drops and prints recursively, so
//! [`Value`] → `serde_json::Value` refuses trees deeper than
//! [`SERDE_JSON_MAX_DEPTH`] (128, `serde_json`'s own parser limit); the
//! other direction consumes the tree iteratively and accepts any depth.

use alloc::collections::btree_map;
use alloc::string::String;
use alloc::vec::Vec;

use serde_json::Value as Json;

use crate::{Array, Error, ErrorKind, Map, Number, Value};

/// The deepest [`Value`] that converts to `serde_json::Value`: 128 nested
/// arrays and objects, `serde_json`'s own recursion limit, so the result is
/// safe to drop and print on a small stack.
pub const SERDE_JSON_MAX_DEPTH: usize = 128;

enum ToJson {
    Array(alloc::vec::IntoIter<Value>, Vec<Json>),
    Object(
        btree_map::IntoIter<String, Value>,
        serde_json::Map<String, Json>,
        Option<String>,
    ),
}

fn number_to_json(n: Number) -> Json {
    if let Some(u) = n.as_u64() {
        Json::from(u)
    } else if let Some(i) = n.as_i64() {
        Json::from(i)
    } else {
        // Floats only: wide integers were rejected by the pre-check.
        serde_json::Number::from_f64(n.as_f64()).map_or(Json::Null, Json::Number)
    }
}

impl TryFrom<Value> for Json {
    type Error = Error;

    /// Converts without recursion. Integers stay integers and floats become
    /// `serde_json` floats. Fails, before converting anything, with
    /// [`ErrorKind::NumberOutOfRange`] for an integer outside `i64` /
    /// `u64` (rather than rounding it, as the serde path does too) and with
    /// [`ErrorKind::DepthLimitExceeded`] beyond [`SERDE_JSON_MAX_DEPTH`].
    ///
    /// ```
    /// let v: utilify_rison::Value = "(a:!(1,-2,0.5,x),b:!n)".parse()?;
    /// let j = serde_json::Value::try_from(v)?;
    /// assert_eq!(j, serde_json::json!({"a": [1, -2, 0.5, "x"], "b": null}));
    ///
    /// let wide: utilify_rison::Value = "18446744073709551617".parse()?;
    /// assert!(serde_json::Value::try_from(wide).is_err());
    /// # Ok::<(), utilify_rison::Error>(())
    /// ```
    fn try_from(v: Value) -> Result<Json, Error> {
        crate::encode::check_tree(&v, SERDE_JSON_MAX_DEPTH, |n| {
            if n.is_f64() || n.is_u64() || n.is_i64() {
                Ok(())
            } else {
                Err(Error::new(ErrorKind::NumberOutOfRange))
            }
        })?;
        let mut stack: Vec<ToJson> = Vec::new();
        let mut next = v;
        loop {
            // Convert `next`: a leaf is done; a container opens a frame.
            let mut done = match next {
                Value::Null => Some(Json::Null),
                Value::Bool(b) => Some(Json::Bool(b)),
                Value::Number(n) => Some(number_to_json(n)),
                Value::String(s) => Some(Json::String(s)),
                Value::Array(a) => {
                    let items = a.into_vec();
                    let out = Vec::with_capacity(items.len());
                    stack.push(ToJson::Array(items.into_iter(), out));
                    None
                }
                Value::Object(m) => {
                    stack.push(ToJson::Object(
                        m.into_inner().into_iter(),
                        serde_json::Map::new(),
                        None,
                    ));
                    None
                }
            };
            // Hand finished values up, and find the next child to convert.
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(done.unwrap_or(Json::Null));
                };
                if let Some(d) = done.take() {
                    match top {
                        ToJson::Array(_, out) => out.push(d),
                        ToJson::Object(_, out, key) => {
                            out.insert(key.take().unwrap_or_default(), d);
                        }
                    }
                }
                let child = match top {
                    ToJson::Array(it, _) => it.next(),
                    ToJson::Object(it, _, key) => it.next().map(|(k, v)| {
                        *key = Some(k);
                        v
                    }),
                };
                match child {
                    Some(c) => {
                        next = c;
                        break;
                    }
                    None => {
                        done = match stack.pop() {
                            Some(ToJson::Array(_, out)) => Some(Json::Array(out)),
                            Some(ToJson::Object(_, out, _)) => Some(Json::Object(out)),
                            None => None,
                        };
                    }
                }
            }
        }
    }
}

enum FromJson {
    Array(alloc::vec::IntoIter<Json>, Vec<Value>),
    Object(
        serde_json::map::IntoIter,
        alloc::collections::BTreeMap<String, Value>,
        Option<String>,
    ),
}

fn number_from_json(n: &serde_json::Number) -> Value {
    if let Some(u) = n.as_u64() {
        Value::from(u)
    } else if let Some(i) = n.as_i64() {
        Value::from(i)
    } else {
        // With serde_json's `arbitrary_precision`, an integer beyond 64
        // bits is kept exactly when it fits 128 bits.
        let text = alloc::string::ToString::to_string(n);
        if !text.contains(['.', 'e', 'E']) {
            if let Ok(i) = text.parse::<i128>() {
                return Value::Number(Number::from(i));
            }
            if let Ok(u) = text.parse::<u128>() {
                return Value::Number(Number::from(u));
            }
        }
        n.as_f64().map_or(Value::Null, Value::from)
    }
}

impl From<Json> for Value {
    /// Converts without recursion, consuming the `serde_json` tree (so it
    /// is never dropped recursively). Integers stay exact (beyond 64 bits
    /// with `serde_json`'s `arbitrary_precision`, up to 128 bits); a number
    /// that is none of these nor a finite `f64` becomes `!n`.
    ///
    /// ```
    /// let v = utilify_rison::Value::from(serde_json::json!({"q": "a b", "n": [1, 2.5]}));
    /// assert_eq!(v.to_string(), "(n:!(1,2.5),q:'a b')");
    /// ```
    fn from(j: Json) -> Value {
        let mut stack: Vec<FromJson> = Vec::new();
        let mut next = j;
        loop {
            let mut done = match next {
                Json::Null => Some(Value::Null),
                Json::Bool(b) => Some(Value::Bool(b)),
                Json::Number(n) => Some(number_from_json(&n)),
                Json::String(s) => Some(Value::String(s)),
                Json::Array(items) => {
                    let out = Vec::with_capacity(items.len());
                    stack.push(FromJson::Array(items.into_iter(), out));
                    None
                }
                Json::Object(m) => {
                    stack.push(FromJson::Object(
                        m.into_iter(),
                        alloc::collections::BTreeMap::new(),
                        None,
                    ));
                    None
                }
            };
            loop {
                let Some(top) = stack.last_mut() else {
                    return done.unwrap_or(Value::Null);
                };
                if let Some(d) = done.take() {
                    match top {
                        FromJson::Array(_, out) => out.push(d),
                        FromJson::Object(_, out, key) => {
                            out.insert(key.take().unwrap_or_default(), d);
                        }
                    }
                }
                let child = match top {
                    FromJson::Array(it, _) => it.next(),
                    FromJson::Object(it, _, key) => it.next().map(|(k, v)| {
                        *key = Some(k);
                        v
                    }),
                };
                match child {
                    Some(c) => {
                        next = c;
                        break;
                    }
                    None => {
                        done = match stack.pop() {
                            Some(FromJson::Array(_, out)) => Some(Value::Array(Array::from(out))),
                            Some(FromJson::Object(_, out, _)) => {
                                Some(Value::Object(Map::from(out)))
                            }
                            None => None,
                        };
                    }
                }
            }
        }
    }
}
