//! Serialize / Deserialize for [`Value`] and [`Integer`].

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq, Serializer};

use super::RAW_STR_TOKEN;
use super::VALUE_TOKEN;
use super::extension::{ByteBuf, Bytes};
use crate::decode::{DEFAULT_MAX_RECURSION, DecodeOptions};
use crate::value::{Array, Integer, Map, Str, Value};

/// Serializes the MessagePack data model one to one (an invalid-UTF-8
/// String stays a String in MessagePack and becomes bytes elsewhere).
/// Serde serialization recurses once per level, so values nested deeper
/// than [`DEFAULT_MAX_RECURSION`] are an error instead of a stack overflow;
/// [`encode`](crate::encode) is iterative and takes any depth.
impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Guarded(self, 0).serialize(s)
    }
}

struct Guarded<'a>(&'a Value, usize);

impl Serialize for Guarded<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Guarded(v, depth) = *self;
        let child = |c| Guarded(c, depth + 1);
        if matches!(v, Value::Array(_) | Value::Map(_)) && depth >= DEFAULT_MAX_RECURSION {
            return Err(ser::Error::custom(format_args!(
                "value nested deeper than {DEFAULT_MAX_RECURSION}"
            )));
        }
        match v {
            Value::Nil => s.serialize_unit(),
            Value::Bool(b) => s.serialize_bool(*b),
            Value::Integer(n) => n.serialize(s),
            Value::Float(f) => s.serialize_f64(*f),
            Value::String(st) => match st.as_str() {
                Some(t) => s.serialize_str(t),
                None => s.serialize_newtype_struct(RAW_STR_TOKEN, &Bytes(st.as_bytes())),
            },
            Value::Binary(b) => s.serialize_bytes(b),
            Value::Array(a) => {
                let mut seq = s.serialize_seq(Some(a.len()))?;
                for item in a.iter() {
                    seq.serialize_element(&child(item))?;
                }
                seq.end()
            }
            Value::Map(m) => {
                let mut map = s.serialize_map(Some(m.len()))?;
                for (k, val) in m.iter() {
                    map.serialize_entry(&child(k), &child(val))?;
                }
                map.end()
            }
            Value::Extension(e) => e.serialize(s),
            Value::Timestamp(t) => t.serialize(s),
        }
    }
}

/// From this crate's [`Deserializer`](crate::Deserializer): the iterative
/// core decoder with the deserializer's options (no recursion, same errors
/// as [`decode`](crate::decode)). From other formats: any self-describing
/// value (bytes become Binary, unit and none Nil), at most
/// [`DEFAULT_MAX_RECURSION`] deep (serde recursion). Through serde's
/// buffering (untagged enums, flatten), extensions keep their form: a
/// newtype around `(type, data)` whose type arrives as an `i8`, as this
/// crate's `deserialize_any` gives it, becomes an extension again (a
/// timestamp for a valid type -1 payload).
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_newtype_struct(VALUE_TOKEN, TopVisitor)
    }
}

/// Receives either this crate's transport (flags, bytes) or, from other
/// deserializers, the value itself through `visit_newtype_struct`.
struct TopVisitor;

impl<'de> Visitor<'de> for TopVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a MessagePack value")
    }

    /// From other deserializers, and from serde's buffering (which unwraps
    /// the extension newtype of this crate's `deserialize_any` here): the
    /// value, with the extension form `(type: i8, data: bytes)` read as an
    /// extension.
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor {
            depth: 0,
            newtype: true,
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let flags: u64 = seq
            .next_element()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        let bytes: RawBytes<'de> = seq
            .next_element()?
            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
        DecodeOptions::new()
            .allow_invalid_utf8(flags & 1 != 0)
            .timestamps(flags & 2 != 0)
            .max_depth(usize::MAX)
            .decode(bytes.as_slice())
            .map_err(de::Error::custom)
    }
}

/// Borrowed or owned bytes.
enum RawBytes<'de> {
    Borrowed(&'de [u8]),
    Owned(Vec<u8>),
}

impl RawBytes<'_> {
    fn as_slice(&self) -> &[u8] {
        match self {
            RawBytes::Borrowed(b) => b,
            RawBytes::Owned(b) => b,
        }
    }
}

impl<'de> Deserialize<'de> for RawBytes<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RawBytes<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bytes")
            }
            fn visit_borrowed_bytes<E: de::Error>(self, v: &'de [u8]) -> Result<RawBytes<'de>, E> {
                Ok(RawBytes::Borrowed(v))
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<RawBytes<'de>, E> {
                Ok(RawBytes::Owned(v.to_vec()))
            }
            fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<RawBytes<'de>, E> {
                Ok(RawBytes::Owned(v))
            }
        }
        d.deserialize_bytes(V)
    }
}

/// A value at `depth` (containers above it).
#[derive(Clone, Copy)]
struct Seed(usize);

impl<'de> DeserializeSeed<'de> for Seed {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor {
            depth: self.0,
            newtype: false,
        })
    }
}

/// `newtype`: the value is the content of a newtype struct, which is how
/// this crate's `deserialize_any` presents an extension (`(type: i8,
/// data: bytes)`) and how serde's buffering (untagged enums, flatten)
/// replays it.
struct ValueVisitor {
    depth: usize,
    newtype: bool,
}

impl ValueVisitor {
    fn child<E: de::Error>(&self) -> Result<Seed, E> {
        if self.depth >= DEFAULT_MAX_RECURSION {
            return Err(E::custom(format_args!(
                "nesting deeper than {DEFAULT_MAX_RECURSION}"
            )));
        }
        Ok(Seed(self.depth + 1))
    }
}

/// The first element of a newtype's sequence: an extension type (an `i8`)
/// or an ordinary value.
enum Head {
    Type(i8),
    Value(Value),
}

struct HeadSeed(usize);

impl<'de> DeserializeSeed<'de> for HeadSeed {
    type Value = Head;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Head, D::Error> {
        d.deserialize_any(HeadVisitor(self.0))
    }
}

struct HeadVisitor(usize);

macro_rules! head_delegate {
    ($($f:ident($t:ty)),*) => {$(
        fn $f<E: de::Error>(self, v: $t) -> Result<Head, E> {
            self.inner().$f(v).map(Head::Value)
        }
    )*};
}

impl HeadVisitor {
    fn inner(&self) -> ValueVisitor {
        ValueVisitor {
            depth: self.0,
            newtype: false,
        }
    }
}

impl<'de> Visitor<'de> for HeadVisitor {
    type Value = Head;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_i8<E: de::Error>(self, v: i8) -> Result<Head, E> {
        Ok(Head::Type(v))
    }

    head_delegate!(
        visit_bool(bool),
        visit_i64(i64),
        visit_u64(u64),
        visit_i128(i128),
        visit_u128(u128),
        visit_f32(f32),
        visit_f64(f64),
        visit_str(&str),
        visit_string(String),
        visit_bytes(&[u8]),
        visit_byte_buf(Vec<u8>)
    );

    fn visit_none<E: de::Error>(self) -> Result<Head, E> {
        self.inner().visit_none().map(Head::Value)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Head, E> {
        self.inner().visit_unit().map(Head::Value)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Head, D::Error> {
        self.inner().visit_some(d).map(Head::Value)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Head, D::Error> {
        self.inner().visit_newtype_struct(d).map(Head::Value)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Head, A::Error> {
        self.inner().visit_seq(seq).map(Head::Value)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Head, A::Error> {
        self.inner().visit_map(map).map(Head::Value)
    }
}

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_i128<E: de::Error>(self, v: i128) -> Result<Value, E> {
        Integer::try_from(v)
            .map(Value::Integer)
            .map_err(|_| E::custom("integer outside the MessagePack range"))
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<Value, E> {
        u64::try_from(v)
            .map(Value::from)
            .map_err(|_| E::custom("integer outside the MessagePack range"))
    }

    fn visit_f32<E: de::Error>(self, v: f32) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Float(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Value, E> {
        Ok(Value::Binary(v.to_vec()))
    }

    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Value, E> {
        Ok(Value::Binary(v))
    }

    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Nil)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Nil)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Seed(self.depth).deserialize(d)
    }

    /// Transparent, except that the extension form `(type: i8, data:
    /// bytes)` becomes an extension again (a timestamp for a valid type -1
    /// payload, as decoding gives).
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor {
            depth: self.depth,
            newtype: true,
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let seed = self.child()?;
        let mut items = Vec::new();
        if self.newtype {
            match seq.next_element_seed(HeadSeed(seed.0))? {
                None => return Ok(Value::Array(Array::new())),
                Some(Head::Type(type_id)) => {
                    let ByteBuf(data) = seq.next_element()?.ok_or_else(|| {
                        de::Error::invalid_length(1, &"an extension (type, data)")
                    })?;
                    if seq.next_element::<de::IgnoredAny>()?.is_some() {
                        return Err(de::Error::invalid_length(3, &"an extension (type, data)"));
                    }
                    if type_id == -1 {
                        if let Ok(t) = crate::decode::parse_timestamp(&data, 0) {
                            return Ok(Value::Timestamp(t));
                        }
                    }
                    return Ok(Value::Extension(crate::value::Extension { type_id, data }));
                }
                Some(Head::Value(v)) => items.push(v),
            }
        }
        while let Some(v) = seq.next_element_seed(seed)? {
            items.push(v);
        }
        Ok(Value::Array(Array::from(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let seed = self.child()?;
        let mut m = Map::new();
        while let Some(k) = map.next_key_seed(seed)? {
            let v = map.next_value_seed(seed)?;
            m.push(k, v);
        }
        Ok(Value::Map(m))
    }
}

impl Serialize for Integer {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.as_u64() {
            Some(u) => s.serialize_u64(u),
            None => s.serialize_i64(self.as_i64().unwrap_or(i64::MIN)),
        }
    }
}

impl<'de> Deserialize<'de> for Integer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Integer;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an integer from -(2^63) to 2^64-1")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Integer, E> {
                Ok(Integer::from(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Integer, E> {
                Ok(Integer::from(v))
            }
            fn visit_i128<E: de::Error>(self, v: i128) -> Result<Integer, E> {
                Integer::try_from(v)
                    .map_err(|_| E::invalid_value(de::Unexpected::Other("i128"), &self))
            }
            fn visit_u128<E: de::Error>(self, v: u128) -> Result<Integer, E> {
                u64::try_from(v)
                    .map(Integer::from)
                    .map_err(|_| E::invalid_value(de::Unexpected::Other("u128"), &self))
            }
        }
        d.deserialize_any(V)
    }
}

/// A String as text (valid UTF-8) or, in MessagePack, raw str bytes.
impl Serialize for Str {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.as_str() {
            Some(t) => s.serialize_str(t),
            None => s.serialize_newtype_struct(RAW_STR_TOKEN, &Bytes(self.as_bytes())),
        }
    }
}
