//! Conversions between [`Value`] and `utilify_js_json::Value` (feature
//! `utilify-js-json`), both iterative.
//!
//! `utilify_js_json::Value` follows JavaScript: numbers are `f64` and strings
//! are UTF-16, possibly with lone surrogates. Converting to [`Value`]
//! therefore fails for a lone surrogate ([`ErrorKind::LoneSurrogate`]) and
//! for NaN / ±Infinity ([`ErrorKind::NonFiniteNumber`]); integral numbers
//! up to 2^53 become integers.

#![allow(deprecated)]

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use utilify_js_json as uj;

use crate::{Array, Error, ErrorKind, Map, Number, Value};

const MAX_SAFE: f64 = 9_007_199_254_740_992.0;

fn number_from_f64(n: f64) -> Result<Value, Error> {
    if n.fract() == 0.0 && n.abs() <= MAX_SAFE && !(n == 0.0 && n.is_sign_negative()) {
        // Exact: |n| <= 2^53.
        let i = n as i64;
        return Ok(Value::from(i));
    }
    Number::from_f64(n)
        .map(Value::Number)
        .ok_or_else(|| Error::new(ErrorKind::NonFiniteNumber))
}

fn string_from_js(s: &uj::JsString) -> Result<String, Error> {
    s.to_rust_string().map_err(|e| {
        Error::new(ErrorKind::LoneSurrogate {
            code_unit: e.code_unit(),
        })
    })
}

enum FromJs<'a> {
    Array(core::slice::Iter<'a, uj::Value>, Vec<Value>),
    Object(uj::Iter<'a>, BTreeMap<String, Value>, Option<String>),
}

impl TryFrom<&uj::Value> for Value {
    type Error = Error;

    /// Converts a `utilify_js_json::Value` without recursion.
    ///
    /// ```
    /// let j = utilify_js_json::parse(r#"{"q": "a b", "n": [1, 2.5]}"#).unwrap();
    /// let v = utilify_rison::Value::try_from(&j)?;
    /// assert_eq!(v.to_string(), "(n:!(1,2.5),q:'a b')");
    /// # Ok::<(), utilify_rison::Error>(())
    /// ```
    fn try_from(j: &uj::Value) -> Result<Value, Error> {
        let mut stack: Vec<FromJs<'_>> = Vec::new();
        let mut next = j;
        loop {
            let mut done = match next {
                uj::Value::Null => Some(Value::Null),
                uj::Value::Bool(b) => Some(Value::Bool(*b)),
                uj::Value::Number(n) => Some(number_from_f64(*n)?),
                uj::Value::String(s) => Some(Value::String(string_from_js(s)?)),
                uj::Value::Array(a) => {
                    stack.push(FromJs::Array(a.iter(), Vec::with_capacity(a.len())));
                    None
                }
                uj::Value::Object(o) => {
                    stack.push(FromJs::Object(o.iter(), BTreeMap::new(), None));
                    None
                }
            };
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(done.unwrap_or(Value::Null));
                };
                if let Some(d) = done.take() {
                    match top {
                        FromJs::Array(_, out) => out.push(d),
                        FromJs::Object(_, out, key) => {
                            out.insert(key.take().unwrap_or_default(), d);
                        }
                    }
                }
                let child = match top {
                    FromJs::Array(it, _) => it.next(),
                    FromJs::Object(it, _, key) => match it.next() {
                        Some((k, v)) => {
                            *key = Some(string_from_js(k)?);
                            Some(v)
                        }
                        None => None,
                    },
                };
                match child {
                    Some(c) => {
                        next = c;
                        break;
                    }
                    None => {
                        done = match stack.pop() {
                            Some(FromJs::Array(_, out)) => Some(Value::Array(Array::from(out))),
                            Some(FromJs::Object(_, out, _)) => Some(Value::Object(Map::from(out))),
                            None => None,
                        };
                    }
                }
            }
        }
    }
}

impl TryFrom<uj::Value> for Value {
    type Error = Error;

    /// As `TryFrom<&utilify_js_json::Value>`.
    fn try_from(j: uj::Value) -> Result<Value, Error> {
        Value::try_from(&j)
    }
}

enum ToJs<'a> {
    Array(core::slice::Iter<'a, Value>, Vec<uj::Value>),
    Object(
        alloc::collections::btree_map::Iter<'a, String, Value>,
        uj::Object,
        Option<&'a str>,
    ),
}

impl From<&Value> for uj::Value {
    /// Converts without recursion; numbers become `f64` (integers above
    /// 2^53 round).
    ///
    /// ```
    /// let v: utilify_rison::Value = "(a:!(1,x))".parse()?;
    /// let j = utilify_js_json::Value::from(&v);
    /// assert_eq!(utilify_js_json::stringify(&j), r#"{"a":[1,"x"]}"#);
    /// # Ok::<(), utilify_rison::Error>(())
    /// ```
    fn from(v: &Value) -> uj::Value {
        let mut stack: Vec<ToJs<'_>> = Vec::new();
        let mut next = v;
        loop {
            let mut done = match next {
                Value::Null => Some(uj::Value::Null),
                Value::Bool(b) => Some(uj::Value::Bool(*b)),
                Value::Number(n) => Some(uj::Value::Number(n.as_f64())),
                Value::String(s) => Some(uj::Value::String(uj::JsString::from(s.as_str()))),
                Value::Array(a) => {
                    stack.push(ToJs::Array(a.iter(), Vec::with_capacity(a.len())));
                    None
                }
                Value::Object(m) => {
                    stack.push(ToJs::Object(m.iter(), uj::Object::new(), None));
                    None
                }
            };
            loop {
                let Some(top) = stack.last_mut() else {
                    return done.unwrap_or(uj::Value::Null);
                };
                if let Some(d) = done.take() {
                    match top {
                        ToJs::Array(_, out) => out.push(d),
                        ToJs::Object(_, out, key) => {
                            out.insert(key.take().unwrap_or_default(), d);
                        }
                    }
                }
                let child = match top {
                    ToJs::Array(it, _) => it.next(),
                    ToJs::Object(it, _, key) => it.next().map(|(k, v)| {
                        *key = Some(k.as_str());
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
                            Some(ToJs::Array(_, out)) => {
                                Some(uj::Value::Array(uj::Array::from(out)))
                            }
                            Some(ToJs::Object(_, out, _)) => Some(uj::Value::Object(out)),
                            None => None,
                        };
                    }
                }
            }
        }
    }
}

impl From<Value> for uj::Value {
    /// As `From<&Value>`.
    fn from(v: Value) -> uj::Value {
        uj::Value::from(&v)
    }
}
