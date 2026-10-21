//! `serde` support for the value types.
//!
//! * [`Tag`]: the ISO/EMV hex notation (`"9F02"`) in human-readable
//!   formats, the encoded tag bytes in compact ones. Deserialisation also
//!   accepts the other form and the raw integer (`0x9F02`), and rejects
//!   malformed tags.
//! * [`ber::Record`](crate::ber::Record) and
//!   [`fixed::Record`](crate::fixed::Record): a struct `{ tag, value,
//!   offset }` with the value as bytes (`offset` may be omitted and
//!   defaults to 0).
//!
//! BER-TLV itself is not a serde data format: it has no type information or
//! field names to map serde's data model onto.

use crate::ber::Tag;
use ::serde::de::{self, Deserialize, Deserializer, Visitor};
use ::serde::ser::{Serialize, Serializer};
use core::fmt;

impl Serialize for Tag {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let bytes = self.to_bytes();
        if s.is_human_readable() {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            let mut buf = [0u8; 8];
            for (i, b) in bytes.iter().enumerate() {
                buf[2 * i] = HEX[usize::from(b >> 4)];
                buf[2 * i + 1] = HEX[usize::from(b & 0xF)];
            }
            let text = core::str::from_utf8(&buf[..2 * bytes.len()])
                .map_err(::serde::ser::Error::custom)?;
            s.serialize_str(text)
        } else {
            s.serialize_bytes(&bytes)
        }
    }
}

struct TagVisitor;

impl<'de> Visitor<'de> for TagVisitor {
    type Value = Tag;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a BER-TLV tag as hex (\"9F02\"), bytes or an integer")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Tag, E> {
        v.parse()
            .map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self))
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Tag, E> {
        Tag::from_bytes(v).ok_or_else(|| E::invalid_value(de::Unexpected::Bytes(v), &self))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Tag, E> {
        u32::try_from(v)
            .ok()
            .and_then(Tag::from_raw)
            .ok_or_else(|| E::invalid_value(de::Unexpected::Unsigned(v), &self))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Tag, E> {
        u64::try_from(v)
            .map_err(|_| E::invalid_value(de::Unexpected::Signed(v), &self))
            .and_then(|v| self.visit_u64(v))
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Tag, A::Error> {
        let mut bytes = [0u8; 4];
        let mut n = 0;
        while let Some(b) = seq.next_element::<u8>()? {
            if n == bytes.len() {
                return Err(de::Error::invalid_length(n + 1, &self));
            }
            bytes[n] = b;
            n += 1;
        }
        self.visit_bytes(&bytes[..n])
    }
}

impl<'de> Deserialize<'de> for Tag {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Tag, D::Error> {
        if d.is_human_readable() {
            d.deserialize_any(TagVisitor)
        } else {
            d.deserialize_bytes(TagVisitor)
        }
    }
}

#[cfg(feature = "alloc")]
mod records {
    use super::*;
    use ::serde::ser::SerializeStruct;
    use alloc::vec::Vec;
    use core::marker::PhantomData;

    /// Serialises a byte slice with `serialize_bytes`.
    struct AsBytes<'a>(&'a [u8]);

    impl Serialize for AsBytes<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }

    /// Deserialises bytes from a byte string or a sequence of `u8`.
    struct ByteBuf(Vec<u8>);

    impl<'de> Deserialize<'de> for ByteBuf {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ByteBuf, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = ByteBuf;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("bytes")
                }
                fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<ByteBuf, E> {
                    Ok(ByteBuf(v.to_vec()))
                }
                fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<ByteBuf, E> {
                    Ok(ByteBuf(v))
                }
                fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<ByteBuf, A::Error> {
                    // The size hint is not trusted for allocation.
                    let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
                    while let Some(b) = seq.next_element::<u8>()? {
                        out.push(b);
                    }
                    Ok(ByteBuf(out))
                }
            }
            d.deserialize_byte_buf(V)
        }
    }

    const FIELDS: &[&str] = &["tag", "value", "offset"];

    enum FieldId {
        Tag,
        Value,
        Offset,
        Other,
    }

    impl<'de> Deserialize<'de> for FieldId {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<FieldId, D::Error> {
            struct V;
            impl Visitor<'_> for V {
                type Value = FieldId;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("a record field")
                }
                fn visit_str<E: de::Error>(self, v: &str) -> Result<FieldId, E> {
                    Ok(match v {
                        "tag" => FieldId::Tag,
                        "value" => FieldId::Value,
                        "offset" => FieldId::Offset,
                        _ => FieldId::Other,
                    })
                }
                fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<FieldId, E> {
                    Ok(match v {
                        b"tag" => FieldId::Tag,
                        b"value" => FieldId::Value,
                        b"offset" => FieldId::Offset,
                        _ => FieldId::Other,
                    })
                }
                fn visit_u64<E: de::Error>(self, v: u64) -> Result<FieldId, E> {
                    Ok(match v {
                        0 => FieldId::Tag,
                        1 => FieldId::Value,
                        2 => FieldId::Offset,
                        _ => FieldId::Other,
                    })
                }
            }
            d.deserialize_identifier(V)
        }
    }

    /// `(tag, value, offset)` of a record struct.
    struct Parts<T>(T, Vec<u8>, u64);

    struct PartsVisitor<T>(&'static str, PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for PartsVisitor<T> {
        type Value = Parts<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a {} struct", self.0)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Parts<T>, A::Error> {
            let tag = seq
                .next_element::<T>()?
                .ok_or_else(|| de::Error::invalid_length(0, &self))?;
            let value = seq
                .next_element::<ByteBuf>()?
                .ok_or_else(|| de::Error::invalid_length(1, &self))?;
            let offset = seq.next_element::<u64>()?.unwrap_or(0);
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(4, &self));
            }
            Ok(Parts(tag, value.0, offset))
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Parts<T>, A::Error> {
            let mut tag = None;
            let mut value = None;
            let mut offset = None;
            while let Some(key) = map.next_key::<FieldId>()? {
                match key {
                    FieldId::Tag => {
                        if tag.is_some() {
                            return Err(de::Error::duplicate_field("tag"));
                        }
                        tag = Some(map.next_value::<T>()?);
                    }
                    FieldId::Value => {
                        if value.is_some() {
                            return Err(de::Error::duplicate_field("value"));
                        }
                        value = Some(map.next_value::<ByteBuf>()?.0);
                    }
                    FieldId::Offset => {
                        if offset.is_some() {
                            return Err(de::Error::duplicate_field("offset"));
                        }
                        offset = Some(map.next_value::<u64>()?);
                    }
                    FieldId::Other => {
                        map.next_value::<de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Parts(
                tag.ok_or_else(|| de::Error::missing_field("tag"))?,
                value.ok_or_else(|| de::Error::missing_field("value"))?,
                offset.unwrap_or(0),
            ))
        }
    }

    fn serialize_record<S: Serializer, T: Serialize>(
        s: S,
        name: &'static str,
        tag: &T,
        value: &[u8],
        offset: u64,
    ) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct(name, 3)?;
        st.serialize_field("tag", tag)?;
        st.serialize_field("value", &AsBytes(value))?;
        st.serialize_field("offset", &offset)?;
        st.end()
    }

    impl<V: AsRef<[u8]>> Serialize for crate::ber::Record<V> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize_record(s, "Record", &self.tag, self.value.as_ref(), self.offset)
        }
    }

    impl<'de, V: From<Vec<u8>>> Deserialize<'de> for crate::ber::Record<V> {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let Parts(tag, value, offset) = d.deserialize_struct(
                "Record",
                FIELDS,
                PartsVisitor::<Tag>("BER-TLV record", PhantomData),
            )?;
            Ok(crate::ber::Record {
                tag,
                value: V::from(value),
                offset,
            })
        }
    }

    impl<V: AsRef<[u8]>> Serialize for crate::fixed::Record<V> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize_record(s, "Record", &self.tag, self.value.as_ref(), self.offset)
        }
    }

    impl<'de, V: From<Vec<u8>>> Deserialize<'de> for crate::fixed::Record<V> {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let Parts(tag, value, offset) = d.deserialize_struct(
                "Record",
                FIELDS,
                PartsVisitor::<u64>("fixed-size TLV record", PhantomData),
            )?;
            Ok(crate::fixed::Record {
                tag,
                value: V::from(value),
                offset,
            })
        }
    }
}
