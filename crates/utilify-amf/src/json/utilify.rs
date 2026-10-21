//! `utilify_js_json` conversions (feature `utilify-js-json`).

use alloc::string::String;
use alloc::vec::Vec;

use utilify_js_json::{JsString, Object as JObject, Value as JValue, number_to_string};

use super::{Build, Source, SourceKind, ToJsonOptions};
use crate::{Error, ErrorKind, Result, amf0, amf3};

pub(crate) struct Utilify;

impl Build for Utilify {
    type V = JValue;
    type Obj = JObject;

    fn null() -> JValue {
        JValue::Null
    }

    fn boolean(b: bool) -> JValue {
        JValue::Bool(b)
    }

    fn number(n: f64) -> JValue {
        JValue::Number(n)
    }

    fn string(s: &str) -> JValue {
        JValue::from(s)
    }

    fn array(items: Vec<JValue>) -> JValue {
        JValue::Array(items.into())
    }

    fn object(capacity: usize) -> JObject {
        JObject::with_capacity(capacity)
    }

    fn insert(o: &mut JObject, key: &str, v: JValue) {
        o.insert(key, v);
    }

    fn finish(o: JObject) -> JValue {
        JValue::Object(o)
    }

    fn js_string_len(v: &JValue) -> usize {
        js_string_bytes(v)
    }

    fn max_depth(_: &ToJsonOptions) -> usize {
        usize::MAX
    }

    /// AMF strings are valid UTF-8, so the text has no lone surrogates.
    fn js_string(v: &JValue) -> String {
        String::from_utf16_lossy(v.to_js_string().as_code_units())
    }
}

/// UTF-8 length of `value.to_js_string()` (`String(value)`), computed
/// without building it. Lone surrogates count 3 bytes (their WTF-8 size).
fn js_string_bytes(value: &JValue) -> usize {
    fn units(s: &JsString) -> usize {
        let mut n = 0usize;
        let mut prev_high = false;
        for &u in s.as_code_units() {
            n = n.saturating_add(match u {
                0..=0x7F => 1,
                0x80..=0x7FF => 2,
                // A low surrogate after a high one completes a 4-byte
                // character whose high half counted 3.
                0xDC00..=0xDFFF if prev_high => 1,
                _ => 3,
            });
            prev_high = (0xD800..=0xDBFF).contains(&u);
        }
        n
    }
    fn scalar(v: &JValue) -> usize {
        match v {
            JValue::Null => 4,
            JValue::Bool(true) => 4,
            JValue::Bool(false) => 5,
            JValue::Number(n) => number_to_string(*n).len(),
            JValue::String(s) => units(s),
            JValue::Object(_) => "[object Object]".len(),
            JValue::Array(_) => 0,
        }
    }
    let JValue::Array(root) = value else {
        return scalar(value);
    };
    // Array.prototype.join(","): null elements are empty, nested arrays
    // are joined in place.
    let mut total = 0usize;
    let mut stack = vec![root.as_slice().iter()];
    let mut first = vec![true];
    while let Some(top) = stack.last_mut() {
        let Some(item) = top.next() else {
            stack.pop();
            first.pop();
            continue;
        };
        if let Some(f) = first.last_mut() {
            if *f {
                *f = false;
            } else {
                total = total.saturating_add(1);
            }
        }
        match item {
            JValue::Null => {}
            JValue::Array(inner) => {
                stack.push(inner.as_slice().iter());
                first.push(true);
            }
            other => total = total.saturating_add(scalar(other)),
        }
    }
    total
}

fn rust_string(s: &JsString) -> Result<String> {
    s.to_rust_string()
        .map_err(|e| Error::new(ErrorKind::LoneSurrogate { index: e.index() }))
}

impl Source for JValue {
    fn kind(&self) -> SourceKind<'_, Self> {
        match self {
            JValue::Null => SourceKind::Null,
            JValue::Bool(b) => SourceKind::Bool(*b),
            JValue::Number(n) => SourceKind::Number(*n),
            JValue::String(s) => SourceKind::String(rust_string(s)),
            JValue::Array(a) => SourceKind::Array(a.as_slice().iter().collect()),
            JValue::Object(o) => {
                SourceKind::Object(o.keys().map(rust_string).zip(o.values()).collect())
            }
        }
    }
}

/// Converts an AMF 0 value to JSON, with [`ToJsonOptions::DEFAULT`].
///
/// ```
/// use utilify_amf::{amf0, json};
///
/// let v = amf0::decode(b"\x03\x00\x01a\x00\x3F\xF0\0\0\0\0\0\0\x00\x00\x09")?;
/// assert_eq!(json::amf0_to_json(&v)?.to_string(), r#"{"a":1}"#);
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn amf0_to_json(value: &amf0::Value) -> Result<JValue> {
    amf0_to_json_with(value, &ToJsonOptions::DEFAULT)
}

/// Converts an AMF 0 value to JSON.
pub fn amf0_to_json_with(value: &amf0::Value, options: &ToJsonOptions) -> Result<JValue> {
    super::amf0_to::<Utilify>(value, options)
}

/// Converts an AMF 3 value to JSON, with [`ToJsonOptions::DEFAULT`].
pub fn amf3_to_json(value: &amf3::Value) -> Result<JValue> {
    amf3_to_json_with(value, &ToJsonOptions::DEFAULT)
}

/// Converts an AMF 3 value to JSON.
pub fn amf3_to_json_with(value: &amf3::Value, options: &ToJsonOptions) -> Result<JValue> {
    super::amf3_to::<Utilify>(value, options)
}

/// Converts JSON to an AMF 0 value: objects become anonymous objects
/// (§2.5), arrays strict arrays (§2.12), strings with more than 65535 UTF-8
/// bytes long strings (§2.14). A string with a lone surrogate is
/// [`ErrorKind::LoneSurrogate`].
///
/// ```
/// use utilify_amf::{amf0, json};
///
/// let v = json::amf0_from_json(&utilify_js_json::parse(r#"{"a":[true]}"#)?)?;
/// assert_eq!(amf0::encode(&v)?, b"\x03\x00\x01a\x0A\0\0\0\x01\x01\x01\x00\x00\x09");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn amf0_from_json(value: &JValue) -> Result<amf0::Value> {
    super::to_amf0(value)
}

/// Converts JSON to an AMF 3 value: objects become anonymous dynamic
/// objects, arrays dense arrays, integral numbers in the 29-bit range
/// integers.
///
/// ```
/// use utilify_amf::{amf3, json};
///
/// let v = json::amf3_from_json(&utilify_js_json::parse(r#"[1, 1.5]"#)?)?;
/// assert_eq!(amf3::encode(&v)?, b"\x09\x05\x01\x04\x01\x05\x3F\xF8\0\0\0\0\0\0");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn amf3_from_json(value: &JValue) -> Result<amf3::Value> {
    super::to_amf3(value)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use alloc::sync::Arc;

    use super::super::KEY_TEXT_BYTES;
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn js_string_bytes_matches_to_js_string() {
        let cases = [
            "null",
            "true",
            "false",
            "1.5",
            "-0",
            "1e21",
            r#""""#,
            r#""aé€😀""#,
            "{}",
            r#"{"a":1}"#,
            "[]",
            "[null]",
            "[null,null]",
            r#"[1,[2,[3,null]],"x",{},[],true]"#,
            "[[],[[]],[]]",
        ];
        for text in cases {
            let v = utilify_js_json::parse(text).unwrap();
            let expected = v.to_js_string().to_rust_string().unwrap().len();
            assert_eq!(js_string_bytes(&v), expected, "{text}");
        }
    }

    #[test]
    fn js_string_bytes_counts_lone_surrogates_as_three() {
        let s = JsString::from_code_units(&[0xD800, 0xD800, 0xDC00, 0xDC00, 0x41]);
        // lone high (3), pair (4), lone low (3), "A" (1).
        assert_eq!(js_string_bytes(&JValue::String(s)), 11);
    }

    fn key_text_bytes(f: impl FnOnce()) -> usize {
        KEY_TEXT_BYTES.with(|c| c.set(0));
        f();
        KEY_TEXT_BYTES.with(core::cell::Cell::get)
    }

    const N: usize = 2048;

    fn long_name() -> Arc<str> {
        "k".repeat(N).into()
    }

    /// Converts `v` and checks it is one member, `value` `N - 1`, for which
    /// the key text was read twice (hashed once, copied once).
    fn assert_one_member_linear(v: &amf3::Value) {
        let mut json = None;
        let bytes = key_text_bytes(|| json = Some(amf3_to_json(v).unwrap()));
        let json = json.unwrap();
        let o = json.as_object().unwrap();
        assert_eq!(o.len(), 1);
        assert_eq!(
            o.get(&*"k".repeat(N)),
            Some(&JValue::Number((N - 1) as f64))
        );
        assert_eq!(bytes, 2 * N);
    }

    fn ints() -> impl Iterator<Item = amf3::Value> {
        (0..N as i32).map(amf3::Value::Integer)
    }

    #[test]
    fn repeated_dynamic_names_are_linear() {
        let k = long_name();
        let v = amf3::Value::Object(amf3::Object::anonymous(
            ints().map(|i| (k.clone(), i)).collect(),
        ));
        assert_one_member_linear(&v);
    }

    #[test]
    fn repeated_sealed_names_are_linear() {
        let k = long_name();
        let v = amf3::Value::Object(amf3::Object {
            traits: Arc::new(amf3::Traits {
                class_name: "".into(),
                sealed_names: vec![k; N],
                dynamic: false,
                externalizable: false,
            }),
            sealed: ints().collect(),
            dynamic: Vec::new(),
            external: None,
        });
        assert_one_member_linear(&v);
    }

    #[test]
    fn repeated_associative_keys_are_linear() {
        let k = long_name();
        let v = amf3::Value::Array(amf3::Array {
            associative: ints().map(|i| (k.clone(), i)).collect(),
            dense: Vec::new(),
        });
        assert_one_member_linear(&v);
    }

    #[test]
    fn repeated_dictionary_string_keys_are_linear() {
        let k = long_name();
        let v = amf3::Value::Dictionary(amf3::Dictionary {
            weak_keys: false,
            entries: ints()
                .map(|i| (amf3::Value::String(k.clone()), i))
                .collect(),
        });
        assert_one_member_linear(&v);
    }

    #[test]
    fn repeated_keys_keep_first_position_and_last_value() {
        let a1: Arc<str> = "a".into();
        let a2: Arc<str> = "a".into();
        let v = amf3::Value::Object(amf3::Object {
            traits: Arc::new(amf3::Traits {
                class_name: "".into(),
                sealed_names: vec![a1.clone()],
                dynamic: true,
                externalizable: false,
            }),
            sealed: vec![amf3::Value::Integer(1)],
            dynamic: vec![
                ("b".into(), amf3::Value::Integer(2)),
                (a2, amf3::Value::Integer(3)),
                (a1, amf3::Value::Integer(4)),
                ("b".into(), amf3::Value::Integer(5)),
            ],
            external: None,
        });
        assert_eq!(amf3_to_json(&v).unwrap().to_string(), r#"{"a":4,"b":5}"#);
        // Dictionary: string "1" and integer 1 are the same key; integer
        // keys come first in JavaScript property order.
        let v = amf3::Value::Dictionary(amf3::Dictionary {
            weak_keys: false,
            entries: vec![
                (amf3::Value::String("x".into()), amf3::Value::Integer(1)),
                (amf3::Value::String("1".into()), amf3::Value::Integer(2)),
                (amf3::Value::Integer(2), amf3::Value::Integer(3)),
                (amf3::Value::Integer(1), amf3::Value::Integer(4)),
                (amf3::Value::Null, amf3::Value::Integer(5)),
            ],
        });
        assert_eq!(
            amf3_to_json(&v).unwrap().to_string(),
            r#"{"1":4,"2":3,"x":1,"null":5}"#
        );
        // AMF 0 properties with repeated names.
        let v = amf0::Value::Object(amf0::Object {
            class_name: None,
            properties: vec![
                ("a".into(), amf0::Value::Number(1.0)),
                ("b".into(), amf0::Value::Number(2.0)),
                ("a".into(), amf0::Value::Number(3.0)),
            ],
        });
        assert_eq!(amf0_to_json(&v).unwrap().to_string(), r#"{"a":3,"b":2}"#);
    }

    #[test]
    fn dates_match_javascript() {
        for (ms, iso) in [
            (0.0, "\"1970-01-01T00:00:00.000Z\""),
            (-1.0, "\"1969-12-31T23:59:59.999Z\""),
            (253_402_300_800_000.0, "\"+010000-01-01T00:00:00.000Z\""),
            (-62_167_219_200_001.0, "\"-000001-12-31T23:59:59.999Z\""),
            (f64::NAN, "null"),
        ] {
            assert_eq!(
                amf3_to_json(&amf3::Value::Date(ms)).unwrap().to_string(),
                iso
            );
        }
    }
}
