//! Conversion to and from [`serde_json::Value`] (RFC 8259 JSON with exact
//! `u64` / `i64` numbers and UTF-8 strings).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json as sj;

use super::{
    ConvertError, ConvertErrorKind, FromJsonOptions, IntegerRepr, KeyOrder, Node, Number, Source,
    Target, ToJsonOptions,
};
use crate::value::{Extension, Integer, Str, Value};

pub(crate) struct Sj;

/// Deepest nesting [`to_serde_json`] produces: 128 levels, as serde_json's
/// own parser allows. `serde_json::Value` drops and prints recursively, so
/// deeper trees could overflow small stacks; conversions that would go
/// deeper fail with
/// [`ConvertErrorKind::DepthLimitExceeded`](crate::ConvertErrorKind::DepthLimitExceeded)
/// (every tree this crate builds, including stringified keys and partial
/// results dropped on error, stays within it).
pub const SERDE_JSON_MAX_DEPTH: usize = 128;

impl Target for Sj {
    const MAX_DEPTH: usize = SERDE_JSON_MAX_DEPTH;
    type Value = sj::Value;
    type Object = sj::Map<String, sj::Value>;
    type Key = String;

    fn null() -> sj::Value {
        sj::Value::Null
    }

    fn bool(b: bool) -> sj::Value {
        sj::Value::Bool(b)
    }

    fn float(f: f64) -> sj::Value {
        sj::Number::from_f64(f).map_or(sj::Value::Null, sj::Value::Number)
    }

    /// serde_json numbers hold every MessagePack integer exactly.
    fn integer(n: Integer, _repr: IntegerRepr) -> Result<sj::Value, ConvertErrorKind> {
        Ok(sj::Value::Number(match n.as_u64() {
            Some(u) => sj::Number::from(u),
            None => sj::Number::from(n.as_i64().unwrap_or(i64::MIN)),
        }))
    }

    fn string(s: &str) -> sj::Value {
        sj::Value::String(s.into())
    }

    fn array(items: Vec<sj::Value>) -> sj::Value {
        sj::Value::Array(items)
    }

    fn new_object(_capacity: usize) -> sj::Map<String, sj::Value> {
        sj::Map::new()
    }

    fn object(o: sj::Map<String, sj::Value>) -> sj::Value {
        sj::Value::Object(o)
    }

    fn key(s: &str) -> String {
        s.into()
    }

    fn insert(o: &mut sj::Map<String, sj::Value>, k: String, v: sj::Value) -> bool {
        o.insert(k, v).is_some()
    }

    fn into_string_key(v: sj::Value) -> Result<String, sj::Value> {
        match v {
            sj::Value::String(s) => Ok(s),
            other => Err(other),
        }
    }

    fn text_len(v: &sj::Value, budget: usize) -> Option<usize> {
        json_text_len(v, budget)
    }

    fn stringify(v: &sj::Value) -> String {
        // Serializing a `serde_json::Value` to a string cannot fail.
        sj::to_string(v).unwrap_or_default()
    }

    fn key_name(k: &String) -> String {
        k.clone()
    }

    fn depth_exceeds(v: &sj::Value, limit: usize) -> bool {
        let mut stack = alloc::vec![(v, 0usize)];
        while let Some((v, d)) = stack.pop() {
            let children: &mut dyn Iterator<Item = &sj::Value> = match v {
                sj::Value::Array(a) => &mut a.iter(),
                sj::Value::Object(o) => &mut o.values(),
                _ => continue,
            };
            if d + 1 > limit {
                return true;
            }
            stack.extend(children.map(|c| (c, d + 1)));
        }
        false
    }

    fn dismantle(v: sj::Value) {
        dismantle(v);
    }
}

/// Drops a `serde_json::Value` of any depth without recursion (its own
/// `Drop` recurses).
pub(crate) fn dismantle(v: sj::Value) {
    let mut stack = alloc::vec![v];
    while let Some(v) = stack.pop() {
        match v {
            sj::Value::Array(a) => stack.extend(a),
            sj::Value::Object(o) => stack.extend(o.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// Length in bytes of `serde_json::to_string(v)`, or `None` as soon as it
/// exceeds `budget`. Iterative; stops early.
fn json_text_len(v: &sj::Value, budget: usize) -> Option<usize> {
    let mut n = 0usize;
    let mut stack = alloc::vec![v];
    while let Some(v) = stack.pop() {
        n = n.checked_add(match v {
            sj::Value::Null | sj::Value::Bool(true) => 4,
            sj::Value::Bool(false) => 5,
            sj::Value::Number(x) => x.to_string().len(),
            sj::Value::String(s) => quoted_len(s, budget)?,
            sj::Value::Array(a) => {
                stack.extend(a.iter());
                2 + a.len().saturating_sub(1)
            }
            sj::Value::Object(o) => {
                let mut members = 2 + o.len().saturating_sub(1);
                for (k, v) in o {
                    members = members.checked_add(quoted_len(k, budget)? + 1)?;
                    stack.push(v);
                }
                members
            }
        })?;
        if n > budget {
            return None;
        }
    }
    Some(n)
}

/// Length of a string as serde_json quotes it (RFC 8259 §7: `"` and `\`
/// escaped, control characters as `\b \f \n \r \t` or `\u00XX`, the rest
/// as UTF-8), or `None` beyond `budget`.
fn quoted_len(s: &str, budget: usize) -> Option<usize> {
    let mut n = 2usize;
    for b in s.bytes() {
        n += match b {
            b'"' | b'\\' | 0x08 | 0x0c | b'\n' | b'\r' | b'\t' => 2,
            0x00..=0x1f => 6,
            _ => 1,
        };
        if n > budget {
            return None;
        }
    }
    Some(n)
}

impl Source for Sj {
    type Value = sj::Value;
    type Key = String;

    fn node(v: &sj::Value, order: KeyOrder) -> Node<'_, Sj> {
        match v {
            sj::Value::Null => Node::Null,
            sj::Value::Bool(b) => Node::Bool(*b),
            sj::Value::Number(n) => Node::Number(if let Some(u) = n.as_u64() {
                Number::Integer(Integer::from(u))
            } else if let Some(i) = n.as_i64() {
                Number::Integer(Integer::from(i))
            } else {
                Number::Float(n.as_f64().unwrap_or(f64::NAN))
            }),
            sj::Value::String(s) => Node::String(s),
            sj::Value::Array(a) => Node::Array(a),
            sj::Value::Object(o) => {
                let mut members: Vec<(&String, &sj::Value)> = o.iter().collect();
                if order == KeyOrder::EcmaScript {
                    super::ecmascript_order(&mut members, |k| k.as_str());
                }
                Node::Object(members)
            }
        }
    }

    fn text(s: &String, _replace: bool) -> Result<Str, ConvertErrorKind> {
        Ok(Str::from(s.as_str()))
    }

    fn name(s: &String) -> String {
        s.clone()
    }
}

/// Converts a MessagePack value to a [`serde_json::Value`].
///
/// Integers convert exactly (serde_json numbers hold `u64` and `i64`), so
/// [`ToJsonOptions::integers`] does not apply; the other options do, and so
/// does the key-text budget ([`ToJsonOptions::max_key_text`], counted in
/// UTF-8 bytes here). Results nest at most [`SERDE_JSON_MAX_DEPTH`] deep.
/// Members are ordered as `serde_json::Map` orders them
/// (sorted by key, or insertion order with serde_json's `preserve_order`).
///
/// ```
/// use utilify_msgpack::{decode, to_serde_json, ToJsonOptions};
///
/// let v = decode(b"\x82\xa1a\xcf\xff\xff\xff\xff\xff\xff\xff\xff\xa1b\x92\xc3\xc0").unwrap();
/// let j = to_serde_json(&v, &ToJsonOptions::STRICT).unwrap();
/// assert_eq!(j, serde_json::json!({"a": u64::MAX, "b": [true, null]}));
/// ```
pub fn to_serde_json(value: &Value, opts: &ToJsonOptions) -> Result<sj::Value, ConvertError> {
    to_serde_json_with(value, opts, &mut |_| None)
}

/// [`to_serde_json`] with a hook for extension types: its `Some` result is
/// used for an extension, `None` falls back to
/// [`ToJsonOptions::extension`].
///
/// ```
/// use utilify_msgpack::{to_serde_json_with, Extension, ToJsonOptions, Value};
///
/// let v = Value::Extension(Extension::new(9, vec![1, 2]));
/// let mut hook = |e: &Extension| (e.type_id == 9).then(|| serde_json::json!(e.data));
/// assert_eq!(
///     to_serde_json_with(&v, &ToJsonOptions::STRICT, &mut hook).unwrap(),
///     serde_json::json!([1, 2])
/// );
/// ```
pub fn to_serde_json_with(
    value: &Value,
    opts: &ToJsonOptions,
    extension: &mut dyn FnMut(&Extension) -> Option<sj::Value>,
) -> Result<sj::Value, ConvertError> {
    super::to_target::<Sj>(value, opts, extension)
}

/// Converts a [`serde_json::Value`] to a MessagePack value: `u64` / `i64`
/// numbers become Integers, other numbers follow
/// [`FromJsonOptions::integers`] (integral doubles in range become
/// Integers by default), objects become maps of string keys in the order
/// `serde_json::Map` iterates them (or [`KeyOrder::EcmaScript`]).
///
/// ```
/// use utilify_msgpack::{encode, from_serde_json, FromJsonOptions};
///
/// let v = from_serde_json(&serde_json::json!({"a": [1, "x", null]}), &FromJsonOptions::new()).unwrap();
/// assert_eq!(encode(&v).unwrap(), b"\x81\xa1a\x93\x01\xa1x\xc0");
/// ```
pub fn from_serde_json(value: &sj::Value, opts: &FromJsonOptions) -> Result<Value, ConvertError> {
    super::from_source::<Sj>(value, opts)
}

impl TryFrom<&Value> for sj::Value {
    type Error = ConvertError;

    /// [`to_serde_json`] with [`ToJsonOptions::STRICT`].
    fn try_from(v: &Value) -> Result<Self, ConvertError> {
        to_serde_json(v, &ToJsonOptions::STRICT)
    }
}

impl TryFrom<Value> for sj::Value {
    type Error = ConvertError;

    /// [`to_serde_json`] with [`ToJsonOptions::STRICT`] (`Value` drops
    /// iteratively).
    fn try_from(v: Value) -> Result<Self, ConvertError> {
        to_serde_json(&v, &ToJsonOptions::STRICT)
    }
}

impl From<&sj::Value> for Value {
    /// [`from_serde_json`] with the default options (which cannot fail:
    /// serde_json strings are valid UTF-8).
    fn from(v: &sj::Value) -> Self {
        from_serde_json(v, &FromJsonOptions::new()).unwrap_or_default()
    }
}

impl From<sj::Value> for Value {
    /// [`from_serde_json`] with the default options; the input is then
    /// dismantled iteratively (`serde_json::Value`'s own drop recurses).
    fn from(v: sj::Value) -> Self {
        let out = Value::from(&v);
        dismantle(v);
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn json_text_len_matches_to_string() {
        let values = [
            sj::json!(null),
            sj::json!(false),
            sj::json!(1.5e-7),
            sj::json!(-1e21),
            sj::json!(u64::MAX),
            sj::json!(i64::MIN),
            sj::json!("a\"\\\u{8}\u{c}\n\r\t\u{0}\u{1f}\u{7f}é😀\u{2028}"),
            sj::json!([{"x\u{1}": [], "2": -0.0, "": {}}, null, [1.0]]),
        ];
        for v in &values {
            let len = sj::to_string(v).unwrap().len();
            assert_eq!(json_text_len(v, usize::MAX), Some(len), "{v}");
            assert_eq!(json_text_len(v, len), Some(len));
            assert_eq!(json_text_len(v, len - 1), None);
        }
    }
}
