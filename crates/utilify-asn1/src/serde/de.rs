//! The serde deserializer, on top of [`Reader`].

use alloc::borrow::Cow;
use alloc::vec::Vec;

use ::serde::de::{self, DeserializeSeed, IntoDeserializer, Visitor};

use super::proto::{Proto, names};
use super::wrappers::{PROBE_ABSENT, PROBE_MATCHED};
use crate::check;
use crate::error::{Error, ErrorKind, Result};
use crate::header::Header;
use crate::options::{DecodeOptions, Rules};
use crate::reader::{Event, Reader};
use crate::tag::{Class, Tag, universal};
use crate::types::integer::Integer;
use crate::types::oid::Oid;
use crate::types::real::Real;
use crate::types::strings::StringType;

/// Deserialize one DER element spanning all of `input`.
pub fn from_slice<'de, T: de::Deserialize<'de>>(input: &'de [u8]) -> Result<T> {
    from_slice_with(input, &DecodeOptions::der())
}

/// Deserialize one element spanning all of `input` under `options`.
pub fn from_slice_with<'de, T: de::Deserialize<'de>>(
    input: &'de [u8],
    options: &DecodeOptions,
) -> Result<T> {
    if input.is_empty() {
        return Err(Error::at(ErrorKind::UnexpectedEnd, 0, "empty input"));
    }
    let mut d = Deserializer::with_options(input, options);
    let v = T::deserialize(&mut d)?;
    d.end()?;
    Ok(v)
}

/// Read one DER element from `reader` (at most
/// [`DecodeOptions::max_element_len`] bytes, never reading past it) and
/// deserialize it.
#[cfg(feature = "std")]
pub fn from_reader<R: std::io::Read, T: de::DeserializeOwned>(reader: R) -> Result<T> {
    from_reader_with(reader, &DecodeOptions::der())
}

/// [`from_reader`] under `options`.
#[cfg(feature = "std")]
pub fn from_reader_with<R: std::io::Read, T: de::DeserializeOwned>(
    mut reader: R,
    options: &DecodeOptions,
) -> Result<T> {
    let bytes = crate::stream::read_element(&mut reader, options)?.ok_or(Error::at(
        ErrorKind::UnexpectedEnd,
        0,
        "empty input",
    ))?;
    from_slice_with(&bytes, options)
}

/// The serde deserializer over a slice. See the [module docs](crate::serde)
/// for the mapping. Strings and bytes borrow the input when they are
/// primitive.
#[derive(Debug)]
pub struct Deserializer<'de> {
    r: Reader<'de>,
    implicit: Option<Tag>,
}

fn same(a: Tag, b: Tag) -> bool {
    a.class == b.class && a.number == b.number
}

fn describe(tag: Tag) -> alloc::string::String {
    alloc::format!("{tag}")
}

impl<'de> Deserializer<'de> {
    /// A DER deserializer over `input`.
    #[must_use]
    pub fn from_slice(input: &'de [u8]) -> Deserializer<'de> {
        Deserializer::with_options(input, &DecodeOptions::der())
    }

    /// A deserializer over `input` under `options`.
    #[must_use]
    pub fn with_options(input: &'de [u8], options: &DecodeOptions) -> Deserializer<'de> {
        Deserializer {
            r: Reader::new(input, options),
            implicit: None,
        }
    }

    /// Check that the whole input has been consumed.
    pub fn end(&mut self) -> Result<()> {
        if self.r.is_finished() {
            return Ok(());
        }
        let pos = self.r.position() as u64;
        match self.r.peek()? {
            None => Ok(()),
            Some(_) => Err(Error::at(ErrorKind::TrailingData, pos, "")),
        }
    }

    fn pos(&self) -> u64 {
        self.r.position() as u64
    }

    fn rules(&self) -> Rules {
        self.r.options().rules
    }

    /// The tag to expect for a value whose own tag is `own`.
    fn expected(&mut self, own: Tag) -> (Tag, bool) {
        match self.implicit.take() {
            Some(t) => (Tag::new(t.class, own.constructed, t.number), true),
            None => (own, false),
        }
    }

    fn mismatch(&self, expected: Tag, found: Option<&Event<'de>>) -> Error {
        let (offset, what) = match found.and_then(Event::header) {
            Some(h) => (Some(h.offset), describe(h.tag)),
            None => match found {
                Some(Event::End(_)) | None => (Some(self.pos()), "the end of the SEQUENCE".into()),
                Some(_) => (Some(self.pos()), "contents".into()),
            },
        };
        let what = match found {
            Some(Event::End(_)) => "no more components".into(),
            None => "the end of the input".into(),
            _ => what,
        };
        Error::message(
            ErrorKind::UnexpectedTag,
            offset,
            alloc::format!("expected {}, found {what}", describe(expected)),
        )
    }

    fn next_event(&mut self) -> Result<Event<'de>> {
        self.r
            .next()?
            .ok_or(Error::at(ErrorKind::UnexpectedEnd, self.pos(), ""))
    }

    /// The contents of a value of universal type `number` (possibly
    /// implicitly tagged, possibly constructed under BER/CER).
    fn primitive(&mut self, number: u64) -> Result<(Header, Cow<'de, [u8]>)> {
        self.primitive_any(number, usize::MAX)
    }

    /// [`Deserializer::primitive`] with contents of at most `limit` octets.
    fn primitive_limited(&mut self, number: u64, limit: usize) -> Result<(Header, Cow<'de, [u8]>)> {
        self.primitive_any(number, limit)
    }

    fn primitive_any(&mut self, number: u64, limit: usize) -> Result<(Header, Cow<'de, [u8]>)> {
        let (tag, implicit) = self.expected(Tag::universal(number, false));
        let ev = self.r.peek()?;
        match ev {
            Some(Event::Primitive(h, c)) if same(h.tag, tag) => {
                self.r.next()?;
                if crate::core::scalar(number) && c.len() > crate::core::MAX_SCALAR_LEN {
                    // Before any validation (the reader applies it to
                    // universal tags; this covers implicit ones).
                    return Err(scalar_limit(h.offset));
                }
                if c.len() > limit {
                    return Err(Error::at(
                        ErrorKind::LengthLimit,
                        h.offset,
                        "serde OBJECT IDENTIFIER contents are limited to 64 KiB",
                    ));
                }
                if implicit {
                    check::check_primitive(number, c, self.r.options())
                        .map_err(|v| v.at(h.offset))?;
                    check::check_string_form(
                        Tag::universal(number, false),
                        Some(c.len()),
                        self.rules(),
                    )
                    .map_err(|v| v.at(h.offset))?;
                }
                Ok((h, Cow::Borrowed(c)))
            }
            Some(Event::Start(h)) if same(h.tag, tag) && check::is_segmentable(number) => {
                if implicit && self.rules() == Rules::Der {
                    return Err(Error::at(
                        ErrorKind::NotCanonical,
                        h.offset,
                        "constructed encoding of a string type (10.2)",
                    ));
                }
                self.r.next()?;
                let c = self.segments(h, number)?;
                if implicit {
                    check::check_primitive(number, &c, self.r.options())
                        .map_err(|v| v.at(h.offset))?;
                }
                Ok((h, Cow::Owned(c)))
            }
            other => Err(self.mismatch(tag, other.as_ref())),
        }
    }

    /// Concatenate the segments of a constructed string whose Start has
    /// been read (8.6.4, 8.7.3, 8.23.3). Iterative.
    fn segments(&mut self, outer: Header, number: u64) -> Result<Vec<u8>> {
        let bit_string = number == universal::BIT_STRING;
        let seg = if bit_string {
            universal::BIT_STRING
        } else {
            universal::OCTET_STRING
        };
        let mut out = Vec::new();
        if bit_string {
            out.push(0);
        }
        // REAL and the time types: the 64 KiB limit applies to the whole.
        let limit = if crate::core::scalar(number) {
            crate::core::MAX_SCALAR_LEN
        } else {
            usize::MAX
        };
        let mut depth = 1usize;
        let mut pending_unused: Option<(u8, u64)> = None;
        let mut cer_lens: Vec<usize> = Vec::new();
        while depth > 0 {
            match self.next_event()? {
                Event::Start(h) => {
                    if !h.tag.is_universal(seg) {
                        return Err(seg_tag(h.offset));
                    }
                    if self.rules() == Rules::Cer {
                        return Err(Error::at(
                            ErrorKind::NotCanonical,
                            h.offset,
                            "string fragments must be primitive (9.2)",
                        ));
                    }
                    depth += 1;
                }
                Event::End(_) => depth -= 1,
                Event::Primitive(h, c) => {
                    if !h.tag.is_universal(seg) {
                        return Err(seg_tag(h.offset));
                    }
                    if let Some((u, off)) = pending_unused {
                        if u != 0 {
                            return Err(Error::at(
                                ErrorKind::InvalidValue,
                                off,
                                "only the last segment of a BIT STRING may have unused bits (8.6.4)",
                            ));
                        }
                    }
                    if out.len() + c.len() > limit {
                        return Err(scalar_limit(outer.offset));
                    }
                    cer_lens.push(c.len());
                    if bit_string {
                        let (&u, bits) = c.split_first().ok_or(Error::at(
                            ErrorKind::InvalidValue,
                            h.offset,
                            "BIT STRING contents must start with the unused-bits octet (8.6.2)",
                        ))?;
                        pending_unused = Some((u, h.offset));
                        out[0] = u;
                        out.extend_from_slice(bits);
                    } else {
                        out.extend_from_slice(c);
                    }
                }
                Event::PrimitiveStart(h) | Event::PrimitiveEnd(h) => return Err(seg_tag(h.offset)),
                Event::Chunk(_) => return Err(seg_tag(outer.offset)),
            }
        }
        if self.rules() == Rules::Cer {
            let total = out.len();
            let n = cer_lens.len();
            let fragments_ok = cer_lens
                .iter()
                .take(n.saturating_sub(1))
                .all(|&l| l == check::CER_FRAGMENT)
                && cer_lens.last().is_some_and(|&l| l > 0);
            if total <= check::CER_FRAGMENT || !fragments_ok {
                return Err(Error::at(
                    ErrorKind::NotCanonical,
                    outer.offset,
                    "constructed string not in 1000-octet fragments of more than 1000 octets (9.2)",
                ));
            }
        }
        Ok(out)
    }

    fn integer(&mut self) -> Result<Integer<'de>> {
        let (h, c) = self.primitive(universal::INTEGER)?;
        Integer::new(c).map_err(|e| e.with_offset(h.offset))
    }

    fn start(&mut self, own: Tag) -> Result<Header> {
        let (tag, _) = self.expected(own);
        match self.r.peek()? {
            Some(Event::Start(h)) if same(h.tag, tag) => {
                self.r.next()?;
                Ok(h)
            }
            other => Err(self.mismatch(tag, other.as_ref())),
        }
    }

    fn end_constructed(&mut self) -> Result<()> {
        match self.r.next()? {
            Some(Event::End(_)) => Ok(()),
            other => {
                let offset = other
                    .as_ref()
                    .and_then(Event::header)
                    .map_or(self.pos(), |h| h.offset);
                Err(Error::at(
                    ErrorKind::TrailingData,
                    offset,
                    "more components than the type has",
                ))
            }
        }
    }

    /// X.690 8.14.3: an EXPLICIT tag (and so a CHOICE alternative) wraps
    /// one complete encoding.
    fn not_empty(&mut self, outer: Header) -> Result<()> {
        if self.at_end()? {
            return Err(Error::at(
                ErrorKind::InvalidValue,
                outer.offset,
                "EXPLICIT tag without the encoding it wraps (8.14.3)",
            ));
        }
        Ok(())
    }

    fn at_end(&mut self) -> Result<bool> {
        Ok(matches!(self.r.peek()?, None | Some(Event::End(_))))
    }

    fn string(&mut self) -> Result<(StringType, Cow<'de, str>, u64)> {
        self.string_of(false)
    }

    /// Any character string (with `iso2022`: the ISO 2022 types too, read
    /// as their octets).
    fn any_string(&mut self) -> Result<(StringType, Cow<'de, str>, u64)> {
        self.string_of(true)
    }

    fn string_of(&mut self, iso2022: bool) -> Result<(StringType, Cow<'de, str>, u64)> {
        let number = match (self.implicit, self.r.peek()?) {
            (Some(_), _) => universal::UTF8_STRING,
            (None, Some(Event::Primitive(h, _) | Event::Start(h)))
                if h.tag.class == Class::Universal =>
            {
                h.tag.number
            }
            _ => universal::UTF8_STRING,
        };
        let kind = match StringType::from_tag_number(number) {
            Some(k) if k.checks_contents() || iso2022 => k,
            _ => StringType::Utf8,
        };
        let (h, c) = self.primitive(kind.tag_number())?;
        let bad = || {
            Error::at(
                ErrorKind::InvalidValue,
                h.offset,
                "character string contents not valid for its type (8.23)",
            )
        };
        let text = match c {
            Cow::Borrowed(b) => kind.decode(b).ok_or_else(bad)?,
            Cow::Owned(v) => Cow::Owned(kind.decode(&v).ok_or_else(bad)?.into_owned()),
        };
        Ok((kind, text, h.offset))
    }
}

impl<'de> Deserializer<'de> {
    /// `Explicit` / `Implicit`: send the wrapper the class and number of
    /// the next element (or a probe value), then its value. Out of line, so
    /// that the frame on the recursive path stays small.
    #[inline(never)]
    fn tagged<V: Visitor<'de>>(&mut self, explicit: bool, v: V) -> Result<V::Value> {
        let (class, number) = if self.implicit.is_some() {
            (PROBE_MATCHED, 0)
        } else {
            match self.r.peek()? {
                Some(Event::Start(h)) => (h.tag.class.bits() >> 6, h.tag.number),
                Some(Event::Primitive(h, _)) if !explicit => {
                    (h.tag.class.bits() >> 6, h.tag.number)
                }
                _ => (PROBE_ABSENT, 0),
            }
        };
        v.visit_seq(TagProbe {
            de: self,
            explicit,
            class,
            number,
            index: 0,
        })
    }

    /// A SEQUENCE OF (`own` = SEQUENCE) or SET OF (`own` = SET).
    fn seq_with<V: Visitor<'de>>(&mut self, own: Tag, v: V) -> Result<V::Value> {
        let check_order = own == Tag::SET && self.rules().is_canonical();
        self.start(own)?;
        let out = v.visit_seq(Seq {
            de: &mut *self,
            fixed: None,
            order: check_order.then_some(None),
        })?;
        self.end_constructed()?;
        Ok(out)
    }

    /// The contents of a reserved-name value, handed to its visitor.
    fn reserved<V: Visitor<'de>>(&mut self, p: Proto, v: V) -> Result<V::Value> {
        use universal::*;
        let pick = |de: &mut Self, numbers: &[u64]| -> Result<u64> {
            Ok(match (de.implicit, de.r.peek()?) {
                (None, Some(Event::Primitive(h, _) | Event::Start(h)))
                    if h.tag.class == Class::Universal && numbers.contains(&h.tag.number) =>
                {
                    h.tag.number
                }
                _ => numbers[0],
            })
        };
        match p {
            Proto::Integer | Proto::Real => {
                let n = if p == Proto::Integer { INTEGER } else { REAL };
                match self.primitive(n)?.1 {
                    Cow::Borrowed(b) => v.visit_borrowed_bytes(b),
                    Cow::Owned(b) => v.visit_byte_buf(b),
                }
            }
            Proto::Enumerated => {
                let (h, c) = self.primitive(ENUMERATED)?;
                let i = Integer::new(c).map_err(|e| e.with_offset(h.offset))?;
                v.visit_i64(i64::try_from(&i).map_err(|e| e.with_offset(h.offset))?)
            }
            Proto::Raw => {
                if self.implicit.is_some() {
                    return Err(unsupported("an IMPLICIT tag cannot apply to a raw element"));
                }
                match self.r.read_raw()? {
                    Some(raw) => v.visit_borrowed_bytes(raw),
                    None => {
                        let ev = self.r.peek()?;
                        Err(self.mismatch(Tag::SEQUENCE, ev.as_ref()))
                    }
                }
            }
            Proto::Oid => {
                let n = pick(self, &[OBJECT_IDENTIFIER, RELATIVE_OID])?;
                // The serde OID limit, as on serialising (checked before
                // the contents are validated or copied).
                let c = self.primitive_limited(n, super::proto::MAX_STAGED_LEN)?.1;
                v.visit_seq(PairSeq::new(n == RELATIVE_OID, Second::Bytes(c)))
            }
            Proto::Time => {
                let n = pick(self, &[GENERALIZED_TIME, UTC_TIME])?;
                let c = self.primitive(n)?.1;
                v.visit_seq(PairSeq::new(n as u8, Second::Bytes(c)))
            }
            Proto::Bits => {
                let (h, c) = self.primitive(BIT_STRING)?;
                let unused = c.first().copied().ok_or(Error::at(
                    ErrorKind::InvalidValue,
                    h.offset,
                    "BIT STRING contents must start with the unused-bits octet (8.6.2)",
                ))?;
                let bits = match c {
                    Cow::Borrowed(b) => Cow::Borrowed(&b[1..]),
                    Cow::Owned(mut b) => {
                        b.remove(0);
                        Cow::Owned(b)
                    }
                };
                v.visit_seq(PairSeq::new(unused, Second::Bytes(bits)))
            }
            Proto::Text => {
                let (kind, text, _) = self.any_string()?;
                v.visit_seq(PairSeq::new(kind.tag_number() as u8, Second::Str(text)))
            }
            Proto::SetOf => v.visit_newtype_struct(SetOfDe { de: self }),
            Proto::Explicit => self.tagged(true, v),
            Proto::Implicit => self.tagged(false, v),
        }
    }
}

fn scalar_limit(offset: u64) -> Error {
    Error::at(
        ErrorKind::LengthLimit,
        offset,
        "REAL and time contents are limited to 64 KiB",
    )
}

fn seg_tag(offset: u64) -> Error {
    Error::at(
        ErrorKind::InvalidValue,
        offset,
        "segment of a constructed string has the wrong tag (8.7.3.2, 8.6.4.1)",
    )
}

fn unsupported(what: &'static str) -> Error {
    Error::new(ErrorKind::Unsupported, None, what)
}

macro_rules! int {
    ($method:ident, $t:ty, $visit:ident) => {
        fn $method<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
            let i = self.integer()?;
            let n = <$t>::try_from(&i)?;
            v.$visit(n.into())
        }
    };
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = Error;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        use universal::*;
        let ev = self.r.peek()?;
        let Some(ev) = ev else {
            return Err(Error::at(ErrorKind::UnexpectedEnd, self.pos(), ""));
        };
        let h = match ev.header() {
            Some(h) => *h,
            None => return Err(self.mismatch(Tag::SEQUENCE, Some(&ev))),
        };
        if self.implicit.is_some() || h.tag.class != Class::Universal {
            self.implicit = None;
            return match ev {
                Event::Primitive(_, c) => {
                    self.r.next()?;
                    v.visit_borrowed_bytes(c)
                }
                Event::Start(_) => {
                    self.r.next()?;
                    let out = v.visit_seq(Seq {
                        de: &mut *self,
                        fixed: None,
                        order: None,
                    })?;
                    self.end_constructed()?;
                    Ok(out)
                }
                _ => Err(self.mismatch(Tag::SEQUENCE, Some(&ev))),
            };
        }
        match h.tag.number {
            BOOLEAN => self.deserialize_bool(v),
            INTEGER | ENUMERATED => {
                let n = h.tag.number;
                let (hh, c) = self.primitive(n)?;
                let i = Integer::new(c).map_err(|e| e.with_offset(hh.offset))?;
                if let Some(x) = i.to_i64() {
                    v.visit_i64(x)
                } else if let Some(x) = i.to_u64() {
                    v.visit_u64(x)
                } else if let Some(x) = i.to_i128() {
                    v.visit_i128(x)
                } else if let Some(x) = i.to_u128() {
                    v.visit_u128(x)
                } else {
                    v.visit_byte_buf(i.as_bytes().to_vec())
                }
            }
            REAL => self.deserialize_f64(v),
            NULL => self.deserialize_unit(v),
            OCTET_STRING => self.deserialize_bytes(v),
            OBJECT_IDENTIFIER | RELATIVE_OID => {
                let (hh, c) = self.primitive(h.tag.number)?;
                let oid = if h.tag.number == RELATIVE_OID {
                    Oid::new_relative(c)
                } else {
                    Oid::new(c)
                }
                .map_err(|e| e.with_offset(hh.offset))?;
                v.visit_string(oid.to_dotted())
            }
            UTC_TIME | GENERALIZED_TIME => {
                let (_, c) = self.primitive(h.tag.number)?;
                match c {
                    Cow::Borrowed(b) => match core::str::from_utf8(b) {
                        Ok(s) => v.visit_borrowed_str(s),
                        Err(_) => v.visit_borrowed_bytes(b),
                    },
                    Cow::Owned(b) => v.visit_byte_buf(b),
                }
            }
            SEQUENCE | SET => {
                self.r.next()?;
                let out = v.visit_seq(Seq {
                    de: &mut *self,
                    fixed: None,
                    order: None,
                })?;
                self.end_constructed()?;
                Ok(out)
            }
            n if StringType::from_tag_number(n).is_some_and(StringType::checks_contents) => {
                self.deserialize_str(v)
            }
            n => {
                let (_, c) = if check::is_segmentable(n) || !h.tag.constructed {
                    self.primitive(n)?
                } else {
                    // EXTERNAL and the other constructed universal types.
                    self.r.next()?;
                    let out = v.visit_seq(Seq {
                        de: &mut *self,
                        fixed: None,
                        order: None,
                    })?;
                    self.end_constructed()?;
                    return Ok(out);
                };
                match c {
                    Cow::Borrowed(b) => v.visit_borrowed_bytes(b),
                    Cow::Owned(b) => v.visit_byte_buf(b),
                }
            }
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        let (_, c) = self.primitive(universal::BOOLEAN)?;
        v.visit_bool(c.first().is_some_and(|&b| b != 0))
    }

    int!(deserialize_i8, i8, visit_i8);
    int!(deserialize_i16, i16, visit_i16);
    int!(deserialize_i32, i32, visit_i32);
    int!(deserialize_i64, i64, visit_i64);
    int!(deserialize_i128, i128, visit_i128);
    int!(deserialize_u8, u8, visit_u8);
    int!(deserialize_u16, u16, visit_u16);
    int!(deserialize_u32, u32, visit_u32);
    int!(deserialize_u64, u64, visit_u64);
    int!(deserialize_u128, u128, visit_u128);

    fn deserialize_f32<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        let (_, c) = self.primitive(universal::REAL)?;
        v.visit_f32(Real::new(c)?.to_f64() as f32)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        let (_, c) = self.primitive(universal::REAL)?;
        v.visit_f64(Real::new(c)?.to_f64())
    }

    fn deserialize_char<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        let (_, text, off) = self.string()?;
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => v.visit_char(c),
            _ => Err(Error::at(
                ErrorKind::InvalidValue,
                off,
                "expected a string of exactly one character",
            )),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        match self.string()?.1 {
            Cow::Borrowed(s) => v.visit_borrowed_str(s),
            Cow::Owned(s) => v.visit_string(s),
        }
    }

    fn deserialize_string<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.deserialize_str(v)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        match self.primitive(universal::OCTET_STRING)?.1 {
            Cow::Borrowed(b) => v.visit_borrowed_bytes(b),
            Cow::Owned(b) => v.visit_byte_buf(b),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.deserialize_bytes(v)
    }

    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        let ev = self.r.peek()?;
        let present = match (ev, self.implicit) {
            (None | Some(Event::End(_)), _) => false,
            (Some(e), Some(t)) => e.header().is_some_and(|h| same(h.tag, t)),
            (Some(_), None) => true,
        };
        if present {
            v.visit_some(self)
        } else {
            self.implicit = None;
            v.visit_none()
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.primitive(universal::NULL)?;
        v.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        self.deserialize_unit(v)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        if name.starts_with(names::PREFIX) {
            let Some(p) = Proto::from_name(name) else {
                return Err(unsupported(
                    "the $utilify_asn1:: newtype name prefix is reserved",
                ));
            };
            return self.reserved(p, v);
        }
        v.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.seq_with(Tag::SEQUENCE, v)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, v: V) -> Result<V::Value> {
        self.start(Tag::SEQUENCE)?;
        let out = v.visit_seq(Seq {
            de: &mut *self,
            fixed: Some(len),
            order: None,
        })?;
        self.end_constructed()?;
        Ok(out)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        v: V,
    ) -> Result<V::Value> {
        let _ = name;
        self.deserialize_tuple(len, v)
    }

    fn deserialize_map<V: Visitor<'de>>(self, _v: V) -> Result<V::Value> {
        Err(unsupported("maps have no ASN.1 mapping"))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        self.deserialize_tuple(fields.len(), v)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        if self.implicit.is_some() {
            return Err(Error::new(
                ErrorKind::Unsupported,
                Some(self.pos()),
                "an IMPLICIT tag cannot apply to an enum (X.680 31.2.9); use Enumerated for ENUMERATED",
            ));
        }
        let ev = self.r.peek()?;
        match ev {
            Some(Event::Start(h)) if h.tag.class == Class::ContextSpecific => {
                self.r.next()?;
                self.not_empty(h)?;
                let index = u32::try_from(h.tag.number).map_err(|_| {
                    Error::at(ErrorKind::UnexpectedTag, h.offset, "CHOICE index too large")
                })?;
                let out = v.visit_enum(Variant {
                    de: &mut *self,
                    index,
                    unit: false,
                })?;
                self.end_constructed()?;
                Ok(out)
            }
            _ => {
                let (h, c) = self.primitive(universal::ENUMERATED)?;
                let i = Integer::new(c).map_err(|e| e.with_offset(h.offset))?;
                let index = u32::try_from(&i).map_err(|e| e.with_offset(h.offset))?;
                v.visit_enum(Variant {
                    de: &mut *self,
                    index,
                    unit: true,
                })
            }
        }
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, _v: V) -> Result<V::Value> {
        Err(unsupported("identifiers are not encoded"))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.implicit = None;
        self.r.skip()?;
        v.visit_unit()
    }
}

/// Components of a SEQUENCE (`fixed`: a struct or tuple of that many
/// fields) or SEQUENCE OF.
struct Seq<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    fixed: Option<usize>,
    /// SET OF under CER/DER: the previous component's encoding range, to
    /// check the order of complete encodings (11.6).
    order: Option<Option<(usize, usize)>>,
}

impl<'de> Seq<'_, 'de> {
    /// SEQUENCE OF / SET OF elements: out of line, so that the frame on the
    /// recursive struct path stays small (serde recursion uses the stack).
    #[inline(never)]
    fn unbounded<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.de.at_end()? {
            return Ok(None);
        }
        let start = self.de.r.position();
        let v = seed.deserialize(&mut *self.de)?;
        let end = self.de.r.position();
        if end == start {
            // An absent OPTIONAL (or anything else that reads nothing) is not
            // a component: it would repeat forever.
            return Err(Error::at(
                ErrorKind::InvalidValue,
                start as u64,
                "SEQUENCE OF / SET OF component that consumes no input (an absent OPTIONAL element type)",
            ));
        }
        if let Some(prev) = &mut self.order {
            let input = self.de.r.input();
            if let Some((ps, pe)) = *prev {
                if !check::padded_le(&input[ps..pe], &input[start..end]) {
                    return Err(Error::at(
                        ErrorKind::NotCanonical,
                        start as u64,
                        "SET OF components not in encoding order (11.6)",
                    ));
                }
            }
            *prev = Some((start, end));
        }
        Ok(Some(v))
    }
}

impl<'de> de::SeqAccess<'de> for Seq<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        match &mut self.fixed {
            Some(0) => Ok(None),
            Some(n) => {
                // A missing trailing component reaches the field's own
                // deserializer: `None` for an Option, an error otherwise.
                *n -= 1;
                seed.deserialize(&mut *self.de).map(Some)
            }
            None => self.unbounded(seed),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        self.fixed
    }
}

/// The `(class, number, value)` payload of a tagging wrapper: the class
/// and number of the next element (or a probe value), then the value.
struct TagProbe<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    explicit: bool,
    class: u8,
    number: u64,
    index: u8,
}

impl<'de> de::SeqAccess<'de> for TagProbe<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        let i = self.index;
        self.index = self.index.saturating_add(1);
        match i {
            0 => seed.deserialize(self.class.into_deserializer()).map(Some),
            1 => seed.deserialize(self.number.into_deserializer()).map(Some),
            2 => seed
                .deserialize(ProbeValue {
                    de: &mut *self.de,
                    explicit: self.explicit,
                    class: self.class,
                    number: self.number,
                })
                .map(Some),
            _ => Ok(None),
        }
    }
}

/// The value field of a tagging payload: the component itself, or (when the
/// wrapper found its tag absent and asks with the reserved `Absent` name)
/// nothing, so `None` or a native error results without consuming input.
struct ProbeValue<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    explicit: bool,
    class: u8,
    number: u64,
}

impl<'a, 'de> ProbeValue<'a, 'de> {
    /// The value is present: deserialize it with `f`.
    fn present<T>(self, f: impl FnOnce(&mut Deserializer<'de>) -> Result<T>) -> Result<T> {
        if self.class == PROBE_ABSENT {
            return Err(Error::at(
                ErrorKind::UnexpectedTag,
                self.de.pos(),
                "tagged component absent",
            ));
        }
        let class = match self.class & 3 {
            0 => Class::Universal,
            1 => Class::Application,
            2 => Class::ContextSpecific,
            _ => Class::Private,
        };
        if self.explicit {
            // With an enclosing IMPLICIT tag pending, `start` expects that
            // tag instead.
            let outer = self.de.start(Tag::new(class, true, self.number))?;
            self.de.not_empty(outer)?;
            let v = f(&mut *self.de)?;
            self.de.end_constructed()?;
            Ok(v)
        } else {
            if self.class != PROBE_MATCHED {
                self.de.implicit = Some(Tag::new(class, false, self.number));
            }
            f(&mut *self.de)
        }
    }
}

macro_rules! probe_forward {
    ($($m:ident)*) => {$(
        fn $m<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
            self.present(|d| de::Deserializer::$m(d, v))
        }
    )*};
}

impl<'de> de::Deserializer<'de> for ProbeValue<'_, 'de> {
    type Error = Error;

    probe_forward!(deserialize_any deserialize_bool deserialize_i8 deserialize_i16
        deserialize_i32 deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16
        deserialize_u32 deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64
        deserialize_char deserialize_str deserialize_string deserialize_bytes
        deserialize_byte_buf deserialize_option deserialize_unit deserialize_seq
        deserialize_map deserialize_identifier deserialize_ignored_any);

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        self.present(|d| de::Deserializer::deserialize_unit_struct(d, name, v))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        if name == names::ABSENT {
            return v.visit_newtype_struct(Absent::unknown());
        }
        self.present(|d| de::Deserializer::deserialize_newtype_struct(d, name, v))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, v: V) -> Result<V::Value> {
        self.present(|d| de::Deserializer::deserialize_tuple(d, len, v))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        v: V,
    ) -> Result<V::Value> {
        self.present(|d| de::Deserializer::deserialize_tuple_struct(d, name, len, v))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        self.present(|d| de::Deserializer::deserialize_struct(d, name, fields, v))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        self.present(|d| de::Deserializer::deserialize_enum(d, name, variants, v))
    }

    fn is_human_readable(&self) -> bool {
        false
    }
}

/// The second field of a two-field payload.
enum Second<'de> {
    Bytes(Cow<'de, [u8]>),
    Str(Cow<'de, str>),
}

/// A two-field payload `(scalar, data)`.
struct PairSeq<'de, A> {
    first: Option<A>,
    second: Option<Second<'de>>,
}

impl<'de, A> PairSeq<'de, A> {
    fn new(first: A, second: Second<'de>) -> PairSeq<'de, A> {
        PairSeq {
            first: Some(first),
            second: Some(second),
        }
    }
}

impl<'de, A: IntoDeserializer<'de, Error>> de::SeqAccess<'de> for PairSeq<'de, A> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if let Some(a) = self.first.take() {
            return seed.deserialize(a.into_deserializer()).map(Some);
        }
        match self.second.take() {
            Some(Second::Bytes(Cow::Borrowed(b))) => seed
                .deserialize(de::value::BorrowedBytesDeserializer::new(b))
                .map(Some),
            Some(Second::Bytes(Cow::Owned(v))) => seed.deserialize(OwnedBytes(v)).map(Some),
            Some(Second::Str(Cow::Borrowed(t))) => seed
                .deserialize(de::value::BorrowedStrDeserializer::new(t))
                .map(Some),
            Some(Second::Str(Cow::Owned(t))) => seed
                .deserialize(de::value::StringDeserializer::new(t))
                .map(Some),
            None => Ok(None),
        }
    }
}

/// The payload of `SetOf`: a SET OF, nothing else.
struct SetOfDe<'a, 'de> {
    de: &'a mut Deserializer<'de>,
}

impl<'de> de::Deserializer<'de> for SetOfDe<'_, 'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.de.seq_with(Tag::SET, v)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    ::serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// Deserializes an absent tagged component: `None` for an `Option`, an
/// error for anything else.
struct Absent;

impl Absent {
    fn unknown() -> Absent {
        Absent
    }
}

impl<'de> de::Deserializer<'de> for Absent {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, _v: V) -> Result<V::Value> {
        Err(Error::new(
            ErrorKind::UnexpectedTag,
            None,
            "a tagged component is missing",
        ))
    }

    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        v.visit_none()
    }

    /// A nested tagging wrapper is absent too (its value is then `None` or
    /// an error); other reserved values are missing.
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        match Proto::from_name(name) {
            Some(Proto::Explicit | Proto::Implicit) => v.visit_seq(AbsentProbe(0)),
            Some(_) => self.deserialize_any(v),
            None if name == names::ABSENT || !name.starts_with(names::PREFIX) => {
                v.visit_newtype_struct(self)
            }
            None => self.deserialize_any(v),
        }
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    ::serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

/// The probe of an absent tagging wrapper: no element here.
struct AbsentProbe(u8);

impl<'de> de::SeqAccess<'de> for AbsentProbe {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        self.0 += 1;
        match self.0 {
            1 => seed.deserialize(PROBE_ABSENT.into_deserializer()).map(Some),
            2 => seed.deserialize(0u64.into_deserializer()).map(Some),
            3 => seed.deserialize(Absent).map(Some),
            _ => Ok(None),
        }
    }
}

struct OwnedBytes(Vec<u8>);

impl<'de> de::Deserializer<'de> for OwnedBytes {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        v.visit_byte_buf(self.0)
    }
    ::serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// A CHOICE alternative (`[index]` constructed) or an ENUMERATED value.
struct Variant<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    index: u32,
    unit: bool,
}

impl<'de> de::EnumAccess<'de> for Variant<'_, 'de> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, Self)> {
        let d: de::value::U32Deserializer<Error> = self.index.into_deserializer();
        let v = seed.deserialize(d)?;
        Ok((v, self))
    }
}

impl<'de> de::VariantAccess<'de> for Variant<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        if self.unit {
            Ok(())
        } else {
            Err(Error::at(
                ErrorKind::UnexpectedTag,
                self.de.pos(),
                "a unit variant is encoded as ENUMERATED, not as a CHOICE alternative",
            ))
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        self.data()?;
        seed.deserialize(&mut *self.de)
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, v: V) -> Result<V::Value> {
        self.data()?;
        de::Deserializer::deserialize_tuple(&mut *self.de, len, v)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        self.data()?;
        de::Deserializer::deserialize_tuple(&mut *self.de, fields.len(), v)
    }
}

impl Variant<'_, '_> {
    fn data(&self) -> Result<()> {
        if self.unit {
            return Err(Error::at(
                ErrorKind::UnexpectedTag,
                self.de.pos(),
                "expected a CHOICE alternative [index], found ENUMERATED",
            ));
        }
        Ok(())
    }
}
