//! `Serialize` / `Deserialize` for the AMF 0 value types.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, Deserialize, MapAccess, SeqAccess, Visitor};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq};

use super::{EcmaArray, Object, StrictArray, Value};
use crate::amf3::serde_impls::{Ctx, Limits, S3};
use crate::{Error, ErrorKind, TableKind};

struct S0<'c, 'a> {
    v: &'a Value,
    ctx: &'c Ctx<'a>,
}

fn props<'a, S: ser::Serializer>(
    p: &'a [(String, Value)],
    ctx: &Ctx<'a>,
    s: S,
) -> Result<S::Ok, S::Error> {
    let mut map = s.serialize_map(Some(p.len()))?;
    for (k, v) in p {
        ctx.charge(0, k.len()).map_err(ser::Error::custom)?;
        map.serialize_entry(k, &S0 { v, ctx })?;
    }
    map.end()
}

impl Serialize for S0<'_, '_> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let ctx = self.ctx;
        let bytes = match self.v {
            Value::String(t) | Value::LongString(t) | Value::XmlDocument(t) => t.len(),
            _ => 0,
        };
        let _guard = ctx.enter(bytes).map_err(ser::Error::custom)?;
        ctx.register0(self.v).map_err(ser::Error::custom)?;
        let addr = core::ptr::from_ref(self.v) as usize;
        match self.v {
            Value::Number(n) => s.serialize_f64(*n),
            Value::Boolean(b) => s.serialize_bool(*b),
            Value::String(t) | Value::LongString(t) | Value::XmlDocument(t) => s.serialize_str(t),
            Value::Null | Value::Undefined | Value::Unsupported => s.serialize_unit(),
            Value::Date(d) => d.serialize(s),
            Value::AvmPlus(v) => S3 { v, ctx }.serialize(s),
            Value::Reference(index) => {
                let Some(target) = ctx.amf0_target(*index) else {
                    return Err(ser::Error::custom(Error::new(
                        ErrorKind::InvalidReference {
                            table: TableKind::Amf0Object,
                            index: (*index).into(),
                        },
                    )));
                };
                let target_addr = core::ptr::from_ref(target) as usize;
                ctx.expand::<S>(TableKind::Amf0Object, (*index).into(), target_addr, || {
                    S0 { v: target, ctx }.serialize(s)
                })
            }
            container => {
                ctx.open(addr);
                let r = match container {
                    Value::Object(o) => props(&o.properties, ctx, s),
                    Value::EcmaArray(a) => props(&a.properties, ctx, s),
                    Value::StrictArray(a) => {
                        let mut seq = s.serialize_seq(Some(a.values.len()))?;
                        for v in &a.values {
                            seq.serialize_element(&S0 { v, ctx })?;
                        }
                        seq.end()
                    }
                    _ => s.serialize_unit(),
                };
                ctx.close(addr);
                r
            }
        }
    }
}

/// The serde data model of the value, with references resolved (each
/// becomes a copy of its target; a cycle is an error). Lossy: class names
/// and ECMA array counts are dropped, `undefined` becomes unit, dates are
/// [`Date`](crate::Date)s. Use [`encode`](super::encode) to write the
/// exact AMF. Limits as for [`amf3::Value`](crate::amf3::Value).
impl Serialize for Value {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize0(self, &Limits::default_limits(), s)
    }
}

fn serialize0<S: ser::Serializer>(v: &Value, limits: &Limits, s: S) -> Result<S::Ok, S::Error> {
    let ctx = Ctx::for_amf0(v, limits).map_err(ser::Error::custom)?;
    S0 { v, ctx: &ctx }.serialize(s)
}

/// A [`Value`] to serialise with the limits of some [`EncodeOptions`](crate::EncodeOptions)
/// (see [`Value::serialize_with`]).
#[derive(Debug, Clone, Copy)]
pub struct SerializeWith<'a> {
    value: &'a Value,
    options: &'a crate::EncodeOptions,
}

impl Value {
    /// The value, serialised with `options`' `serde_max_depth` and
    /// `max_buffered_bytes` instead of the defaults the plain `Serialize`
    /// uses.
    #[must_use]
    pub fn serialize_with<'a>(&'a self, options: &'a crate::EncodeOptions) -> SerializeWith<'a> {
        SerializeWith {
            value: self,
            options,
        }
    }
}

impl Serialize for SerializeWith<'_> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize0(self.value, &Limits::from_options(self.options), s)
    }
}

/// Builds a value from any serde data: booleans and numbers (doubles),
/// strings (long strings past 65535 bytes), bytes and sequences (strict
/// arrays), maps with string keys (anonymous objects), unit and none
/// (`null`).
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an AMF 0 value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Boolean(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v as f64))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v as f64))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Number(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_bytes<E>(self, v: &[u8]) -> Result<Value, E> {
        Ok(Value::StrictArray(StrictArray {
            values: v.iter().map(|&b| Value::Number(b.into())).collect(),
        }))
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_some<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Value::deserialize(d)
    }

    fn visit_newtype_struct<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Value::deserialize(d)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values =
            Vec::with_capacity(crate::read::initial_capacity(seq.size_hint().unwrap_or(0)));
        while let Some(v) = seq.next_element()? {
            values.push(v);
        }
        Ok(Value::StrictArray(StrictArray { values }))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut properties = Vec::new();
        while let Some((k, v)) = map.next_entry::<String, Value>()? {
            properties.push((k, v));
        }
        Ok(Value::Object(Object {
            class_name: None,
            properties,
        }))
    }
}

/// The properties as a map, with references resolved.
impl Serialize for EcmaArray {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Value::EcmaArray(self.clone()).serialize(s)
    }
}
