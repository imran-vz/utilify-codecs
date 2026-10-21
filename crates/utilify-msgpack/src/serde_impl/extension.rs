//! Extensions through serde: [`Extension`] and [`Timestamp`] impls, the
//! [`Ext`] wrapper and the [`ext`] field helper.

use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, Deserialize, Deserializer, SeqAccess, Visitor};
use serde::ser::{Serialize, Serializer};

use super::{EXT_TOKEN, PAYLOAD_TOKEN, TIMESTAMP_TOKEN};
use crate::extension::{ExtensionError, ExtensionType, Payload, typed};
use crate::time::Timestamp;
use crate::value::Extension;

/// Serializes as serde bytes.
pub(crate) struct Bytes<'a>(pub(crate) &'a [u8]);

impl Serialize for Bytes<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

/// The payload of an [`ExtensionType`] value, as the reserved newtype
/// [`PAYLOAD_TOKEN`] around a sequence of known length of `u8`s (this
/// crate's serializer writes it as an extension; other formats see a byte
/// sequence, as for a raw [`Extension`]).
struct PayloadOf<'a, T>(&'a T);

impl<T: ExtensionType> Serialize for PayloadOf<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(PAYLOAD_TOKEN, &Pieces(self.0))
    }
}

struct Pieces<'a, T>(&'a T);

impl<T: ExtensionType> Serialize for Pieces<'_, T> {
    /// Two calls of `write_payload`: one to measure and hash the payload
    /// (nothing stored), one to emit its bytes; a different length or hash
    /// on the second call is an error (detection of a non-repeatable
    /// producer, with high probability; repeatability is the contract).
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use crate::encode::{FNV_OFFSET, fnv1a};
        use serde::ser::{Error, SerializeSeq};
        let changed = || {
            S::Error::custom("ExtensionType::write_payload wrote different bytes when called again")
        };
        let (mut len, mut hash) = (0usize, FNV_OFFSET);
        let mut measure = |piece: &[u8]| {
            len = len
                .checked_add(piece.len())
                .filter(|&n| n <= u32::MAX as usize)
                .ok_or_else(|| ExtensionError::new("extension payload longer than 2^32-1 bytes"))?;
            hash = fnv1a(hash, piece);
            Ok(())
        };
        self.0
            .write_payload(&mut Payload::new(&mut measure))
            .map_err(S::Error::custom)?;
        let mut seq = s.serialize_seq(Some(len))?;
        let mut failed: Option<S::Error> = None;
        let (mut sent, mut again) = (0usize, FNV_OFFSET);
        let mut emit = |piece: &[u8]| {
            sent += piece.len();
            if sent > len {
                return Err(ExtensionError::new("the payload grew"));
            }
            again = fnv1a(again, piece);
            for &b in piece {
                if let Err(e) = seq.serialize_element(&b) {
                    failed = Some(e);
                    return Err(ExtensionError::new("the payload was refused"));
                }
            }
            Ok(())
        };
        let r = self.0.write_payload(&mut Payload::new(&mut emit));
        if let Err(e) = r {
            return Err(failed.unwrap_or_else(|| {
                if sent > len {
                    changed()
                } else {
                    S::Error::custom(e)
                }
            }));
        }
        if sent != len || again != hash {
            return Err(changed());
        }
        seq.end()
    }
}

/// Bytes from serde bytes or a sequence of `u8`.
pub(crate) struct ByteBuf(pub(crate) Vec<u8>);

impl<'de> Deserialize<'de> for ByteBuf {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_byte_buf(ByteBufVisitor)
    }
}

struct ByteBufVisitor;

impl<'de> Visitor<'de> for ByteBufVisitor {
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

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ByteBuf, A::Error> {
        let mut out = Vec::new();
        while let Some(b) = seq.next_element::<u8>()? {
            out.push(b);
        }
        Ok(ByteBuf(out))
    }
}

/// An extension object: in MessagePack an ext of its type; in other
/// formats the tuple `(type_id, data)`.
impl Serialize for Extension {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(EXT_TOKEN, &(self.type_id, Bytes(&self.data)))
    }
}

/// From a MessagePack ext of any type (a timestamp too), or a
/// `(type_id, data)` pair.
impl<'de> Deserialize<'de> for Extension {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_newtype_struct(EXT_TOKEN, ExtensionVisitor)
    }
}

struct ExtensionVisitor;

impl<'de> Visitor<'de> for ExtensionVisitor {
    type Value = Extension;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a MessagePack extension")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Extension, D::Error> {
        d.deserialize_tuple(2, self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Extension, A::Error> {
        let type_id: i8 = seq
            .next_element()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        let ByteBuf(data) = seq
            .next_element()?
            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
        Ok(Extension { type_id, data })
    }
}

/// A timestamp: in MessagePack the timestamp extension (type -1, smallest
/// of 32/64/96); in other formats the tuple `(seconds, nanoseconds)`.
impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(TIMESTAMP_TOKEN, &(self.seconds(), self.nanoseconds()))
    }
}

/// From the timestamp extension (this crate's deserializer) or the pair
/// `(seconds: i64, nanoseconds: u32)` (every format).
impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_newtype_struct(TIMESTAMP_TOKEN, TimestampVisitor)
    }
}

struct TimestampVisitor;

/// The first element of a timestamp: seconds, or an extension type id
/// (which this crate presents as `i8`).
enum First {
    Seconds(i64),
    Type(i8),
}

impl<'de> Deserialize<'de> for First {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = First;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("seconds or an extension type")
            }
            fn visit_i8<E: de::Error>(self, v: i8) -> Result<First, E> {
                Ok(First::Type(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<First, E> {
                Ok(First::Seconds(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<First, E> {
                i64::try_from(v)
                    .map(First::Seconds)
                    .map_err(|_| E::invalid_value(de::Unexpected::Unsigned(v), &self))
            }
        }
        // A typed request: non-self-describing formats read an `i64`.
        d.deserialize_i64(V)
    }
}

impl<'de> Visitor<'de> for TimestampVisitor {
    type Value = Timestamp;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a MessagePack timestamp or (seconds, nanoseconds)")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Timestamp, D::Error> {
        d.deserialize_tuple(2, self)
    }

    /// Either the pair `(seconds: i64, nanoseconds: u32)` (every format;
    /// typed element requests, so bincode works), or the extension form
    /// `(type: i8, data: bytes)` that this crate's deserializer gives
    /// self-describing visitors and serde's buffering keeps (untagged
    /// enums). The forms are told apart by the first element's integer
    /// type: extension types arrive as `i8`, seconds never do.
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Timestamp, A::Error> {
        let first = seq
            .next_element::<First>()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        match first {
            First::Seconds(seconds) => {
                let nanos: u32 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                Timestamp::new(seconds, nanos).ok_or_else(|| {
                    de::Error::invalid_value(
                        de::Unexpected::Unsigned(u64::from(nanos)),
                        &"nanoseconds 0..=999999999",
                    )
                })
            }
            First::Type(type_id) => {
                let ByteBuf(data) = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                typed::<Timestamp>(type_id, &data).map_err(de::Error::custom)
            }
        }
    }
}

/// A wrapper that (de)serializes a `T: ExtensionType` as a MessagePack
/// extension of type `T::TYPE_ID`. The payload is produced twice (measured
/// and hashed, then emitted); this crate's serializer stages the emitted
/// bytes within its staging budget (`EncodeOptions::max_message_len`,
/// checked against the declared length first) and writes the extension
/// once it is complete and checked. Other formats see `(type_id, data)` with `data` a sequence of
/// `u8` of known length: the same form as a raw [`Extension`] in formats
/// that write bytes as such sequences (JSON), and readable by formats that
/// need lengths (bincode). Deserializing accepts bytes, byte buffers and
/// `u8` sequences.
///
/// ```
/// use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload};
///
/// #[derive(Debug, PartialEq)]
/// struct Rgb([u8; 3]);
///
/// impl ExtensionType for Rgb {
///     const TYPE_ID: i8 = 3;
///     fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
///         out.write(&self.0)
///     }
///     fn from_payload(data: &[u8]) -> Result<Self, ExtensionError> {
///         data.try_into().map(Rgb).map_err(|_| ExtensionError::new("3 bytes expected"))
///     }
/// }
///
/// let bytes = utilify_msgpack::to_vec(&Ext(Rgb([1, 2, 3]))).unwrap();
/// assert_eq!(bytes, [0xc7, 3, 3, 1, 2, 3]);
/// let Ext(c): Ext<Rgb> = utilify_msgpack::from_slice(&bytes).unwrap();
/// assert_eq!(c, Rgb([1, 2, 3]));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Ext<T>(pub T);

impl<T: ExtensionType> Serialize for Ext<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        ext::serialize(&self.0, s)
    }
}

impl<'de, T: ExtensionType> Deserialize<'de> for Ext<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        ext::deserialize(d).map(Ext)
    }
}

/// `#[serde(with = "utilify_msgpack::ext")]` for a field whose type
/// implements [`ExtensionType`]: the same encoding as [`Ext`].
///
/// ```
/// use utilify_msgpack::Timestamp;
///
/// #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
/// struct Event {
///     #[serde(with = "utilify_msgpack::ext")]
///     at: Timestamp,
/// }
///
/// let e = Event { at: Timestamp::from_seconds(1) };
/// let bytes = utilify_msgpack::to_vec(&e).unwrap();
/// assert_eq!(bytes, b"\x81\xa2at\xd6\xff\x00\x00\x00\x01");
/// assert_eq!(utilify_msgpack::from_slice::<Event>(&bytes).unwrap(), e);
/// ```
pub mod ext {
    use super::*;

    /// Serializes `value` as an extension of type `T::TYPE_ID` (see
    /// [`Ext`] for how the payload travels).
    pub fn serialize<T: ExtensionType, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(EXT_TOKEN, &(T::TYPE_ID, PayloadOf(value)))
    }

    /// Deserializes an extension of type `T::TYPE_ID` as a `T`.
    pub fn deserialize<'de, T: ExtensionType, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        let e = d.deserialize_newtype_struct(EXT_TOKEN, ExtensionVisitor)?;
        typed::<T>(e.type_id, &e.data).map_err(de::Error::custom)
    }
}
