//! The serde `Deserializer`: borrowed decoding from a slice.

use alloc::string::String;
use alloc::vec::Vec;
use core::marker::PhantomData;

use serde::de::{self, Deserialize, DeserializeSeed, IntoDeserializer, Unexpected, Visitor};

use super::{TAG_TOKEN, VALUE_TOKEN};
use crate::decode::DecodeOptions;
use crate::error::{Error, ErrorKind};
use crate::framer::{Framer, Progress};

/// A head: major type, additional information, argument (`None` for
/// indefinite length) and its offset.
#[derive(Clone, Copy, Debug)]
struct Head {
    major: u8,
    ai: u8,
    arg: Option<u64>,
    offset: usize,
}

/// A serde deserializer reading CBOR from a slice, borrowing strings and
/// byte strings (`&'de str`, `&'de [u8]`) from it.
///
/// Validity follows the [`DecodeOptions`] (default
/// [`STRICT`](DecodeOptions::STRICT)): unless they only ask for
/// well-formedness, every top-level item is first checked by the validating
/// decoder, so serde input passes the same checks as
/// [`decode`](crate::decode). Tags are transparent (their content is
/// deserialized), except bignums (tags 2 and 3), which deserialize as
/// integers, and [`Tagged`](crate::Tagged) and [`Value`](crate::Value),
/// which keep them. `null` and `undefined` are `None` and `()`.
///
/// ```
/// use serde::Deserialize;
/// use utilify_cbor::Deserializer;
///
/// #[derive(Deserialize, Debug, PartialEq)]
/// struct Msg<'a> { id: u32, name: &'a str }
///
/// // {"id": 7, "name": "hi"}
/// let bytes = [0xa2, 0x62, b'i', b'd', 0x07, 0x64, b'n', b'a', b'm', b'e', 0x62, b'h', b'i'];
/// let mut de = Deserializer::from_slice(&bytes);
/// let m = Msg::deserialize(&mut de)?;
/// de.end()?;
/// assert_eq!(m, Msg { id: 7, name: "hi" });
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
#[derive(Debug)]
pub struct Deserializer<'de> {
    input: &'de [u8],
    pos: usize,
    opts: DecodeOptions,
    /// Current nesting (arrays, maps, tags being deserialized).
    depth: usize,
    limit: usize,
    /// The validating decoder has checked the input up to here.
    validated_to: usize,
    /// Start of the current top-level item (size limit).
    item_start: usize,
    scratch: Vec<u8>,
}

impl<'de> Deserializer<'de> {
    /// A deserializer with [`DecodeOptions::STRICT`].
    pub fn from_slice(input: &'de [u8]) -> Self {
        Deserializer::from_slice_with(input, &DecodeOptions::STRICT)
    }

    /// A deserializer with `opts`.
    pub fn from_slice_with(input: &'de [u8], opts: &DecodeOptions) -> Self {
        Deserializer {
            input,
            pos: 0,
            limit: opts.serde_depth_limit(),
            opts: opts.clone(),
            depth: 0,
            validated_to: 0,
            item_start: 0,
            scratch: Vec::new(),
        }
    }

    /// Requires that the whole input has been consumed.
    pub fn end(&self) -> Result<(), Error> {
        if self.pos == self.input.len() {
            Ok(())
        } else {
            Err(Error::at(ErrorKind::TrailingData, self.pos))
        }
    }

    /// The offset of the next unread byte.
    pub fn offset(&self) -> usize {
        self.pos
    }

    /// An iterator deserializing a CBOR sequence (RFC 8742) of `T`s (the
    /// name `serde_json` uses).
    #[allow(clippy::should_implement_trait)]
    pub fn into_iter<T: Deserialize<'de>>(self) -> StreamDeserializer<'de, T> {
        StreamDeserializer {
            de: self,
            failed: false,
            _t: PhantomData,
        }
    }

    /// At the start of a top-level item: runs the validating decoder over
    /// it, unless the options check only well-formedness.
    fn begin(&mut self) -> Result<(), Error> {
        if self.depth == 0 && self.pos >= self.validated_to {
            self.validate_item()?;
        }
        Ok(())
    }

    #[inline(never)]
    fn validate_item(&mut self) -> Result<(), Error> {
        {
            self.item_start = self.pos;
            if self.pos < self.input.len() && !self.opts.checks_only_well_formedness() {
                let (_, n) = self
                    .opts
                    .decode_prefix(&self.input[self.pos..])
                    .map_err(|e| e.shifted(self.pos as u64))?;
                self.validated_to = self.pos + n;
            }
        }
        Ok(())
    }

    fn eof(&self) -> Error {
        Error::at(ErrorKind::UnexpectedEof, self.item_start)
    }

    fn check_size(&self) -> Result<(), Error> {
        if self.pos - self.item_start > self.opts.item_size_limit() {
            return Err(Error::at(
                ErrorKind::ItemTooLarge {
                    limit: self.opts.item_size_limit(),
                },
                self.item_start,
            ));
        }
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn head(&mut self) -> Result<Head, Error> {
        let offset = self.pos;
        let ib = self.peek().ok_or_else(|| self.eof())?;
        let major = ib >> 5;
        let ai = ib & 0x1f;
        let n = match ai {
            0..=23 | 31 => 0,
            24..=27 => 1usize << (ai - 24),
            _ => {
                return Err(Error::at(
                    ErrorKind::ReservedAdditionalInfo { byte: ib },
                    offset,
                ));
            }
        };
        let bytes = self
            .input
            .get(offset + 1..offset + 1 + n)
            .ok_or_else(|| self.eof())?;
        let v = bytes.iter().fold(0u64, |a, &b| (a << 8) | b as u64);
        self.pos = offset + 1 + n;
        self.check_size()?;
        let arg = match ai {
            0..=23 => Some(ai as u64),
            31 => {
                if matches!(major, 0 | 1 | 6) {
                    return Err(Error::at(
                        ErrorKind::InvalidIndefiniteLength { major },
                        offset,
                    ));
                }
                None
            }
            _ => Some(v),
        };
        if major == 7 && ai == 24 && v < 32 {
            return Err(Error::at(
                ErrorKind::InvalidSimpleEncoding { value: v as u8 },
                offset,
            ));
        }
        Ok(Head {
            major,
            ai,
            arg,
            offset,
        })
    }

    fn take(&mut self, len: u64, offset: usize) -> Result<&'de [u8], Error> {
        let input: &'de [u8] = self.input;
        let avail = (input.len() - self.pos) as u64;
        if len > avail {
            return Err(Error::at(ErrorKind::UnexpectedEof, offset));
        }
        let s = &input[self.pos..self.pos + len as usize];
        self.pos += len as usize;
        self.check_size()?;
        Ok(s)
    }

    /// Reads the chunks of an indefinite-length string into the scratch
    /// buffer (text is checked chunk by chunk).
    fn chunks(&mut self, major: u8) -> Result<(), Error> {
        self.scratch.clear();
        loop {
            let at = self.pos;
            let ib = self.peek().ok_or_else(|| self.eof())?;
            if ib == 0xff {
                self.pos += 1;
                self.check_size()?;
                return Ok(());
            }
            if ib >> 5 != major || ib & 0x1f == 31 {
                return Err(Error::at(ErrorKind::InvalidChunk, at));
            }
            let h = self.head()?;
            let data = self.take(h.arg.unwrap_or(0), at)?;
            if major == 3 && core::str::from_utf8(data).is_err() {
                return Err(Error::at(ErrorKind::InvalidUtf8, at));
            }
            self.scratch.extend_from_slice(data);
        }
    }

    fn enter(&mut self, offset: usize) -> Result<(), Error> {
        if self.depth >= self.limit {
            return Err(Error::at(
                ErrorKind::DepthLimitExceeded { limit: self.limit },
                offset,
            ));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    /// Skips tags (other than bignums on byte strings when `bignums`),
    /// returning the head of the content.
    #[inline(never)]
    fn content_head(&mut self, bignums: bool) -> Result<(Head, Option<u64>, usize), Error> {
        // Tags are nesting levels, bignum tags included: the caller adds
        // the count to `depth` while the content is visited.
        let mut tags = 0usize;
        loop {
            let h = self.head()?;
            if h.major != 6 {
                return Ok((h, None, tags));
            }
            tags += 1;
            if self.depth + tags > self.limit {
                return Err(Error::at(
                    ErrorKind::DepthLimitExceeded { limit: self.limit },
                    h.offset,
                ));
            }
            let n = h.arg.unwrap_or(0);
            if bignums && (n == 2 || n == 3) && self.peek().is_some_and(|b| b >> 5 == 2) {
                return Ok((h, Some(n), tags));
            }
        }
    }

    /// Reads the bignum byte string after a tag 2 or 3 and visits its value.
    #[inline(never)]
    fn bignum<V: Visitor<'de>>(
        &mut self,
        tag: u64,
        offset: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        let h = self.head()?;
        let bytes: &[u8] = match h.arg {
            Some(len) => self.take(len, h.offset)?,
            None => {
                self.chunks(2)?;
                &self.scratch
            }
        };
        let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
        let mag = &bytes[start..];
        if mag.len() > 16 {
            // Too large for serde's integers: the content, as the tag is
            // transparent.
            let owned = mag.to_vec();
            return visitor
                .visit_byte_buf::<Error>(owned)
                .map_err(|e| e.or_at(offset as u64));
        }
        let n = mag.iter().fold(0u128, |a, &b| (a << 8) | b as u128);
        let r: Result<V::Value, Error> = if tag == 2 {
            match u64::try_from(n) {
                Ok(n) => visitor.visit_u64(n),
                Err(_) => visitor.visit_u128(n),
            }
        } else if n <= i64::MAX as u128 {
            visitor.visit_i64(-1 - n as i64)
        } else if n <= i128::MAX as u128 {
            visitor.visit_i128(-1 - n as i128)
        } else {
            visitor.visit_byte_buf(mag.to_vec())
        };
        r.map_err(|e| e.or_at(offset as u64))
    }

    /// `deserialize_any`. Kept small: it is on the recursive path, and
    /// its frame (with the array and map visitors') is the stack cost of
    /// one nesting level.
    fn any<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value, Error> {
        self.begin()?;
        let (h, bignum, tags) = self.content_head(true)?;
        self.depth += tags;
        let r = match (h.major, bignum) {
            (4, None) => self.array(h, visitor),
            (5, None) => self.map(h, visitor),
            _ => self.scalar(h, bignum, visitor),
        };
        self.depth -= tags;
        r
    }

    fn array<V: Visitor<'de>>(&mut self, h: Head, visitor: V) -> Result<V::Value, Error> {
        self.enter(h.offset)?;
        let mut seq = Seq {
            de: self,
            remaining: h.arg,
        };
        let v = visitor
            .visit_seq(&mut seq)
            .map_err(|e| e.or_at(h.offset as u64))?;
        seq.finish(h.offset)?;
        self.leave();
        Ok(v)
    }

    fn map<V: Visitor<'de>>(&mut self, h: Head, visitor: V) -> Result<V::Value, Error> {
        self.enter(h.offset)?;
        let mut map = MapAccess {
            de: self,
            remaining: h.arg,
        };
        let v = visitor
            .visit_map(&mut map)
            .map_err(|e| e.or_at(h.offset as u64))?;
        map.finish(h.offset)?;
        self.leave();
        Ok(v)
    }

    /// Everything but arrays and maps (no recursion).
    #[inline(never)]
    fn scalar<V: Visitor<'de>>(
        &mut self,
        h: Head,
        bignum: Option<u64>,
        visitor: V,
    ) -> Result<V::Value, Error> {
        if let Some(tag) = bignum {
            return self.bignum(tag, h.offset, visitor);
        }
        let at = h.offset as u64;
        let r: Result<V::Value, Error> = match h.major {
            0 => visitor.visit_u64(h.arg.unwrap_or(0)),
            1 => {
                let n = h.arg.unwrap_or(0);
                if n <= i64::MAX as u64 {
                    visitor.visit_i64(-1 - n as i64)
                } else {
                    visitor.visit_i128(-1 - n as i128)
                }
            }
            2 => match h.arg {
                Some(len) => {
                    let b = self.take(len, h.offset)?;
                    visitor.visit_borrowed_bytes(b)
                }
                None => {
                    self.chunks(2)?;
                    visitor.visit_bytes(&self.scratch)
                }
            },
            3 => match h.arg {
                Some(len) => {
                    let b = self.take(len, h.offset)?;
                    let s = core::str::from_utf8(b)
                        .map_err(|_| Error::at(ErrorKind::InvalidUtf8, h.offset))?;
                    visitor.visit_borrowed_str(s)
                }
                None => {
                    self.chunks(3)?;
                    let s = core::str::from_utf8(&self.scratch)
                        .map_err(|_| Error::at(ErrorKind::InvalidUtf8, h.offset))?;
                    visitor.visit_str(s)
                }
            },
            _ => match h.ai {
                20 => visitor.visit_bool(false),
                21 => visitor.visit_bool(true),
                22 | 23 => visitor.visit_unit(),
                25 => visitor.visit_f64(crate::float::f16_to_f64(h.arg.unwrap_or(0) as u16)),
                26 => visitor.visit_f64(crate::float::f32_to_f64(h.arg.unwrap_or(0) as u32)),
                27 => visitor.visit_f64(f64::from_bits(h.arg.unwrap_or(0))),
                31 => return Err(Error::at(ErrorKind::UnexpectedBreak, h.offset)),
                _ => Err(de::Error::invalid_type(
                    Unexpected::Other("simple value"),
                    &visitor,
                )),
            },
        };
        r.map_err(|e| e.or_at(at))
    }

    fn enum_content<V: Visitor<'de>>(&mut self, h: Head, visitor: V) -> Result<V::Value, Error> {
        let at = h.offset as u64;
        match (h.major, h.arg) {
            (3, _) | (0, _) => {
                // A unit variant by name (or index): re-read the head.
                self.pos = h.offset;
                visitor
                    .visit_enum(Enum {
                        de: self,
                        in_map: false,
                    })
                    .map_err(|e| e.or_at(at))
            }
            (5, Some(1)) | (5, None) => {
                self.enter(h.offset)?;
                if h.arg.is_none() && self.peek() == Some(0xff) {
                    return Err(Error::at(ErrorKind::Message, h.offset)
                        .with_message("expected a one-entry map for an enum"));
                }
                let v = visitor
                    .visit_enum(Enum {
                        de: &mut *self,
                        in_map: true,
                    })
                    .map_err(|e| e.or_at(at))?;
                if h.arg.is_none() {
                    match self.peek() {
                        Some(0xff) => {
                            self.pos += 1;
                            self.check_size()?;
                        }
                        None => return Err(self.eof()),
                        _ => {
                            return Err(Error::at(ErrorKind::Message, h.offset)
                                .with_message("expected a one-entry map for an enum"));
                        }
                    }
                }
                self.leave();
                Ok(v)
            }
            _ => Err(Error::at(ErrorKind::Message, h.offset)
                .with_message("expected an enum: a text string or a one-entry map")),
        }
    }

    /// Finds the end of the item at the current position, checking
    /// well-formedness, UTF-8 and the limits (`max_depth` less the current
    /// nesting), and moves past it.
    fn skip(&mut self) -> Result<&'de [u8], Error> {
        let start = self.pos;
        let rest: &'de [u8] = &self.input[start..];
        let opts = self
            .opts
            .clone()
            .max_depth(self.opts.depth_limit().saturating_sub(self.depth))
            .max_item_size(
                self.opts
                    .item_size_limit()
                    .saturating_sub(start - self.item_start),
            );
        let mut framer = Framer::new(&opts).check_utf8(true);
        match framer.advance(rest) {
            Ok(Progress::Done(n)) => {
                self.pos += n;
                Ok(&rest[..n])
            }
            Ok(Progress::Need(_) | Progress::Pending) | Err(_) => {
                let e = match opts.decode_prefix(rest) {
                    Err(e) => e.shifted(start as u64),
                    Ok(_) => Error::at(ErrorKind::UnexpectedEof, start),
                };
                Err(e)
            }
        }
    }
}

/// The items of an array.
struct Seq<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    remaining: Option<u64>,
}

impl Seq<'_, '_> {
    fn finish(self, offset: usize) -> Result<(), Error> {
        match self.remaining {
            Some(0) => Ok(()),
            Some(_) => Err(Error::at(ErrorKind::Message, offset)
                .with_message("array has more items than expected")),
            None => {
                if self.de.peek() == Some(0xff) {
                    self.de.pos += 1;
                    self.de.check_size()
                } else if self.de.peek().is_none() {
                    Err(self.de.eof())
                } else {
                    Err(Error::at(ErrorKind::Message, offset)
                        .with_message("array has more items than expected"))
                }
            }
        }
    }
}

impl<'de> de::SeqAccess<'de> for Seq<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        match &mut self.remaining {
            Some(0) => return Ok(None),
            Some(n) => *n -= 1,
            None => match self.de.peek() {
                Some(0xff) => return Ok(None),
                None => return Err(self.de.eof()),
                _ => {}
            },
        }
        seed.deserialize(&mut *self.de).map(Some)
    }

    /// `None`: a declared length is not validated work (a hint from it,
    /// even bounded by the input left, multiplies across nesting levels).
    fn size_hint(&self) -> Option<usize> {
        None
    }
}

/// The entries of a map.
struct MapAccess<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    remaining: Option<u64>,
}

impl MapAccess<'_, '_> {
    fn finish(self, offset: usize) -> Result<(), Error> {
        Seq {
            de: self.de,
            remaining: self.remaining,
        }
        .finish(offset)
        .map_err(|e| {
            if e.kind() == &ErrorKind::Message {
                Error::at(ErrorKind::Message, offset)
                    .with_message("map has more entries than expected")
            } else {
                e
            }
        })
    }
}

impl<'de> de::MapAccess<'de> for MapAccess<'_, 'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        match &mut self.remaining {
            Some(0) => return Ok(None),
            Some(n) => *n -= 1,
            None => match self.de.peek() {
                Some(0xff) => return Ok(None),
                None => return Err(self.de.eof()),
                _ => {}
            },
        }
        seed.deserialize(&mut *self.de).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        if self.remaining.is_none() && self.de.peek() == Some(0xff) {
            return Err(Error::at(ErrorKind::MissingMapValue, self.de.pos));
        }
        seed.deserialize(&mut *self.de)
    }

    /// `None`: a declared length is not validated work (a hint from it,
    /// even bounded by the input left, multiplies across nesting levels).
    fn size_hint(&self) -> Option<usize> {
        None
    }
}

/// A tag as the sequence (number, content), for [`Tagged`](crate::Tagged).
struct TagSeq<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    number: u64,
    seen: u8,
}

impl<'de> de::SeqAccess<'de> for TagSeq<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.seen += 1;
        match self.seen {
            1 => seed.deserialize(self.number.into_deserializer()).map(Some),
            2 => seed.deserialize(&mut *self.de).map(Some),
            _ => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(2usize.saturating_sub(self.seen as usize))
    }
}

/// An enum: `"Variant"` or `{"Variant": content}`.
struct Enum<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    /// Inside a one-entry map (else a unit variant given as its name).
    in_map: bool,
}

impl<'de> de::EnumAccess<'de> for Enum<'_, 'de> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Error> {
        let v = seed.deserialize(&mut *self.de)?;
        Ok((v, self))
    }
}

impl<'de> de::VariantAccess<'de> for Enum<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        if self.in_map {
            // {"Unit": null} is accepted too.
            de::Deserialize::deserialize(&mut *self.de)
        } else {
            Ok(())
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        if !self.in_map {
            return Err(de::Error::invalid_type(
                Unexpected::UnitVariant,
                &"newtype variant",
            ));
        }
        seed.deserialize(&mut *self.de)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        if !self.in_map {
            return Err(de::Error::invalid_type(
                Unexpected::UnitVariant,
                &"tuple variant",
            ));
        }
        de::Deserializer::deserialize_seq(&mut *self.de, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        if !self.in_map {
            return Err(de::Error::invalid_type(
                Unexpected::UnitVariant,
                &"struct variant",
            ));
        }
        de::Deserializer::deserialize_map(&mut *self.de, visitor)
    }
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = Error;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.any(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.begin()?;
        // Look through transparent tags: `100(null)` is `None` too.
        let start = self.pos;
        let mut tags = 0usize;
        loop {
            match self.peek() {
                Some(0xf6 | 0xf7) => {
                    if self.depth + tags > self.limit {
                        return Err(Error::at(
                            ErrorKind::DepthLimitExceeded { limit: self.limit },
                            self.pos,
                        ));
                    }
                    self.pos += 1;
                    self.check_size()?;
                    return visitor.visit_none();
                }
                None => return Err(self.eof()),
                Some(b) if b >> 5 == 6 => {
                    self.head()?;
                    tags += 1;
                }
                _ => break,
            }
        }
        self.pos = start;
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.any(visitor)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        match name {
            TAG_TOKEN => {
                self.begin()?;
                let h = self.head()?;
                if h.major != 6 {
                    return Err(
                        Error::at(ErrorKind::Message, h.offset).with_message("expected a tag")
                    );
                }
                self.enter(h.offset)?;
                let mut seq = TagSeq {
                    de: self,
                    number: h.arg.unwrap_or(0),
                    seen: 0,
                };
                let v = visitor
                    .visit_seq(&mut seq)
                    .map_err(|e| e.or_at(h.offset as u64))?;
                if seq.seen < 2 {
                    return Err(Error::at(ErrorKind::Message, h.offset)
                        .with_message("tag content was not read"));
                }
                self.leave();
                Ok(v)
            }
            VALUE_TOKEN => {
                self.begin()?;
                let at = self.pos as u64;
                let bytes = self.skip()?;
                visitor
                    .visit_borrowed_bytes::<Error>(bytes)
                    .map_err(|e| e.or_at(at))
            }
            _ => visitor.visit_newtype_struct(self),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.begin()?;
        let (h, _, tags) = self.content_head(false)?;
        self.depth += tags;
        let r = self.enum_content(h, visitor);
        self.depth -= tags;
        r
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.any(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.any(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.begin()?;
        self.skip()?;
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        seq tuple tuple_struct map struct identifier
    }
}

/// Deserializes a CBOR sequence (RFC 8742) item by item; from
/// [`Deserializer::into_iter`].
#[derive(Debug)]
pub struct StreamDeserializer<'de, T> {
    de: Deserializer<'de>,
    failed: bool,
    _t: PhantomData<fn() -> T>,
}

impl<'de, T: Deserialize<'de>> StreamDeserializer<'de, T> {
    /// The offset of the next item.
    pub fn offset(&self) -> usize {
        self.de.pos
    }
}

impl<'de, T: Deserialize<'de>> Iterator for StreamDeserializer<'de, T> {
    type Item = Result<T, Error>;

    fn next(&mut self) -> Option<Result<T, Error>> {
        if self.failed || self.de.pos >= self.de.input.len() {
            return None;
        }
        let r = T::deserialize(&mut self.de);
        self.failed = r.is_err();
        Some(r)
    }
}

/// `String` is used by the error path for owned identifiers.
#[allow(dead_code)]
fn _uses(_: String) {}
