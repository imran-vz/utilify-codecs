//! `Serialize`/`Deserialize` for [`Value`], and the [`Tagged`] wrapper.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq, Serializer};

use super::{
    CHUNKED_TEXT_TOKEN, INDEFINITE_TOKEN, SIMPLE_TOKEN, TAG_TOKEN, UNDEFINED_TOKEN, VALUE_TOKEN,
};
use crate::decode::DecodeOptions;
use crate::value::{Array, Map, Value};

/// How deeply nested a [`Value`] may be for its `Serialize` impl, which
/// recurses as serde requires. [`encode`](crate::encode) has no such limit.
pub const SERDE_MAX_DEPTH: usize = 128;

/// A CBOR tag around a serde value (RFC 8949 §3.4).
///
/// With this crate's serializer it becomes a tag; with other formats, the
/// 2-tuple `[tag, value]`. It deserializes from a CBOR tag (anything else is
/// an error) or, in other formats, from a 2-sequence.
///
/// Bignums (tag 2 or 3 around a byte string) are written in preferred
/// serialization (§3.4.3) unless
/// [`EncodeOptions::preferred_bignums`](crate::EncodeOptions::preferred_bignums)
/// is off: leading zero bytes are dropped and values that fit become plain
/// integers, which then no longer deserialize as a `Tagged`.
///
/// ```
/// use utilify_cbor::Tagged;
///
/// // 1(1363896240): epoch-based date/time (§3.4.2).
/// let t = Tagged::new(1, 1363896240u32);
/// let bytes = utilify_cbor::to_vec(&t)?;
/// assert_eq!(bytes, [0xc1, 0x1a, 0x51, 0x4b, 0x67, 0xb0]);
/// assert_eq!(utilify_cbor::from_slice::<Tagged<u32>>(&bytes)?, t);
/// // Without the wrapper, tags are transparent.
/// assert_eq!(utilify_cbor::from_slice::<u32>(&bytes)?, 1363896240);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tagged<T> {
    /// The tag number.
    pub tag: u64,
    /// The tag content.
    pub value: T,
}

impl<T> Tagged<T> {
    /// A tag.
    pub const fn new(tag: u64, value: T) -> Self {
        Tagged { tag, value }
    }

    /// The content.
    pub fn into_value(self) -> T {
        self.value
    }
}

impl<T: Serialize> Serialize for Tagged<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(TAG_TOKEN, &(self.tag, &self.value))
    }
}

struct TaggedVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for TaggedVisitor<T> {
    type Value = Tagged<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a CBOR tag")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tagged<T>, A::Error> {
        let tag = seq
            .next_element::<u64>()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        let value = seq
            .next_element::<T>()?
            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
        Ok(Tagged { tag, value })
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Tagged<T>, D::Error> {
        d.deserialize_tuple(2, self)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Tagged<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_newtype_struct(TAG_TOKEN, TaggedVisitor(PhantomData))
    }
}

// ------------------------------------------------------------ Serialize

/// A value at a nesting depth.
/// A value at a nesting depth, with the join limit (see
/// [`Value::serialize_with`]).
struct Nested<'a>(&'a Value, usize, usize);

/// A definite-length view of an indefinite array or map.
struct Definite<'a>(&'a Value, usize, usize);

/// [`Value`] serialized with [`EncodeOptions`](crate::EncodeOptions): from
/// [`Value::serialize_with`].
#[derive(Clone, Copy, Debug)]
pub struct SerializeWith<'a> {
    value: &'a Value,
    limit: usize,
}

impl Value {
    /// The value, serialized through serde with `opts`'s
    /// [`max_item_size`](crate::EncodeOptions::max_item_size), which bounds
    /// the work done here before the serializer sees anything: an
    /// indefinite-length byte string longer than that (or with more chunks)
    /// fails before it is joined (serde passes contiguous bytes only), a
    /// bignum with more leading zeros (or chunks) than that fails after
    /// scanning at most that many for its preferred form (its magnitude
    /// counts against the limit too), and an indefinite-length text
    /// string with more chunks fails before its first chunk. Everything
    /// else is passed on piece by piece, so a limited sink stops it.
    ///
    /// `Value`'s own `Serialize` impl, which serde calls for a `Value` used
    /// as (or inside) a generic `T: Serialize` — for example through
    /// `codec::SerdeCodec` or `to_vec` — applies no
    /// such limit: that work runs synchronously and is bounded only by the
    /// caller's own value. For bounded encoding of a `Value`, use this
    /// method, `codec::CborCodec`, [`encode`](crate::encode) or the
    /// writers' `write_value`, which never join.
    ///
    /// ```
    /// use utilify_cbor::{EncodeOptions, Value};
    ///
    /// let v = Value::IndefiniteBytes(vec![vec![1; 10], vec![2; 10]]);
    /// let opts = EncodeOptions::PREFERRED.max_item_size(16);
    /// assert!(utilify_cbor::to_vec(&v.serialize_with(&opts)).is_err());
    /// assert!(utilify_cbor::to_vec(&v).is_ok());
    /// ```
    pub fn serialize_with<'a>(&'a self, opts: &crate::EncodeOptions) -> SerializeWith<'a> {
        SerializeWith {
            value: self,
            limit: opts.item_size_limit(),
        }
    }
}

impl Serialize for SerializeWith<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Nested(self.value, 0, self.limit).serialize(s)
    }
}

impl Serialize for Value {
    /// The serde data model: integers (bignums as `i128`/`u128` when they
    /// fit), floats, strings, bytes, sequences, maps (any keys), tags as
    /// [`Tagged`], `null` as unit, `undefined` and simple values through
    /// reserved newtype names (`$utilify_cbor::...`) this crate's serializer
    /// recognises (other formats see their payload: unit, an integer).
    /// Indefinite-length arrays and maps keep their form, and so do
    /// indefinite-length text strings with this crate's serializer; other
    /// formats see the array, map or joined string (§3.2.3). Indefinite
    /// byte strings are joined first for every serializer (serde passes
    /// contiguous bytes only), as are the magnitudes of chunked bignums
    /// longer than 16 bytes; use [`encode`](crate::encode) or the writers to keep them
    /// without copying.
    /// Fails for values nested deeper than [`SERDE_MAX_DEPTH`].
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Nested(self, 0, usize::MAX).serialize(s)
    }
}

impl Serialize for Nested<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Nested(v, depth, limit) = *self;
        if depth > SERDE_MAX_DEPTH {
            return Err(ser::Error::custom(
                "value nested too deeply for serde (use utilify_cbor::encode)",
            ));
        }
        match v {
            Value::Unsigned(n) => s.serialize_u64(*n),
            Value::Negative(n) => match i64::try_from(*n) {
                Ok(m) => s.serialize_i64(-1 - m),
                Err(_) => s.serialize_i128(-1 - *n as i128),
            },
            Value::Bytes(b) => s.serialize_bytes(b),
            Value::Text(t) => s.serialize_str(t),
            // An indefinite-length string is its chunks joined (§3.2.3).
            // Text: through a reserved name whose payload is the chunks as
            // a `Display` (`collect_str`), so this crate's serializer keeps
            // them and others get the joined string without a copy here.
            // Bytes: serde can only pass contiguous bytes, so they are
            // joined (in memory) for every serializer.
            Value::IndefiniteBytes(c) => {
                // The joined length is checked against the limit before
                // anything is allocated (and the chunks are counted first,
                // so the check itself is bounded by the limit).
                let len = (c.len() <= limit)
                    .then(|| c.iter().try_fold(0usize, |a, x| a.checked_add(x.len())))
                    .flatten();
                if len.is_none_or(|n| n > limit) {
                    return Err(ser::Error::custom(
                        "indefinite-length byte string longer than max_item_size",
                    ));
                }
                s.serialize_bytes(&c.concat())
            }
            Value::IndefiniteText(c) => {
                // Each chunk is at least a byte of output; empty ones are
                // still a step each.
                if c.len() > limit {
                    return Err(ser::Error::custom(
                        "indefinite-length text string with more chunks than max_item_size",
                    ));
                }
                s.serialize_newtype_struct(CHUNKED_TEXT_TOKEN, &TextChunks(c))
            }
            Value::Array(_) | Value::Map(_) => Definite(v, depth, limit).serialize(s),
            Value::IndefiniteArray(_) | Value::IndefiniteMap(_) => {
                s.serialize_newtype_struct(INDEFINITE_TOKEN, &Definite(v, depth, limit))
            }
            Value::Tag(t) => {
                if let Some(r) = bignum(t, limit) {
                    return match r {
                        Big::TooLong => Err(ser::Error::custom(
                            "bignum content longer than max_item_size",
                        )),
                        Big::Unsigned(n) => s.serialize_u128(n),
                        Big::Negative(n) => s.serialize_i128(n),
                        Big::Slice(b) => {
                            s.serialize_newtype_struct(TAG_TOKEN, &(t.number, BytesRef(b)))
                        }
                        // Joined: serde passes contiguous bytes only.
                        Big::Chunks(c, at) => {
                            // Only the magnitude after the leading zeros is
                            // joined (§3.4.3), so only it is limited.
                            let len =
                                c.iter()
                                    .enumerate()
                                    .skip(at.0)
                                    .try_fold(0usize, |a, (i, x)| {
                                        a.checked_add(x.len() - if i == at.0 { at.1 } else { 0 })
                                    });
                            if len.is_none_or(|n| n > limit) {
                                return Err(ser::Error::custom(
                                    "bignum magnitude longer than max_item_size",
                                ));
                            }
                            let mut mag = Vec::new();
                            for (i, chunk) in c.iter().enumerate().skip(at.0) {
                                mag.extend_from_slice(&chunk[if i == at.0 { at.1 } else { 0 }..]);
                            }
                            s.serialize_newtype_struct(TAG_TOKEN, &(t.number, BytesRef(&mag)))
                        }
                    };
                }
                s.serialize_newtype_struct(
                    TAG_TOKEN,
                    &(t.number, Nested(&t.content, depth + 1, limit)),
                )
            }
            Value::Bool(b) => s.serialize_bool(*b),
            Value::Null => s.serialize_unit(),
            Value::Undefined => s.serialize_newtype_struct(UNDEFINED_TOKEN, &()),
            Value::Simple(x) => s.serialize_newtype_struct(SIMPLE_TOKEN, &x.get()),
            Value::Float(f) => s.serialize_f64(*f),
        }
    }
}

/// A bignum in preferred serialization (§3.4.3), as `encode` writes it:
/// an integer when it fits, otherwise without leading zero bytes (chunks
/// kept), found without joining chunks.
enum Big<'a> {
    Unsigned(u128),
    Negative(i128),
    Slice(&'a [u8]),
    Chunks(&'a [Vec<u8>], (usize, usize)),
    /// Content (with leading zeros) or chunks longer than the limit: not
    /// scanned.
    TooLong,
}

fn bignum<'a>(t: &'a crate::TaggedValue, limit: usize) -> Option<Big<'a>> {
    if t.number != 2 && t.number != 3 {
        return None;
    }
    let negative = t.number == 3;
    let small = |mag: &mut dyn Iterator<Item = u8>, len: usize| -> Option<Big<'a>> {
        if len > 16 {
            return None;
        }
        let n = mag.fold(0u128, |a, b| (a << 8) | b as u128);
        match (negative, i128::try_from(n)) {
            (false, _) => Some(Big::Unsigned(n)),
            (true, Ok(m)) => Some(Big::Negative(-1 - m)),
            (true, Err(_)) => None,
        }
    };
    match &*t.content {
        // At most `limit + 1` leading zeros are scanned, and the
        // magnitude after them is limited where it is used.
        Value::Bytes(b) => {
            let z = b
                .iter()
                .take(limit.saturating_add(1))
                .take_while(|&&x| x == 0)
                .count();
            if z > limit {
                return Some(Big::TooLong);
            }
            let mag = &b[z..];
            Some(small(&mut mag.iter().copied(), mag.len()).unwrap_or(Big::Slice(mag)))
        }
        Value::IndefiniteBytes(c) => {
            if c.len() > limit {
                return Some(Big::TooLong);
            }
            // The first nonzero byte, then the length after it.
            let mut at = (c.len(), 0);
            let mut zeros = 0usize;
            'find: for (i, chunk) in c.iter().enumerate() {
                for (j, &b) in chunk.iter().enumerate() {
                    if b != 0 {
                        at = (i, j);
                        break 'find;
                    }
                    zeros += 1;
                    if zeros > limit {
                        return Some(Big::TooLong);
                    }
                }
            }
            let len: usize = c.get(at.0).map_or(0, |x| x.len() - at.1)
                + c.iter().skip(at.0 + 1).map(Vec::len).sum::<usize>();
            let mut bytes = c
                .iter()
                .enumerate()
                .skip(at.0)
                .flat_map(move |(i, x)| x[if i == at.0 { at.1 } else { 0 }..].iter().copied());
            Some(small(&mut bytes, len).unwrap_or(Big::Chunks(c, at)))
        }
        _ => None,
    }
}

/// The chunks of an indefinite-length text string, serialized with
/// `collect_str`: each chunk is one `write_str`.
struct TextChunks<'a>(&'a [String]);

impl fmt::Display for TextChunks<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.0 {
            f.write_str(c)?;
        }
        Ok(())
    }
}

impl Serialize for TextChunks<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// A byte string for serde (without the `serde_bytes` crate).
struct BytesRef<'a>(&'a [u8]);

impl Serialize for BytesRef<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

impl Serialize for Definite<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Definite(v, depth, limit) = *self;
        match v {
            Value::Array(a) | Value::IndefiniteArray(a) => {
                let mut seq = s.serialize_seq(Some(a.len()))?;
                for item in a.iter() {
                    seq.serialize_element(&Nested(item, depth + 1, limit))?;
                }
                seq.end()
            }
            Value::Map(m) | Value::IndefiniteMap(m) => {
                let mut map = s.serialize_map(Some(m.len()))?;
                for (k, val) in m.iter() {
                    map.serialize_entry(
                        &Nested(k, depth + 1, limit),
                        &Nested(val, depth + 1, limit),
                    )?;
                }
                map.end()
            }
            _ => Nested(v, depth, limit).serialize(s),
        }
    }
}

// ---------------------------------------------------------- Deserialize

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a CBOR data item")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_i128<E>(self, v: i128) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Unsigned(v))
    }
    fn visit_u128<E>(self, v: u128) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_f32<E>(self, v: f32) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Float(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::Text(String::from(v)))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::Text(v))
    }
    fn visit_bytes<E>(self, v: &[u8]) -> Result<Value, E> {
        Ok(Value::Bytes(v.to_vec()))
    }
    fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Value, E> {
        Ok(Value::Bytes(v))
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Value::deserialize(d)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Array::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(v) = seq.next_element::<Value>()? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::with_capacity(map.size_hint().unwrap_or(0).min(4096));
        while let Some(k) = map.next_key::<Value>()? {
            let v = map.next_value::<Value>()?;
            out.push(k, v);
        }
        Ok(Value::Map(out))
    }
}

/// The visitor of `Value`'s reserved newtype: this crate's deserializer
/// answers with the raw bytes of the item (already checked against its
/// options); other formats with the newtype's content.
struct ValueNewtype;

impl<'de> Visitor<'de> for ValueNewtype {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a CBOR data item")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor)
    }

    fn visit_bytes<E: de::Error>(self, b: &[u8]) -> Result<Value, E> {
        // Linear and non-recursive; the input bounds the work.
        DecodeOptions::UNLIMITED.decode(b).map_err(E::custom)
    }

    // Formats that answer a newtype with its content directly.
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        ValueVisitor.visit_bool(v)
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        ValueVisitor.visit_i64(v)
    }
    fn visit_i128<E: de::Error>(self, v: i128) -> Result<Value, E> {
        ValueVisitor.visit_i128(v)
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        ValueVisitor.visit_u64(v)
    }
    fn visit_u128<E: de::Error>(self, v: u128) -> Result<Value, E> {
        ValueVisitor.visit_u128(v)
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        ValueVisitor.visit_f64(v)
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        ValueVisitor.visit_str(v)
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        ValueVisitor.visit_string(v)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        ValueVisitor.visit_unit()
    }
    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        ValueVisitor.visit_none()
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        ValueVisitor.visit_some(d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Value, A::Error> {
        ValueVisitor.visit_seq(seq)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Value, A::Error> {
        ValueVisitor.visit_map(map)
    }
}

impl<'de> Deserialize<'de> for Value {
    /// From this crate's deserializer: exactly the decoded item (tags,
    /// `undefined`, simple values, indefinite lengths, float values), with
    /// no recursion, through the reserved newtype name
    /// `$utilify_cbor::Value`. From other formats: the serde data model as
    /// a `Value` (with serde_json's `arbitrary_precision` feature, serde_json
    /// hands numbers over as one-entry maps holding their text, and they
    /// arrive that way; convert `serde_json::Value`s with
    /// [`json::from_serde_json`](crate::json) instead).
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_newtype_struct(VALUE_TOKEN, ValueNewtype)
    }
}
