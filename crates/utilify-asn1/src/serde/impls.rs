//! `Serialize` / `Deserialize` for the typed universal values, on the private
//! protocol of [`super::proto`]: one reserved newtype name per type, all
//! metadata in the payload, so every format round-trips them.

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserialize, Deserializer, SeqAccess, Visitor};
use ::serde::ser::{Serialize, Serializer};

use super::proto::names;
use crate::tag::universal;
use crate::types::bitstring::BitString;
use crate::types::integer::Integer;
use crate::types::oid::Oid;
use crate::types::real::Real;
use crate::types::strings::{CharString, StringType};
use crate::types::time::{Time, TimeKind};

/// Serialises as bytes.
pub(crate) struct BytesSer<'a>(pub(crate) &'a [u8]);

impl Serialize for BytesSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

/// Bytes, borrowed when the deserializer allows.
pub(crate) struct CowBytes<'a>(pub(crate) Cow<'a, [u8]>);

pub(crate) struct CowBytesVisitor;

impl<'de> Visitor<'de> for CowBytesVisitor {
    type Value = Cow<'de, [u8]>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bytes")
    }
    fn visit_borrowed_bytes<E: de::Error>(self, v: &'de [u8]) -> Result<Self::Value, E> {
        Ok(Cow::Borrowed(v))
    }
    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
        Ok(Cow::Owned(v.to_vec()))
    }
    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Self::Value, E> {
        Ok(Cow::Owned(v))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut v = Vec::new();
        while let Some(b) = seq.next_element::<u8>()? {
            v.push(b);
        }
        Ok(Cow::Owned(v))
    }
    /// A newtype around bytes (a foreign format's form of a reserved
    /// newtype).
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_bytes(CowBytesVisitor)
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for CowBytes<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_bytes(CowBytesVisitor).map(CowBytes)
    }
}

/// Text, borrowed when the deserializer allows.
pub(crate) struct CowStr<'a>(pub(crate) Cow<'a, str>);

impl<'de: 'a, 'a> Deserialize<'de> for CowStr<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Cow<'de, str>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }
            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(Cow::Borrowed(v))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Cow::Owned(v.into()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Cow::Owned(v))
            }
        }
        d.deserialize_str(V).map(CowStr)
    }
}

/// Deserialize a two-field payload `(A, B)` delivered either as this
/// crate's sequence or as a foreign format's newtype around a tuple.
fn pair<'de, D, A, B>(d: D, name: &'static str) -> Result<(A, B), D::Error>
where
    D: Deserializer<'de>,
    A: Deserialize<'de>,
    B: Deserialize<'de>,
{
    struct Pair<A, B>(PhantomData<(A, B)>);
    impl<'de, A: Deserialize<'de>, B: Deserialize<'de>> Visitor<'de> for Pair<A, B> {
        type Value = (A, B);
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a two-field ASN.1 value payload")
        }
        fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
            let a = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(0, &self))?;
            let b = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(1, &self))?;
            Ok((a, b))
        }
        fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_tuple(2, self)
        }
    }
    d.deserialize_newtype_struct(name, Pair(PhantomData))
}

/// Deserialize a bytes payload (this crate's direct form or a foreign
/// newtype around bytes).
fn bytes_payload<'de, D: Deserializer<'de>>(
    d: D,
    name: &'static str,
) -> Result<Cow<'de, [u8]>, D::Error> {
    d.deserialize_newtype_struct(name, CowBytesVisitor)
}

impl Serialize for Integer<'_> {
    /// Human-readable formats get the decimal (or `0x` hex, see
    /// [`Integer`]'s `Display`) string.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return s.serialize_str(&self.to_string());
        }
        s.serialize_newtype_struct(names::INTEGER, &BytesSer(self.as_bytes()))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Integer<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            struct V;
            impl Visitor<'_> for V {
                type Value = Integer<'static>;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("an integer")
                }
                fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                    Ok(Integer::from(v))
                }
                fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                    Ok(Integer::from(v))
                }
                fn visit_i128<E: de::Error>(self, v: i128) -> Result<Self::Value, E> {
                    Ok(Integer::from(v))
                }
                fn visit_u128<E: de::Error>(self, v: u128) -> Result<Self::Value, E> {
                    Ok(Integer::from(v))
                }
                /// Everything `Display` writes: decimal, or `0x` hex above
                /// 1024 bits, with an optional `-`.
                fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                    Integer::parse_text(v).map_err(E::custom)
                }
            }
            return d.deserialize_any(V);
        }
        let b = bytes_payload(d, names::INTEGER)?;
        Integer::new(b).map_err(de::Error::custom)
    }
}

impl Serialize for Real<'_> {
    /// The X.690 contents octets in every format (an `f64` would lose
    /// precision and the special values).
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(names::REAL, &BytesSer(self.as_bytes()))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Real<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let b = bytes_payload(d, names::REAL)?;
        Real::new(b).map_err(de::Error::custom)
    }
}

impl Serialize for Oid<'_> {
    /// Payload `(relative, contents)`; human-readable formats get
    /// `(relative, dotted text)`.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return (self.is_relative(), self.to_dotted()).serialize(s);
        }
        s.serialize_newtype_struct(names::OID, &(self.is_relative(), BytesSer(self.as_bytes())))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Oid<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            let (relative, text) = <(bool, String)>::deserialize(d)?;
            return if relative {
                Oid::parse_relative(&text)
            } else {
                text.parse::<Oid<'static>>()
            }
            .map_err(de::Error::custom);
        }
        let (relative, b): (bool, CowBytes<'de>) = pair(d, names::OID)?;
        if relative {
            Oid::new_relative(b.0)
        } else {
            Oid::new(b.0)
        }
        .map_err(de::Error::custom)
    }
}

impl Serialize for BitString<'_> {
    /// Payload `(unused bits, bytes)`, the bytes borrowed.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(
            names::BIT_STRING,
            &(self.unused_bits(), BytesSer(self.as_bytes())),
        )
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for BitString<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (unused, b): (u8, CowBytes<'de>) = pair(d, names::BIT_STRING)?;
        BitString::new(b.0, unused).map_err(de::Error::custom)
    }
}

impl Serialize for CharString<'_> {
    /// Payload `(universal tag number, text)`, the text borrowed.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(
            names::CHAR_STRING,
            &(self.kind().tag_number() as u8, self.as_str()),
        )
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for CharString<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (n, text): (u8, CowStr<'de>) = pair(d, names::CHAR_STRING)?;
        let kind = StringType::from_tag_number(u64::from(n))
            .ok_or_else(|| de::Error::custom("not a character string type"))?;
        CharString::new(kind, text.0).map_err(de::Error::custom)
    }
}

impl Serialize for Time<'_> {
    /// Payload `(universal tag number, characters)`.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let n = self.kind.tag_number() as u8;
        if s.is_human_readable() {
            return (n, self.as_str()).serialize(s);
        }
        s.serialize_newtype_struct(names::TIME, &(n, BytesSer(&self.raw)))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Time<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (n, raw): (u8, Cow<'de, [u8]>) = if d.is_human_readable() {
            let (n, t) = <(u8, String)>::deserialize(d)?;
            (n, Cow::Owned(t.into_bytes()))
        } else {
            let (n, b): (u8, CowBytes<'de>) = pair(d, names::TIME)?;
            (n, b.0)
        };
        let kind = match u64::from(n) {
            universal::UTC_TIME => TimeKind::UtcTime,
            universal::GENERALIZED_TIME => TimeKind::GeneralizedTime,
            _ => return Err(de::Error::custom("not a time type")),
        };
        Time::new(kind, raw).map_err(de::Error::custom)
    }
}
