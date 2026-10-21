//! Conversion to and from [`utilify_js_json::Value`]: ECMAScript JSON, whose
//! numbers are doubles, strings UTF-16 (lone surrogates allowed) and objects
//! ordered as ECMAScript orders properties.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use utilify_js_json as js;

use super::{
    ConvertError, ConvertErrorKind, FromJsonOptions, IntegerRepr, KeyOrder, Node, Number, Source,
    Target, ToJsonOptions,
};
use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::error::{DecodeError, EncodeError};
use crate::value::{Extension, Integer, Str, Value};

pub(crate) struct Js;

impl Target for Js {
    /// utilify-js-json values drop and print iteratively.
    const MAX_DEPTH: usize = usize::MAX;
    type Value = js::Value;
    type Object = js::Object;
    type Key = js::JsString;

    fn null() -> js::Value {
        js::Value::Null
    }

    fn bool(b: bool) -> js::Value {
        js::Value::Bool(b)
    }

    fn float(f: f64) -> js::Value {
        js::Value::Number(f)
    }

    fn integer(n: Integer, repr: IntegerRepr) -> Result<js::Value, ConvertErrorKind> {
        if n.is_exact_f64() {
            return Ok(js::Value::Number(n.as_f64()));
        }
        match repr {
            IntegerRepr::Exact => Err(ConvertErrorKind::InexactInteger(n.as_i128())),
            IntegerRepr::Nearest => Ok(js::Value::Number(n.as_f64())),
            IntegerRepr::StringIfInexact => Ok(js::Value::String(n.to_string().into())),
        }
    }

    fn string(s: &str) -> js::Value {
        js::Value::String(s.into())
    }

    fn array(items: Vec<js::Value>) -> js::Value {
        js::Value::Array(js::Array::from(items))
    }

    fn new_object(capacity: usize) -> js::Object {
        js::Object::with_capacity(capacity)
    }

    fn object(o: js::Object) -> js::Value {
        js::Value::Object(o)
    }

    fn key(s: &str) -> js::JsString {
        s.into()
    }

    fn insert(o: &mut js::Object, k: js::JsString, v: js::Value) -> bool {
        o.insert(k, v).is_some()
    }

    fn into_string_key(v: js::Value) -> Result<js::JsString, js::Value> {
        match v {
            js::Value::String(s) => Ok(s),
            other => Err(other),
        }
    }

    fn text_len(v: &js::Value, budget: usize) -> Option<usize> {
        json_text_len(v, budget)
    }

    fn stringify(v: &js::Value) -> js::JsString {
        js::stringify_to_js_string(v, js::Indent::NONE)
    }

    fn key_name(k: &js::JsString) -> String {
        k.to_string_lossy()
    }

    fn depth_exceeds(_: &js::Value, _: usize) -> bool {
        false // no limit (MAX_DEPTH is unbounded)
    }

    /// utilify-js-json values drop iteratively.
    fn dismantle(v: js::Value) {
        drop(v);
    }
}

/// Length in UTF-16 code units of `js::stringify(v)` (ECMA-262 §25.5.2),
/// or `None` as soon as it exceeds `budget`. Iterative, and stops early, so
/// measuring costs at most the size of `v` plus `budget`.
fn json_text_len(v: &js::Value, budget: usize) -> Option<usize> {
    let mut n = 0usize;
    let mut stack = alloc::vec![v];
    while let Some(v) = stack.pop() {
        n = n.checked_add(match v {
            js::Value::Null | js::Value::Bool(true) => 4,
            js::Value::Bool(false) => 5,
            // SerializeJSONProperty: non-finite numbers are `null`.
            js::Value::Number(x) if !x.is_finite() => 4,
            js::Value::Number(x) => js::number_to_string(*x).len(),
            js::Value::String(s) => quoted_len(s.as_code_units(), budget)?,
            js::Value::Array(a) => {
                stack.extend(a.iter());
                2 + a.len().saturating_sub(1)
            }
            js::Value::Object(o) => {
                let mut members = 2 + o.len().saturating_sub(1);
                for (k, v) in o.iter() {
                    members = members.checked_add(quoted_len(k.as_code_units(), budget)? + 1)?;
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

/// Length of QuoteJSONString (ECMA-262 §25.5.2.3) of `units`, or `None`
/// beyond `budget`.
fn quoted_len(units: &[u16], budget: usize) -> Option<usize> {
    let mut n = 2usize;
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        n += match u {
            0x22 | 0x5c | 0x08 | 0x0c | 0x0a | 0x0d | 0x09 => 2,
            0x00..=0x1f => 6,
            0xd800..=0xdbff
                if units
                    .get(i + 1)
                    .is_some_and(|l| (0xdc00..=0xdfff).contains(l)) =>
            {
                i += 1;
                2
            }
            0xd800..=0xdfff => 6,
            _ => 1,
        };
        i += 1;
        if n > budget {
            return None;
        }
    }
    Some(n)
}

impl Source for Js {
    type Value = js::Value;
    type Key = js::JsString;

    fn node(v: &js::Value, order: KeyOrder) -> Node<'_, Js> {
        match v {
            js::Value::Null => Node::Null,
            js::Value::Bool(b) => Node::Bool(*b),
            js::Value::Number(n) => Node::Number(Number::Float(*n)),
            js::Value::String(s) => Node::String(s),
            js::Value::Array(a) => Node::Array(a),
            js::Value::Object(o) => Node::Object(match order {
                KeyOrder::EcmaScript => o.iter().collect(),
                KeyOrder::Insertion => o.iter_insertion_order().collect(),
            }),
        }
    }

    fn text(s: &js::JsString, replace: bool) -> Result<Str, ConvertErrorKind> {
        match s.to_rust_string() {
            Ok(t) => Ok(Str::from(t)),
            Err(_) if replace => Ok(Str::from(s.to_string_lossy())),
            Err(e) => Err(ConvertErrorKind::LoneSurrogate(e.code_unit())),
        }
    }

    fn name(s: &js::JsString) -> String {
        s.to_string_lossy()
    }
}

/// Converts a MessagePack value to ECMAScript JSON.
///
/// The result is a [`utilify_js_json::Value`], whose objects list members
/// in ECMAScript property order (array-index keys ascending first, then
/// the others in map order), not necessarily in the map's pair order.
///
/// ```
/// use utilify_msgpack::{decode, to_json, ToJsonOptions};
///
/// let v = decode(b"\x82\xa1a\x01\xa1b\x92\xc3\xc0").unwrap();
/// assert_eq!(to_json(&v, &ToJsonOptions::STRICT).unwrap().to_string(), r#"{"a":1,"b":[true,null]}"#);
/// ```
pub fn to_json(value: &Value, opts: &ToJsonOptions) -> Result<js::Value, ConvertError> {
    to_json_with(value, opts, &mut |_| None)
}

/// [`to_json`] with a hook for extension types: `extension` is called for
/// every [`Value::Extension`] and its `Some` result is used as the JSON
/// value; `None` falls back to the [`ExtensionRepr`](crate::ExtensionRepr)
/// in `opts`.
///
/// ```
/// use utilify_msgpack::{decode, to_json_with, ToJsonOptions};
/// use utilify_msgpack::js_json::Value as Json;
///
/// // Application type 1: a big-endian u16 counter.
/// let v = decode(&[0x92, 0xd5, 0x01, 0x01, 0x00, 0xd4, 0x02, 0x00]).unwrap();
/// let mut hook = |e: &utilify_msgpack::Extension| {
///     (e.type_id == 1).then(|| Json::Number(f64::from(u16::from_be_bytes([e.data[0], e.data[1]]))))
/// };
/// assert!(to_json_with(&v, &ToJsonOptions::STRICT, &mut hook).is_err()); // type 2 unhandled
/// let lenient = ToJsonOptions::STRICT.extension(utilify_msgpack::ExtensionRepr::Object);
/// assert_eq!(
///     to_json_with(&v, &lenient, &mut hook).unwrap().to_string(),
///     r#"[256,{"type":2,"data":"AA=="}]"#
/// );
/// ```
pub fn to_json_with(
    value: &Value,
    opts: &ToJsonOptions,
    extension: &mut dyn FnMut(&Extension) -> Option<js::Value>,
) -> Result<js::Value, ConvertError> {
    super::to_target::<Js>(value, opts, extension)
}

/// Converts ECMAScript JSON to a MessagePack value.
///
/// ```
/// use utilify_msgpack::{encode, from_json, FromJsonOptions};
///
/// let j = utilify_js_json::parse(r#"{"a": [1, "x", null]}"#).unwrap();
/// let v = from_json(&j, &FromJsonOptions::new()).unwrap();
/// assert_eq!(encode(&v).unwrap(), b"\x81\xa1a\x93\x01\xa1x\xc0");
/// ```
pub fn from_json(value: &js::Value, opts: &FromJsonOptions) -> Result<Value, ConvertError> {
    super::from_source::<Js>(value, opts)
}

/// Any error from the JSON-text one-calls ([`json_to_msgpack`],
/// [`msgpack_to_json`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// The MessagePack input is malformed.
    Decode(DecodeError),
    /// The value cannot be encoded.
    Encode(EncodeError),
    /// The value has no JSON (or MessagePack) counterpart under the options.
    Convert(ConvertError),
    /// The JSON input is malformed.
    Json(js::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Decode(e) => e.fmt(f),
            Error::Encode(e) => e.fmt(f),
            Error::Convert(e) => e.fmt(f),
            Error::Json(e) => e.fmt(f),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Error::Decode(e) => Some(e),
            Error::Encode(e) => Some(e),
            Error::Convert(e) => Some(e),
            Error::Json(e) => Some(e),
        }
    }
}

impl From<DecodeError> for Error {
    fn from(e: DecodeError) -> Self {
        Error::Decode(e)
    }
}

impl From<EncodeError> for Error {
    fn from(e: EncodeError) -> Self {
        Error::Encode(e)
    }
}

impl From<ConvertError> for Error {
    fn from(e: ConvertError) -> Self {
        Error::Convert(e)
    }
}

impl From<js::Error> for Error {
    fn from(e: js::Error) -> Self {
        Error::Json(e)
    }
}

/// Strict RFC 8259 JSON text → MessagePack bytes (default options
/// throughout: map pairs in the order of the text, [`KeyOrder::Insertion`]).
///
/// ```
/// use utilify_msgpack::json_to_msgpack;
///
/// assert_eq!(json_to_msgpack(r#"{"compact":true,"schema":0}"#).unwrap(), b"\x82\xa7compact\xc3\xa6schema\x00");
/// assert!(json_to_msgpack(r#""\ud800""#).is_err()); // UTF-8 cannot hold it
/// ```
pub fn json_to_msgpack(text: &str) -> Result<Vec<u8>, Error> {
    let j = js::parse(text)?;
    let v = from_json(&j, &FromJsonOptions::new())?;
    Ok(EncodeOptions::SMALLEST.encode(&v)?)
}

/// MessagePack bytes → compact JSON text (strict decoding and
/// [`ToJsonOptions::STRICT`]).
///
/// Members are printed in ECMAScript property order (see [`to_json`]), so
/// array-index keys move to the front: converting the result back with
/// [`json_to_msgpack`] can reorder map pairs.
///
/// ```
/// use utilify_msgpack::{json_to_msgpack, msgpack_to_json};
///
/// assert_eq!(msgpack_to_json(b"\x82\xa7compact\xc3\xa6schema\x00").unwrap(), r#"{"compact":true,"schema":0}"#);
///
/// let bytes = json_to_msgpack(r#"{"b":1,"2":2,"1":3}"#).unwrap(); // pairs in text order
/// assert_eq!(bytes, b"\x83\xa1b\x01\xa12\x02\xa11\x03");
/// let text = msgpack_to_json(&bytes).unwrap();
/// assert_eq!(text, r#"{"1":3,"2":2,"b":1}"#);
/// assert_eq!(json_to_msgpack(&text).unwrap(), b"\x83\xa11\x03\xa12\x02\xa1b\x01");
/// ```
pub fn msgpack_to_json(bytes: &[u8]) -> Result<String, Error> {
    msgpack_to_json_with(bytes, &DecodeOptions::STRICT, &ToJsonOptions::STRICT)
}

/// MessagePack bytes → compact JSON text with the given options (members
/// in ECMAScript property order, as for [`msgpack_to_json`]).
pub fn msgpack_to_json_with(
    bytes: &[u8],
    decode: &DecodeOptions,
    to: &ToJsonOptions,
) -> Result<String, Error> {
    let v = decode.decode(bytes)?;
    Ok(js::stringify(&to_json(&v, to)?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn json_text_len_matches_stringify() {
        let mut odd = js::JsString::from("a\"\\\u{8}\u{c}\n\r\t\u{0}\u{1f}\u{7f}é😀\u{2028}");
        odd.push_code_unit(0xd800);
        odd.push_code_unit(0xdc00); // a pair
        odd.push_code_unit(0xdc00); // lone
        odd.push_code_unit(0xd800); // lone, at the end
        let mut obj = js::Object::new();
        obj.insert(odd.clone(), js::Value::Array(js::Array::new()));
        obj.insert("2", js::Value::Number(-0.0));
        obj.insert("", js::Value::Object(js::Object::new()));
        let values = [
            js::Value::Null,
            js::Value::Bool(false),
            js::Value::Number(f64::NAN),
            js::Value::Number(f64::NEG_INFINITY),
            js::Value::Number(1.5e-7),
            js::Value::Number(-1e21),
            js::Value::String(odd),
            js::Value::Array(
                alloc::vec![
                    js::Value::Object(obj.clone()),
                    js::Value::Null,
                    js::Value::Array(alloc::vec![js::Value::Number(1.0)].into()),
                ]
                .into(),
            ),
            js::Value::Object(obj),
        ];
        for v in &values {
            let len = js::stringify_to_js_string(v, js::Indent::NONE).len();
            assert_eq!(json_text_len(v, usize::MAX), Some(len), "{v:?}");
            assert_eq!(json_text_len(v, len), Some(len));
            assert_eq!(json_text_len(v, len - 1), None);
        }
    }
}
