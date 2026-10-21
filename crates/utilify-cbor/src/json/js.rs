//! RFC 8949 §6 for `utilify_js_json::Value` (ECMAScript JSON).

use alloc::string::String;
use alloc::vec::Vec;

use utilify_js_json::{Array as JsonArray, JsString, Object, Value as Json};

use super::{FromJsonOptions, JsonStr, Number, Sink, Source, ToJsonOptions, View};
use crate::error::{Error, ErrorKind};
use crate::value::Value;

struct Js;

impl Sink for Js {
    type Json = Json;
    type Object = Object;

    fn null() -> Json {
        Json::Null
    }
    fn bool(b: bool) -> Json {
        Json::Bool(b)
    }
    fn integer(v: i128, exact: bool) -> Result<Json, Error> {
        let f = v as f64;
        if exact && f as i128 != v {
            return Err(Error::without_offset(ErrorKind::InexactInteger));
        }
        Ok(Json::Number(f))
    }
    fn float(f: f64) -> Json {
        Json::Number(f)
    }
    fn string(s: String) -> Json {
        Json::String(JsString::from(s))
    }
    fn array(items: Vec<Json>) -> Json {
        let mut a = JsonArray::with_capacity(items.len());
        a.as_mut_vec().extend(items);
        Json::Array(a)
    }
    fn object(capacity: usize) -> Object {
        Object::with_capacity(capacity)
    }
    fn contains(o: &Object, key: &str) -> bool {
        o.contains_key(&JsString::from(key))
    }
    fn insert(o: &mut Object, key: String, v: Json) -> Option<Json> {
        o.insert(JsString::from(key), v)
    }
    fn finish_object(o: Object) -> Json {
        Json::Object(o)
    }
    fn to_text(j: &Json) -> String {
        utilify_js_json::stringify(j)
    }
}

fn js_str(s: &JsString) -> JsonStr {
    match s.to_rust_string() {
        Ok(t) => Ok(t),
        Err(e) => Err((s.to_string_lossy(), e.code_unit())),
    }
}

impl Source for Json {
    fn view(&self) -> View<'_, Json> {
        match self {
            Json::Null => View::Null,
            Json::Bool(b) => View::Bool(*b),
            Json::Number(x) => View::Number(Number::Float(*x)),
            Json::String(s) => View::String(js_str(s)),
            Json::Array(a) => View::Array(a.as_slice().iter().collect()),
            Json::Object(o) => View::Object(
                o.iter_insertion_order()
                    .map(|(k, v)| (js_str(k), v))
                    .collect(),
            ),
        }
    }
}

/// Converts a CBOR value to an ECMAScript JSON value (RFC 8949 §6.1).
///
/// ```
/// use utilify_cbor::json::{js_json::stringify, to_js_json, ToJsonOptions};
/// use utilify_cbor::decode;
///
/// // [h'0102', 2(h'010000000000000000'), 23(h'cafe'), NaN]
/// let v = decode(&[0x84, 0x42, 1, 2, 0xc2, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xd7, 0x42, 0xca, 0xfe, 0xf9, 0x7e, 0x00])?;
/// let j = to_js_json(&v, &ToJsonOptions::RFC8949)?;
/// assert_eq!(stringify(&j), r#"["AQI","AQAAAAAAAAAA","CAFE",null]"#);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn to_js_json(value: &Value, opts: &ToJsonOptions) -> Result<Json, Error> {
    super::to_json::<Js>(value, opts, true)
}

/// Converts an ECMAScript JSON value to CBOR (RFC 8949 §6.2).
///
/// ```
/// use utilify_cbor::json::{from_js_json, js_json, FromJsonOptions};
/// use utilify_cbor::encode;
///
/// let j = js_json::parse("[1, 1.5, 1e300, -0, 9007199254740993]").unwrap();
/// let v = from_js_json(&j, &FromJsonOptions::RFC8949)?;
/// assert_eq!(v.to_string(), "[1, 1.5, 1.0e+300, -0.0, 9007199254740992.0]");
/// assert_eq!(encode(&v)[..4], [0x85, 0x01, 0xf9, 0x3e]);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn from_js_json(json: &Json, opts: &FromJsonOptions) -> Result<Value, Error> {
    super::from_json(json, opts)
}
