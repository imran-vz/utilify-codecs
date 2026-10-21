//! The serde [`Deserializer`]: MessagePack to Rust values, borrowing
//! strings and binaries from the input.

use alloc::vec::Vec;

use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, Visitor};

use super::{EXT_TOKEN, TIMESTAMP_TOKEN, VALUE_TOKEN};
use crate::decode::{DecodeOptions, Item, Leaf, Reader, check_utf8, parse_timestamp, read_item};
use crate::error::{DecodeError, DecodeErrorKind};
use crate::value::Value;

/// A serde deserializer over a byte slice, borrowing `&'de str` and
/// `&'de [u8]` from it.
///
/// It reads one object per `deserialize` call: use [`from_slice`] for a
/// whole input, or call `T::deserialize(&mut de)` repeatedly with
/// [`is_end`](Self::is_end) / [`position`](Self::position) for a
/// concatenation of objects.
///
/// Every array, map and enum level counts towards
/// [`DecodeOptions::max_recursion`] (and `max_depth`): serde visitors
/// recurse once per level, so the limit is what keeps hostile nesting off
/// the call stack. [`Value`]s and ignored content are read iteratively and
/// may nest up to [`DecodeOptions::max_depth`] below that.
///
/// ```
/// use utilify_msgpack::Deserializer;
/// use serde::Deserialize;
///
/// let mut de = Deserializer::from_slice(b"\x01\xa2hi");
/// assert_eq!(u8::deserialize(&mut de).unwrap(), 1);
/// assert_eq!(<&str>::deserialize(&mut de).unwrap(), "hi");
/// assert!(de.is_end());
/// ```
#[derive(Debug, Clone)]
pub struct Deserializer<'de> {
    input: &'de [u8],
    pos: usize,
    depth: usize,
    opts: DecodeOptions,
}

impl<'de> Deserializer<'de> {
    /// A deserializer with the strict [`DecodeOptions`].
    #[must_use]
    pub fn from_slice(input: &'de [u8]) -> Self {
        Self::with_options(input, DecodeOptions::STRICT)
    }

    /// A deserializer with `opts`.
    #[must_use]
    pub fn with_options(input: &'de [u8], opts: DecodeOptions) -> Self {
        Deserializer {
            input,
            pos: 0,
            depth: 0,
            opts,
        }
    }

    /// Bytes consumed so far.
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// `true` once the whole input is consumed.
    #[must_use]
    pub fn is_end(&self) -> bool {
        self.pos == self.input.len()
    }

    /// `Ok` if the whole input is consumed, else
    /// [`DecodeErrorKind::TrailingBytes`].
    pub fn end(&self) -> Result<(), DecodeError> {
        if self.is_end() {
            Ok(())
        } else {
            Err(DecodeError::new(DecodeErrorKind::TrailingBytes, self.pos))
        }
    }

    fn peek(&self) -> Result<u8, DecodeError> {
        self.input
            .get(self.pos)
            .copied()
            .ok_or_else(|| DecodeError::new(DecodeErrorKind::UnexpectedEnd, self.pos))
    }

    fn read(&mut self) -> Result<Item<'de>, DecodeError> {
        let mut r = Reader {
            input: self.input,
            pos: self.pos,
            start: self.pos,
        };
        let item = read_item(&mut r)?;
        self.pos = r.pos;
        Ok(item)
    }

    fn enter(&mut self, at: usize) -> Result<(), DecodeError> {
        let limit = self.opts.recursion_limit().min(self.opts.depth_limit());
        if self.depth >= limit {
            return Err(DecodeError::new(
                DecodeErrorKind::DepthLimitExceeded { limit },
                at,
            ));
        }
        self.depth += 1;
        Ok(())
    }

    /// An extension's data after validating a timestamp.
    fn ext(
        &self,
        type_id: i8,
        data: &'de [u8],
        at: usize,
    ) -> Result<ExtDeserializer<'de>, DecodeError> {
        if type_id == -1 && self.opts.timestamps_enabled() {
            parse_timestamp(data, at)?;
        }
        Ok(ExtDeserializer {
            type_id,
            data,
            state: 0,
        })
    }

    /// Skips one object without building it (iterative; validates it as
    /// [`crate::decode`] would, depth included).
    fn skip(&mut self) -> Result<(), DecodeError> {
        let mut stack: Vec<u64> = Vec::new();
        loop {
            let at = self.pos;
            match self.read()? {
                Item::Leaf(leaf) => self.check_leaf(leaf, at)?,
                Item::Container { is_map, len } => {
                    if self.depth + stack.len() >= self.opts.depth_limit() {
                        return Err(DecodeError::new(
                            DecodeErrorKind::DepthLimitExceeded {
                                limit: self.opts.depth_limit(),
                            },
                            at,
                        ));
                    }
                    let n = if is_map { len * 2 } else { len };
                    if n > 0 {
                        stack.push(n);
                        continue;
                    }
                }
            }
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(());
                };
                *top -= 1;
                if *top > 0 {
                    break;
                }
                stack.pop();
            }
        }
    }

    fn check_leaf(&self, leaf: Leaf<'de>, at: usize) -> Result<(), DecodeError> {
        match leaf {
            Leaf::Str { data, len } if !self.opts.invalid_utf8_allowed() => {
                check_utf8(&self.input[data..data + len], data).map(|_| ())
            }
            Leaf::Ext { type_id, data } => self.ext(type_id, data, at).map(|_| ()),
            _ => Ok(()),
        }
    }

    fn any<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value, DecodeError> {
        let at = self.pos;
        let r = match self.read()? {
            Item::Leaf(leaf) => match leaf {
                Leaf::Nil => visitor.visit_unit(),
                Leaf::Bool(b) => visitor.visit_bool(b),
                Leaf::Unsigned(u) => visitor.visit_u64(u),
                // One Integer type in the spec: a non-negative value reads
                // the same whatever its format (variant indexes included).
                Leaf::Signed(i) => match u64::try_from(i) {
                    Ok(u) => visitor.visit_u64(u),
                    Err(_) => visitor.visit_i64(i),
                },
                Leaf::F32(f) => visitor.visit_f32(f),
                Leaf::F64(f) => visitor.visit_f64(f),
                Leaf::Str { data, len } => {
                    let bytes = &self.input[data..data + len];
                    match core::str::from_utf8(bytes) {
                        Ok(s) => visitor.visit_borrowed_str(s),
                        Err(_) if self.opts.invalid_utf8_allowed() => {
                            visitor.visit_borrowed_bytes(bytes)
                        }
                        Err(e) => {
                            return Err(DecodeError::new(
                                DecodeErrorKind::InvalidUtf8,
                                data + e.valid_up_to(),
                            ));
                        }
                    }
                }
                Leaf::Bin(b) => visitor.visit_borrowed_bytes(b),
                // Every extension, timestamps included (checked when
                // enabled, by `ext`), reaches self-describing visitors as a
                // newtype around `(type: i8, data: bytes)`: a form serde's
                // buffering (untagged enums) keeps and `Extension`,
                // `Ext<T>` and `Timestamp` all read back.
                Leaf::Ext { type_id, data } => {
                    visitor.visit_newtype_struct(self.ext(type_id, data, at)?)
                }
            },
            Item::Container { is_map, len } => {
                self.enter(at)?;
                let r = if is_map {
                    let mut access = Access {
                        de: self,
                        left: len.saturating_mul(2),
                    };
                    let r = visitor.visit_map(&mut access);
                    let left = access.left;
                    r.and_then(|v| leftover(v, left, len))
                } else {
                    let mut access = Access {
                        de: self,
                        left: len,
                    };
                    let r = visitor.visit_seq(&mut access);
                    let left = access.left;
                    r.and_then(|v| leftover(v, left, len))
                };
                self.depth -= 1;
                r
            }
        };
        r.map_err(|e| e.or_at(at))
    }
}

/// An error if a visitor stopped before the end of an array or map of
/// `len` elements (or pairs).
fn leftover<T>(v: T, left: u64, len: u64) -> Result<T, DecodeError> {
    if left == 0 {
        Ok(v)
    } else {
        Err(de::Error::invalid_length(
            usize::try_from(len).unwrap_or(usize::MAX),
            &"fewer elements",
        ))
    }
}

/// Deserializes a `T` from all of `input` (strict [`DecodeOptions`];
/// trailing bytes are an error). Strings and binaries can be borrowed.
///
/// ```
/// #[derive(serde::Deserialize, Debug, PartialEq)]
/// struct Point<'a> { name: &'a str, xy: (i32, i32) }
///
/// let bytes = b"\x82\xa4name\xa1p\xa2xy\x92\x01\xff";
/// let p: Point = utilify_msgpack::from_slice(bytes).unwrap();
/// assert_eq!(p, Point { name: "p", xy: (1, -1) });
/// ```
pub fn from_slice<'de, T: de::Deserialize<'de>>(input: &'de [u8]) -> Result<T, DecodeError> {
    from_slice_with(input, &DecodeOptions::STRICT)
}

/// [`from_slice`] with `opts`.
pub fn from_slice_with<'de, T: de::Deserialize<'de>>(
    input: &'de [u8],
    opts: &DecodeOptions,
) -> Result<T, DecodeError> {
    let mut de = Deserializer::with_options(input, *opts);
    let v = T::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}

/// Reads one object from `reader` (exactly its bytes, at most
/// [`DecodeOptions::max_message_len`]) and deserializes a `T` from it
/// (strict options). An empty stream is
/// [`DecodeErrorKind::UnexpectedEnd`].
///
/// ```
/// let mut input: &[u8] = b"\x92\x01\x02\xc3";
/// let v: Vec<u8> = utilify_msgpack::from_reader(&mut input).unwrap();
/// assert_eq!((v, input), (vec![1, 2], &b"\xc3"[..]));
/// ```
#[cfg(feature = "std")]
pub fn from_reader<R: std::io::Read, T: DeserializeOwned>(reader: R) -> Result<T, DecodeError> {
    from_reader_with(reader, &DecodeOptions::STRICT)
}

/// [`from_reader`] with `opts`.
#[cfg(feature = "std")]
pub fn from_reader_with<R: std::io::Read, T: DeserializeOwned>(
    mut reader: R,
    opts: &DecodeOptions,
) -> Result<T, DecodeError> {
    match crate::io::read_message(&mut reader, opts)? {
        Some(bytes) => from_slice_with(&bytes, opts),
        None => Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0)),
    }
}

/// Deserializes a `T` from a [`Value`] (through its MessagePack encoding;
/// strings that are not UTF-8 reach visitors as bytes).
///
/// ```
/// use utilify_msgpack::Value;
///
/// let v = Value::from(vec![Value::from(1), Value::from(2)]);
/// let pair: (u8, i64) = utilify_msgpack::from_value(&v).unwrap();
/// assert_eq!(pair, (1, 2));
/// ```
pub fn from_value<T: DeserializeOwned>(value: &Value) -> Result<T, DecodeError> {
    let bytes = crate::encode::EncodeOptions::new()
        .allow_invalid_utf8(true)
        .encode(value)
        .map_err(<DecodeError as de::Error>::custom)?;
    from_slice_with(&bytes, &DecodeOptions::new().allow_invalid_utf8(true))
}

macro_rules! forward_any {
    ($($f:ident),*) => {$(
        fn $f<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
            self.any(visitor)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = DecodeError;

    forward_any!(
        deserialize_any,
        deserialize_bool,
        deserialize_i8,
        deserialize_i16,
        deserialize_i32,
        deserialize_i64,
        deserialize_i128,
        deserialize_u8,
        deserialize_u16,
        deserialize_u32,
        deserialize_u64,
        deserialize_u128,
        deserialize_f32,
        deserialize_f64,
        deserialize_char,
        deserialize_str,
        deserialize_string,
        deserialize_bytes,
        deserialize_byte_buf,
        deserialize_unit,
        deserialize_seq,
        deserialize_map,
        deserialize_identifier
    );

    fn is_human_readable(&self) -> bool {
        false
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        let at = self.pos;
        if self.peek()? == 0xc0 {
            self.pos += 1;
            visitor.visit_none().map_err(|e: DecodeError| e.or_at(at))
        } else {
            visitor
                .visit_some(self)
                .map_err(|e: DecodeError| e.or_at(at))
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        self.any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        let at = self.pos;
        match name {
            VALUE_TOKEN => {
                // Decode iteratively (same options and errors as `decode`),
                // then hand the object's bytes to the `Value` visitor, which
                // decodes them again with the same settings.
                let opts = self
                    .opts
                    .max_depth(self.opts.depth_limit().saturating_sub(self.depth));
                let (_, used) = opts
                    .decode_prefix(&self.input[at..])
                    .map_err(|e| e.shifted(at))?;
                self.pos += used;
                let flags = u64::from(self.opts.invalid_utf8_allowed())
                    | u64::from(self.opts.timestamps_enabled()) << 1;
                visitor
                    .visit_seq(Transport {
                        flags: Some(flags),
                        bytes: Some(&self.input[at..at + used]),
                    })
                    .map_err(|e| e.or_at(at))
            }
            // The timestamp extension, presented as the documented pair
            // `(seconds: i64, nanoseconds: u32)` (always checked).
            TIMESTAMP_TOKEN if matches!(self.peek()?, 0xc7..=0xc9 | 0xd4..=0xd8) => {
                match self.read()? {
                    Item::Leaf(Leaf::Ext { type_id: -1, data }) => {
                        let t = parse_timestamp(data, at)?;
                        visitor
                            .visit_newtype_struct(TimestampDeserializer(
                                t.seconds(),
                                t.nanoseconds(),
                                0,
                            ))
                            .map_err(|e| e.or_at(at))
                    }
                    Item::Leaf(Leaf::Ext { type_id, .. }) => Err(DecodeError::invalid_extension(
                        type_id,
                        &"expected a timestamp (extension type -1)",
                    )
                    .or_at(at)),
                    _ => Err(DecodeError::new(DecodeErrorKind::Custom, at)),
                }
            }
            EXT_TOKEN if matches!(self.peek()?, 0xc7..=0xc9 | 0xd4..=0xd8) => match self.read()? {
                Item::Leaf(Leaf::Ext { type_id, data }) => visitor
                    .visit_newtype_struct(self.ext(type_id, data, at)?)
                    .map_err(|e| e.or_at(at)),
                _ => Err(DecodeError::new(DecodeErrorKind::Custom, at)),
            },
            _ => visitor.visit_newtype_struct(self).map_err(|e| e.or_at(at)),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        self.any(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        self.any(visitor)
    }

    /// Maps (field names or indexes as keys) and arrays (fields in order).
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        self.any(visitor)
    }

    /// A variant name or index (unit variants), or a map of one pair from
    /// the variant to its content.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        let at = self.pos;
        match self.peek()? {
            0x81 | 0xde | 0xdf => {
                let Item::Container { len: 1, .. } = self.read()? else {
                    return Err(de::Error::invalid_length(2, &"a map of one variant"))
                        .map_err(|e: DecodeError| e.or_at(at));
                };
                self.enter(at)?;
                let r = visitor.visit_enum(Enum {
                    de: self,
                    content: true,
                });
                self.depth -= 1;
                r.map_err(|e| e.or_at(at))
            }
            _ => visitor
                .visit_enum(Enum {
                    de: self,
                    content: false,
                })
                .map_err(|e| e.or_at(at)),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        self.skip()?;
        visitor.visit_unit()
    }
}

/// Elements of an array, or interleaved keys and values of a map.
struct Access<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    left: u64,
}

impl<'de> de::SeqAccess<'de> for &mut Access<'_, 'de> {
    type Error = DecodeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DecodeError> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize(&mut *self.de).map(Some)
    }

    /// No hint: declared counts are untrusted, and even a hint bounded by
    /// the remaining input multiplies across nesting levels.
    fn size_hint(&self) -> Option<usize> {
        None
    }
}

impl<'de> de::MapAccess<'de> for &mut Access<'_, 'de> {
    type Error = DecodeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, DecodeError> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize(&mut *self.de).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, DecodeError> {
        self.left = self.left.saturating_sub(1);
        seed.deserialize(&mut *self.de)
    }

    /// No hint (see the sequence access).
    fn size_hint(&self) -> Option<usize> {
        None
    }
}

struct Enum<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    /// Inside a one-pair map (the variant has content), or a bare variant.
    content: bool,
}

impl<'de> de::EnumAccess<'de> for Enum<'_, 'de> {
    type Error = DecodeError;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self), DecodeError> {
        let v = seed.deserialize(&mut *self.de)?;
        Ok((v, self))
    }
}

impl<'de> de::VariantAccess<'de> for Enum<'_, 'de> {
    type Error = DecodeError;

    fn unit_variant(self) -> Result<(), DecodeError> {
        if self.content {
            // `{variant: nil}`.
            de::Deserialize::deserialize(&mut *self.de)
        } else {
            Ok(())
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, DecodeError> {
        if !self.content {
            return Err(de::Error::invalid_type(
                de::Unexpected::UnitVariant,
                &"newtype variant",
            ));
        }
        seed.deserialize(&mut *self.de)
    }

    fn tuple_variant<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        if !self.content {
            return Err(de::Error::invalid_type(
                de::Unexpected::UnitVariant,
                &"tuple variant",
            ));
        }
        self.de.any(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DecodeError> {
        if !self.content {
            return Err(de::Error::invalid_type(
                de::Unexpected::UnitVariant,
                &"struct variant",
            ));
        }
        self.de.any(visitor)
    }
}

/// An extension as serde sees it: the pair `(type: i8, data: &[u8])`.
pub(crate) struct ExtDeserializer<'de> {
    type_id: i8,
    data: &'de [u8],
    state: u8,
}

impl<'de> de::Deserializer<'de> for ExtDeserializer<'de> {
    type Error = DecodeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        visitor.visit_seq(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> de::SeqAccess<'de> for ExtDeserializer<'de> {
    type Error = DecodeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DecodeError> {
        self.state += 1;
        match self.state {
            1 => seed.deserialize(self.type_id.into_deserializer()).map(Some),
            2 => seed
                .deserialize(de::value::BorrowedBytesDeserializer::new(self.data))
                .map(Some),
            _ => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(2usize.saturating_sub(usize::from(self.state)))
    }
}

/// A timestamp as serde sees it: the pair `(seconds: i64, nanoseconds:
/// u32)`; the third field counts the elements handed out.
pub(crate) struct TimestampDeserializer(i64, u32, u8);

impl<'de> de::Deserializer<'de> for TimestampDeserializer {
    type Error = DecodeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DecodeError> {
        visitor.visit_seq(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> de::SeqAccess<'de> for TimestampDeserializer {
    type Error = DecodeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DecodeError> {
        self.2 += 1;
        match self.2 {
            1 => seed.deserialize(self.0.into_deserializer()).map(Some),
            2 => seed.deserialize(self.1.into_deserializer()).map(Some),
            _ => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(2usize.saturating_sub(usize::from(self.2)))
    }
}

/// Hands a `Value`'s bytes and decoding flags to its visitor.
struct Transport<'de> {
    flags: Option<u64>,
    bytes: Option<&'de [u8]>,
}

impl<'de> de::SeqAccess<'de> for Transport<'de> {
    type Error = DecodeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DecodeError> {
        if let Some(f) = self.flags.take() {
            return seed.deserialize(f.into_deserializer()).map(Some);
        }
        match self.bytes.take() {
            Some(b) => seed
                .deserialize(de::value::BorrowedBytesDeserializer::new(b))
                .map(Some),
            None => Ok(None),
        }
    }
}
