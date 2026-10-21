//! Conversions to and from [`serde_json::Value`] (feature `serde_json`).
//!
//! The two value models differ, so the conversions are lossless only where
//! both can represent the same thing:
//!
//! | This crate → `serde_json` | |
//! |---|---|
//! | integer-valued numbers within ±2^53 (not `-0`) | `i64` numbers |
//! | other finite numbers, including `-0` | `f64` numbers (`-0.0` kept) |
//! | `NaN`, `±Infinity` | `null` (what `JSON.stringify` writes) |
//! | strings with lone surrogates | U+FFFD in their place (UTF-8 cannot hold them) |
//! | object member order | handed over in ECMAScript order (integer-like keys first); `serde_json` without `preserve_order` then sorts keys |
//!
//! | `serde_json` → this crate | |
//! |---|---|
//! | `u64` / `i64` beyond ±2^53 | rounded to the nearest double, as `JSON.parse` does |
//! | `arbitrary_precision` numbers | read from their text as `JSON.parse` would (`1e400` → `Infinity`) |
//! | everything else | exact |
//!
//! **Key collisions.** Two keys that differ only in lone surrogates (say
//! `"\ud800"` and `"\ud801"`, or either and `"\u{FFFD}"`) become the same
//! UTF-8 key. The member that comes *later in ECMAScript order* wins; with
//! `serde_json`'s `preserve_order` the key keeps the position of the first
//! one. The other members are dropped.
//!
//! **Numbers from `serde_json`** are read from their text with the same
//! exact conversion as `JSON.parse`, so with `serde_json`'s
//! `arbitrary_precision` feature `1e400` becomes `Infinity` and `1e-400`
//! becomes `0`, as in JavaScript.
//!
//! Both directions are iterative, so deep values do not overflow the stack:
//! owned input is taken apart child by child, and members replaced by a key
//! collision are dismantled iteratively. (Dropping a deep
//! `serde_json::Value` that you own still recurses, inside `serde_json`.)

use serde_json::Value as Json;

use alloc::string::ToString;

use crate::object::Object;
use crate::prelude::*;
use crate::string::JsString;
use crate::value::{Array, Value};

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_992.0;

fn number_to_json(n: f64) -> Json {
    if !n.is_finite() {
        return Json::Null;
    }
    if n.abs() <= MAX_SAFE_INTEGER
        && crate::number::is_small_integral(n)
        && !(n == 0.0 && n.is_sign_negative())
    {
        return Json::from(n as i64);
    }
    serde_json::Number::from_f64(n).map_or(Json::Null, Json::Number)
}

/// Drops a `serde_json` value without recursion: children are moved onto
/// a heap stack before their (then shallow) parents are dropped.
fn drop_json(v: Json) {
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Json::Array(a) => stack.extend(a),
            Json::Object(m) => stack.extend(m.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// A `serde_json` number as `JSON.parse` would read its text: integers
/// directly (rounding to nearest, ties to even, beyond 2^53), anything else
/// through the exact decimal conversion. With `arbitrary_precision` the
/// text is the original token, so out-of-range magnitudes give `±Infinity`
/// or `±0` instead of being lost.
fn number_from_json(n: &serde_json::Number) -> Value {
    if let Some(i) = n.as_i64() {
        // `arbitrary_precision` reads the token `-0` as the integer 0;
        // `JSON.parse` gives -0.
        if i == 0 && n.to_string().starts_with('-') {
            return Value::Number(-0.0);
        }
        return Value::Number(i as f64);
    }
    if let Some(u) = n.as_u64() {
        return Value::Number(u as f64);
    }
    // `serde_json` always prints a number as a JSON number token (its own
    // shortest form, or the original token under `arbitrary_precision`), so
    // the exact conversion applies; the fallback is unreachable in practice.
    let text = n.to_string();
    match crate::parse::number_from_text(&text) {
        Some(x) => Value::Number(x),
        None => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
    }
}

enum ToTask<'a> {
    Visit(&'a Value),
    FinishArray(usize),
    FinishObject(Vec<String>),
}

fn to_json(root: &Value) -> Json {
    let mut tasks = vec![ToTask::Visit(root)];
    let mut out: Vec<Json> = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            ToTask::Visit(v) => match v {
                Value::Null => out.push(Json::Null),
                Value::Bool(b) => out.push(Json::Bool(*b)),
                Value::Number(n) => out.push(number_to_json(*n)),
                Value::String(s) => out.push(Json::String(s.to_string_lossy())),
                Value::Array(a) => {
                    tasks.push(ToTask::FinishArray(a.len()));
                    tasks.extend(a.iter().rev().map(ToTask::Visit));
                }
                Value::Object(o) => {
                    tasks.push(ToTask::FinishObject(
                        o.keys().map(JsString::to_string_lossy).collect(),
                    ));
                    let values: Vec<&Value> = o.values().collect();
                    tasks.extend(values.into_iter().rev().map(ToTask::Visit));
                }
            },
            ToTask::FinishArray(n) => {
                let items = out.split_off(out.len() - n);
                out.push(Json::Array(items));
            }
            ToTask::FinishObject(keys) => {
                let values = out.split_off(out.len() - keys.len());
                let mut map = serde_json::Map::new();
                for (k, v) in keys.into_iter().zip(values) {
                    // A lossy key collision: the later member wins, and the
                    // replaced one is taken apart without recursion.
                    if let Some(old) = map.insert(k, v) {
                        drop_json(old);
                    }
                }
                out.push(Json::Object(map));
            }
        }
    }
    out.pop().unwrap_or(Json::Null)
}

enum FromTask<'a> {
    Visit(&'a Json),
    FinishArray(usize),
    FinishObject(Vec<&'a str>),
}

fn from_json(root: &Json) -> Value {
    let mut tasks = vec![FromTask::Visit(root)];
    let mut out: Vec<Value> = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            FromTask::Visit(v) => match v {
                Json::Null => out.push(Value::Null),
                Json::Bool(b) => out.push(Value::Bool(*b)),
                Json::Number(n) => out.push(number_from_json(n)),
                Json::String(s) => out.push(Value::from(s.as_str())),
                Json::Array(a) => {
                    tasks.push(FromTask::FinishArray(a.len()));
                    tasks.extend(a.iter().rev().map(FromTask::Visit));
                }
                Json::Object(m) => {
                    tasks.push(FromTask::FinishObject(
                        m.keys().map(String::as_str).collect(),
                    ));
                    let values: Vec<&Json> = m.values().collect();
                    tasks.extend(values.into_iter().rev().map(FromTask::Visit));
                }
            },
            FromTask::FinishArray(n) => {
                let items = out.split_off(out.len() - n);
                out.push(Value::Array(Array::from(items)));
            }
            FromTask::FinishObject(keys) => {
                let values = out.split_off(out.len() - keys.len());
                let mut o = Object::with_capacity(keys.len());
                for (k, v) in keys.into_iter().zip(values) {
                    o.insert(k, v);
                }
                out.push(Value::Object(o));
            }
        }
    }
    out.pop().unwrap_or(Value::Null)
}

enum OwnedTask {
    Visit(Json),
    FinishArray(usize),
    FinishObject(Vec<String>),
}

/// Like [`from_json`], consuming the input: each container's children are
/// moved out before it is dropped, so no drop recurses.
fn from_json_owned(root: Json) -> Value {
    let mut tasks = vec![OwnedTask::Visit(root)];
    let mut out: Vec<Value> = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            OwnedTask::Visit(v) => match v {
                Json::Null => out.push(Value::Null),
                Json::Bool(b) => out.push(Value::Bool(b)),
                Json::Number(n) => out.push(number_from_json(&n)),
                Json::String(s) => out.push(Value::from(s.as_str())),
                Json::Array(a) => {
                    tasks.push(OwnedTask::FinishArray(a.len()));
                    tasks.extend(a.into_iter().rev().map(OwnedTask::Visit));
                }
                Json::Object(m) => {
                    let (keys, values): (Vec<String>, Vec<Json>) = m.into_iter().unzip();
                    tasks.push(OwnedTask::FinishObject(keys));
                    tasks.extend(values.into_iter().rev().map(OwnedTask::Visit));
                }
            },
            OwnedTask::FinishArray(n) => {
                let items = out.split_off(out.len() - n);
                out.push(Value::Array(Array::from(items)));
            }
            OwnedTask::FinishObject(keys) => {
                let values = out.split_off(out.len() - keys.len());
                let mut o = Object::with_capacity(keys.len());
                for (k, v) in keys.into_iter().zip(values) {
                    o.insert(k, v);
                }
                out.push(Value::Object(o));
            }
        }
    }
    out.pop().unwrap_or(Value::Null)
}

/// Lossy where the models differ: non-finite numbers become `null`, lone
/// surrogates U+FFFD (keys that then collide: the later member in ECMAScript
/// order wins); see the crate docs, "Feature `serde_json`".
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
impl From<&Value> for Json {
    fn from(v: &Value) -> Json {
        to_json(v)
    }
}

/// Same as the conversion from `&Value` (see the crate docs for what is lost).
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
impl From<Value> for Json {
    fn from(v: Value) -> Json {
        to_json(&v)
    }
}

/// Exact except for numbers a double cannot hold, which round as in
/// `JSON.parse` (integers beyond ±2^53 to the nearest double; with
/// `arbitrary_precision`, huge or tiny magnitudes to `±Infinity` / `±0`).
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
impl From<&Json> for Value {
    fn from(v: &Json) -> Value {
        from_json(v)
    }
}

/// Same as the conversion from `&serde_json::Value`.
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
impl From<Json> for Value {
    fn from(v: Json) -> Value {
        from_json_owned(v)
    }
}
