//! `serde` integration (feature `serde`).
//!
//! * [`Value`] serialises as the matching serde data model type: unit,
//!   bool, number, string, sequence, map (keys in ECMAScript order).
//!   Numbers that are integers with magnitude at most 2^53 (and not `-0`)
//!   serialise as `i64`, others as `f64`.
//! * Strings serialise lossily (lone surrogates become U+FFFD), since serde
//!   strings are UTF-8. Keys too, so two keys that differ only in lone
//!   surrogates reach the serializer as the same key twice (in ECMAScript
//!   order); the format decides (`serde_json::to_value` keeps the later,
//!   `serde_json::to_string` writes both).
//! * Deserialising accepts any self-describing input; integers become `f64`
//!   (rounding beyond 2^53), map keys must be strings, a repeated key keeps
//!   the last value at the first key's position (as `JSON.parse` does).
//!   Maps are always objects: with `serde_json`'s `arbitrary_precision`
//!   feature on, `serde_json` hands numbers over as a private one-member map,
//!   which this impl keeps as an object (it does not depend on that
//!   internal). Convert with the `serde_json` feature's `From` impls
//!   instead, which read such numbers exactly.
//!
//! Unlike the rest of the crate, serde (de)serialisation recurses once per
//! nesting level, so it stops at [`SERDE_MAX_DEPTH`] (128) levels with the
//! serde error instead of risking the stack.

use core::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

use crate::object::Object;
use crate::string::JsString;
use crate::value::{Array, Value};

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_992.0;

/// Elements reserved up front from a sequence's size hint: at most 32 KiB
/// of `Value`s; the array grows as elements are actually produced.
const MAX_PREALLOCATED: usize = (32 << 10) / core::mem::size_of::<Value>();

/// Deepest nesting of arrays and objects that the `serde` impls of
/// [`Value`], [`Array`] and [`Object`] serialise or deserialise (the limit
/// `serde_json` uses). When deserialising, `Some(…)` and newtype wrappers
/// (which a deserializer may nest) count as levels too. serde recurses once per level, so this bounds stack
/// use; deeper values give the serializer's or deserializer's error instead
/// of overflowing the stack. The crate's own parser and `stringify`
/// functions are iterative and use [`ParseOptions::max_depth`](crate::ParseOptions::max_depth)
/// (default 1024) instead.
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub const SERDE_MAX_DEPTH: usize = 128;

fn too_deep() -> &'static str {
    "JSON value nested deeper than utilify_js_json::SERDE_MAX_DEPTH (128) levels"
}

/// A value to serialise at nesting `depth` (the number of enclosing arrays
/// and objects).
struct Counted<'a> {
    value: &'a Value,
    depth: usize,
}

impl Serialize for Counted<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.value {
            Value::Null => serializer.serialize_unit(),
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Number(n) => {
                if n.abs() <= MAX_SAFE_INTEGER
                    && crate::number::is_small_integral(*n)
                    && !(*n == 0.0 && n.is_sign_negative())
                {
                    serializer.serialize_i64(*n as i64)
                } else {
                    serializer.serialize_f64(*n)
                }
            }
            Value::String(s) => s.serialize(serializer),
            Value::Array(a) => serialize_array(a, self.depth + 1, serializer),
            Value::Object(o) => serialize_object(o, self.depth + 1, serializer),
        }
    }
}

/// Serialises an array that is itself at nesting level `depth` (1 for a
/// top-level array).
fn serialize_array<S: Serializer>(
    a: &Array,
    depth: usize,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if depth > SERDE_MAX_DEPTH {
        return Err(serde::ser::Error::custom(too_deep()));
    }
    let mut seq = serializer.serialize_seq(Some(a.len()))?;
    for value in a.iter() {
        seq.serialize_element(&Counted { value, depth })?;
    }
    seq.end()
}

fn serialize_object<S: Serializer>(
    o: &Object,
    depth: usize,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if depth > SERDE_MAX_DEPTH {
        return Err(serde::ser::Error::custom(too_deep()));
    }
    let mut map = serializer.serialize_map(Some(o.len()))?;
    for (k, value) in o.iter() {
        map.serialize_entry(k, &Counted { value, depth })?;
    }
    map.end()
}

/// Fails with the serializer's error if nested deeper than
/// [`SERDE_MAX_DEPTH`].
impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Counted {
            value: self,
            depth: 0,
        }
        .serialize(serializer)
    }
}

impl Serialize for JsString {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string_lossy())
    }
}

/// Fails with the serializer's error if nested deeper than
/// [`SERDE_MAX_DEPTH`].
impl Serialize for Array {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_array(self, 1, serializer)
    }
}

/// Fails with the serializer's error if nested deeper than
/// [`SERDE_MAX_DEPTH`].
impl Serialize for Object {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_object(self, 1, serializer)
    }
}

/// Deserialises a value at nesting `depth` (enclosing arrays and objects).
#[derive(Clone, Copy)]
struct ValueSeed {
    depth: usize,
}

impl<'de> de::DeserializeSeed<'de> for ValueSeed {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor { depth: self.depth })
    }
}

struct ValueVisitor {
    depth: usize,
}

impl ValueVisitor {
    /// The depth of a container opened by this visitor, or an error past
    /// the limit.
    fn enter<E: de::Error>(&self) -> Result<usize, E> {
        let depth = self.depth + 1;
        if depth > SERDE_MAX_DEPTH {
            Err(E::custom(too_deep()))
        } else {
            Ok(depth)
        }
    }
}

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v as f64))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v as f64))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Number(v))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    // `Some(…)` and newtype wrappers recurse like containers, so they are
    // charged against the same depth budget.
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        let depth = self.enter()?;
        de::DeserializeSeed::deserialize(ValueSeed { depth }, d)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        let depth = self.enter()?;
        de::DeserializeSeed::deserialize(ValueSeed { depth }, d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let depth = self.enter()?;
        let mut a = Array::with_capacity(seq.size_hint().unwrap_or(0).min(MAX_PREALLOCATED));
        while let Some(v) = seq.next_element_seed(ValueSeed { depth })? {
            a.push(v);
        }
        Ok(Value::Array(a))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let depth = self.enter()?;
        let mut o = Object::new();
        while let Some(k) = map.next_key::<JsString>()? {
            let v = map.next_value_seed(ValueSeed { depth })?;
            o.insert(k, v);
        }
        Ok(Value::Object(o))
    }
}

/// Fails with the deserializer's error if nested deeper than
/// [`SERDE_MAX_DEPTH`].
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor { depth: 0 })
    }
}

struct StringVisitor;

impl Visitor<'_> for StringVisitor {
    type Value = JsString;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<JsString, E> {
        Ok(JsString::from(v))
    }
}

impl<'de> Deserialize<'de> for JsString {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<JsString, D::Error> {
        d.deserialize_str(StringVisitor)
    }
}

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Object, D::Error> {
        match Value::deserialize(d)? {
            Value::Object(o) => Ok(o),
            other => Err(de::Error::invalid_type(
                de::Unexpected::Other(other.type_name()),
                &"a map",
            )),
        }
    }
}

impl<'de> Deserialize<'de> for Array {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Array, D::Error> {
        match Value::deserialize(d)? {
            Value::Array(a) => Ok(a),
            other => Err(de::Error::invalid_type(
                de::Unexpected::Other(other.type_name()),
                &"a sequence",
            )),
        }
    }
}
