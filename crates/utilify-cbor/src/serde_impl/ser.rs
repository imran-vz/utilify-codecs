//! The serde `Serializer`: preferred serialization (RFC 8949 §4.1) written
//! straight to a sink.

use core::fmt::Display;

use serde::ser::{self, Serialize};

use super::{CHUNKED_TEXT_TOKEN, INDEFINITE_TOKEN, SIMPLE_TOKEN, TAG_TOKEN, UNDEFINED_TOKEN};
use crate::encode::{float_bytes, head};
use crate::encoder::Write;
use crate::error::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Normal,
    /// After `Tagged`: the next `serialize_tuple(2)` is (tag number, content).
    TagTuple,
    /// The next unsigned integer is a tag number.
    TagNumber,
    /// The next `u8` is a simple value.
    Simple,
    /// The next sequence or map is written with an indefinite length.
    Indefinite,
    /// The next item is `collect_str` of the chunks of an
    /// indefinite-length text string (each `write_str` is a chunk).
    ChunkedText,
    /// The next item is `()` for `undefined`.
    Undefined,
}

/// A serde serializer writing CBOR to a [`Write`] sink.
///
/// Integers and floats take their shortest form (§4.1); `i128`/`u128`
/// values outside the basic integer range become bignums (tags 2 and 3,
/// §3.4.3); sequences and maps of unknown length are written with
/// indefinite lengths; structs become maps with text keys; enums are
/// externally tagged (`"Unit"`, `{"Newtype": content}`); byte slices (with
/// `serde_bytes`) become byte strings; [`Tagged`](crate::Tagged) becomes a
/// tag. Map keys may be of any type.
///
/// Wrap unbuffered `std::io` writers in a `BufWriter`: items are written as
/// they are produced.
///
/// # Reserved names
///
/// Newtype-struct names starting with `$utilify_cbor::` are reserved for
/// this crate's private protocols (`Tagged`, `Value`'s `undefined`, simple
/// values, indefinite lengths and string chunks). Their metadata is data in
/// the payload, so other formats see an ordinary value (a tag as
/// `[tag, content]`, `undefined` as unit, a simple value as its number, an
/// indefinite-length string as its sequence of chunks). This serializer
/// checks the payload's shape and fails for anything else; the state a name
/// sets is scoped to its payload.
///
/// ```
/// use serde::Serialize;
/// use utilify_cbor::Serializer;
///
/// #[derive(Serialize)]
/// struct Point { x: i32, y: i32 }
///
/// let mut ser = Serializer::new(Vec::new());
/// Point { x: 1, y: -2 }.serialize(&mut ser)?;
/// assert_eq!(ser.into_inner(), [0xa2, 0x61, b'x', 0x01, 0x61, b'y', 0x21]);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
#[derive(Debug)]
pub struct Serializer<W> {
    out: W,
    canonical_nan: bool,
    mode: Mode,
    /// Limit on text produced by `collect_str`.
    max_text: usize,
    /// Tag heads not yet written: a tag is committed when its content
    /// writes its first byte, so a payload of the wrong shape leaves no
    /// output.
    staged: alloc::vec::Vec<u64>,
    /// Bignum tags (2, 3) on byte strings are written in preferred form.
    preferred_bignums: bool,
}

impl<W: Write> Serializer<W> {
    /// A serializer writing to `out`.
    pub const fn new(out: W) -> Self {
        Serializer {
            out,
            canonical_nan: false,
            mode: Mode::Normal,
            max_text: usize::MAX,
            staged: alloc::vec::Vec::new(),
            preferred_bignums: true,
        }
    }

    /// Whether bignums (tags 2 and 3 on byte strings) are written in
    /// preferred serialization (§3.4.3, the default): without leading
    /// zero bytes, and as integers when they fit.
    pub(crate) fn preferred_bignums(mut self, yes: bool) -> Self {
        self.preferred_bignums = yes;
        self
    }

    /// Limits the text `collect_str` may produce (it is formatted into
    /// memory before its length head is written).
    pub(crate) fn max_text(mut self, bytes: usize) -> Self {
        self.max_text = bytes;
        self
    }

    /// Write every NaN as `0xf97e00` (§4.2.2).
    #[must_use]
    pub fn canonical_nan(mut self, yes: bool) -> Self {
        self.canonical_nan = yes;
        self
    }

    /// The sink.
    pub fn into_inner(self) -> W {
        self.out
    }

    /// The sink.
    pub fn get_ref(&self) -> &W {
        &self.out
    }

    /// The sink.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    fn head(&mut self, major: u8, arg: u64) -> Result<(), Error> {
        let (b, n) = head(major, arg);
        self.emit(&b[..n])
    }

    /// Writes output, after any staged tag heads.
    fn emit(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if !self.staged.is_empty() {
            for n in core::mem::take(&mut self.staged) {
                let (b, len) = head(6, n);
                self.out.write_all(&b[..len])?;
            }
        }
        self.out.write_all(bytes)
    }

    fn take_mode(&mut self) -> Mode {
        core::mem::replace(&mut self.mode, Mode::Normal)
    }

    /// Checks that a special mode is not pending (the value is not what the
    /// mode needs).
    fn plain(&mut self) -> Result<(), Error> {
        match self.take_mode() {
            Mode::Normal => Ok(()),
            other => Err(mode_error(other)),
        }
    }

    fn unsigned(&mut self, n: u64) -> Result<(), Error> {
        self.unsigned_from(n, false)
    }

    /// `u8`: whether the value came from `serialize_u8` (the only shape of
    /// a simple value's payload).
    fn unsigned_from(&mut self, n: u64, u8: bool) -> Result<(), Error> {
        match self.take_mode() {
            Mode::TagNumber => {
                self.staged.push(n);
                Ok(())
            }
            Mode::Simple if !u8 => Err(mode_error(Mode::Simple)),
            Mode::Simple => {
                let s = u8::try_from(n)
                    .ok()
                    .and_then(crate::Simple::new)
                    .ok_or_else(|| unsupported("simple value 20..=31 or above 255"))?;
                let v = s.get();
                if v < 24 {
                    self.emit(&[0xe0 | v])
                } else {
                    self.emit(&[0xf8, v])
                }
            }
            Mode::Normal => self.head(0, n),
            other => Err(mode_error(other)),
        }
    }

    fn signed(&mut self, n: i64) -> Result<(), Error> {
        if n >= 0 {
            return self.unsigned(n as u64);
        }
        self.plain()?;
        self.head(1, !(n as u64))
    }

    fn big(&mut self, negative: bool, magnitude: u128) -> Result<(), Error> {
        // `magnitude` is the argument: the value is n or -1 - n.
        if let Ok(n) = u64::try_from(magnitude) {
            return self.head(if negative { 1 } else { 0 }, n);
        }
        let bytes = magnitude.to_be_bytes();
        let start = bytes.iter().position(|&b| b != 0).unwrap_or(15);
        self.head(6, if negative { 3 } else { 2 })?;
        self.head(2, (16 - start) as u64)?;
        self.emit(&bytes[start..])
    }

    fn container(&mut self, major: u8, len: Option<usize>) -> Result<Option<u64>, Error> {
        let mode = self.take_mode();
        match mode {
            Mode::Normal | Mode::Indefinite => {}
            other => return Err(mode_error(other)),
        }
        match len {
            Some(n) if mode == Mode::Normal => {
                self.head(major, n as u64)?;
                Ok(Some(n as u64))
            }
            _ => {
                self.emit(&[(major << 5) | 31])?;
                Ok(None)
            }
        }
    }
}

/// The error for a reserved name whose payload has the wrong shape.
fn mode_error(mode: Mode) -> Error {
    unsupported(match mode {
        Mode::TagTuple | Mode::TagNumber => "a tag must be (u64, content)",
        Mode::Simple => "a simple value must be a u8",
        Mode::Indefinite => "an indefinite-length item must be a sequence or a map",
        Mode::ChunkedText => "string chunks must be given with collect_str",
        Mode::Undefined => "undefined must be ()",
        Mode::Normal => "unexpected payload",
    })
}

fn unsupported(reason: &'static str) -> Error {
    Error::without_offset(ErrorKind::Unsupported { reason })
}

/// Arrays, maps, structs and tags being written.
#[derive(Debug)]
pub struct Compound<'a, W> {
    ser: &'a mut Serializer<W>,
    /// Items (map entries) still expected; `None` for indefinite lengths.
    remaining: Option<u64>,
    /// Writing a `Tagged` as (number, content): elements seen.
    tag: Option<u8>,
    /// Closing a one-entry map around an enum variant: nothing to write.
    variant: bool,
}

impl<W: Write> Compound<'_, W> {
    fn item(&mut self) -> Result<(), Error> {
        match &mut self.remaining {
            None => Ok(()),
            Some(0) => Err(unsupported("more items than the announced length")),
            Some(n) => {
                *n -= 1;
                Ok(())
            }
        }
    }

    fn finish(self) -> Result<(), Error> {
        if let Some(seen) = self.tag {
            if seen == 2 {
                return Ok(());
            }
            // The number was staged without content: nothing is written.
            if seen == 1 {
                self.ser.staged.pop();
            }
            return Err(unsupported("a tag must be (u64, content)"));
        }
        match self.remaining {
            None => self.ser.emit(&[0xff]),
            Some(0) => Ok(()),
            Some(_) => Err(unsupported("fewer items than the announced length")),
        }?;
        let _ = self.variant;
        Ok(())
    }
}

impl<'a, W: Write> ser::Serializer for &'a mut Serializer<W> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, W>;
    type SerializeTuple = Compound<'a, W>;
    type SerializeTupleStruct = Compound<'a, W>;
    type SerializeTupleVariant = Compound<'a, W>;
    type SerializeMap = Compound<'a, W>;
    type SerializeStruct = Compound<'a, W>;
    type SerializeStructVariant = Compound<'a, W>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, v: bool) -> Result<(), Error> {
        self.plain()?;
        self.emit(&[if v { 0xf5 } else { 0xf4 }])
    }

    fn serialize_i8(self, v: i8) -> Result<(), Error> {
        self.signed(v as i64)
    }
    fn serialize_i16(self, v: i16) -> Result<(), Error> {
        self.signed(v as i64)
    }
    fn serialize_i32(self, v: i32) -> Result<(), Error> {
        self.signed(v as i64)
    }
    fn serialize_i64(self, v: i64) -> Result<(), Error> {
        self.signed(v)
    }
    fn serialize_i128(self, v: i128) -> Result<(), Error> {
        if let Ok(n) = i64::try_from(v) {
            return self.signed(n);
        }
        if v > 0 {
            return self.serialize_u128(v as u128);
        }
        self.plain()?;
        // -1 - n = v, so n = -1 - v = !v as unsigned.
        self.big(true, !v as u128)
    }

    fn serialize_u8(self, v: u8) -> Result<(), Error> {
        self.unsigned_from(v as u64, true)
    }
    fn serialize_u16(self, v: u16) -> Result<(), Error> {
        self.unsigned(v as u64)
    }
    fn serialize_u32(self, v: u32) -> Result<(), Error> {
        self.unsigned(v as u64)
    }
    fn serialize_u64(self, v: u64) -> Result<(), Error> {
        self.unsigned(v)
    }
    fn serialize_u128(self, v: u128) -> Result<(), Error> {
        if let Ok(n) = u64::try_from(v) {
            return self.unsigned(n);
        }
        self.plain()?;
        self.big(false, v)
    }

    fn serialize_f32(self, v: f32) -> Result<(), Error> {
        self.serialize_f64(crate::float::f32_to_f64(v.to_bits()))
    }
    fn serialize_f64(self, v: f64) -> Result<(), Error> {
        self.plain()?;
        let (b, n) = float_bytes(v, self.canonical_nan);
        self.emit(&b[..n])
    }

    fn serialize_char(self, v: char) -> Result<(), Error> {
        let mut b = [0u8; 4];
        self.serialize_str(v.encode_utf8(&mut b))
    }

    fn serialize_str(self, v: &str) -> Result<(), Error> {
        self.plain()?;
        self.head(3, v.len() as u64)?;
        self.emit(v.as_bytes())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), Error> {
        self.plain()?;
        let big = match self.staged.last() {
            Some(&t @ (2 | 3)) if self.preferred_bignums => Some(t == 3),
            _ => None,
        };
        let Some(negative) = big else {
            self.head(2, v.len() as u64)?;
            return self.emit(v);
        };
        // A bignum's content: leading zeros dropped (at most the text
        // limit of them scanned), an integer when it fits (§3.4.3).
        let limit = self.max_text;
        let z = v
            .iter()
            .take(limit.saturating_add(1))
            .take_while(|&&b| b == 0)
            .count();
        if z > limit {
            return Err(Error::without_offset(ErrorKind::ItemTooLarge { limit }));
        }
        let mag = &v[z..];
        if mag.len() <= 8 {
            self.staged.pop();
            let n = mag.iter().fold(0u64, |a, &b| (a << 8) | u64::from(b));
            return self.head(if negative { 1 } else { 0 }, n);
        }
        self.head(2, mag.len() as u64)?;
        self.emit(mag)
    }

    fn serialize_none(self) -> Result<(), Error> {
        self.plain()?;
        self.emit(&[0xf6])
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Error> {
        // A reserved payload is never an `Option`.
        if self.mode != Mode::Normal {
            return Err(mode_error(self.take_mode()));
        }
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Error> {
        if self.mode == Mode::Undefined {
            self.mode = Mode::Normal;
            return self.emit(&[0xf7]);
        }
        self.plain()?;
        self.emit(&[0xf6])
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<(), Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        let next = match name {
            TAG_TOKEN => Mode::TagTuple,
            SIMPLE_TOKEN => Mode::Simple,
            INDEFINITE_TOKEN => Mode::Indefinite,
            CHUNKED_TEXT_TOKEN => Mode::ChunkedText,
            UNDEFINED_TOKEN => Mode::Undefined,
            _ => return value.serialize(self),
        };
        // A reserved name: the payload must have the protocol's shape; the
        // mode it sets is scoped to that payload.
        self.plain()?;
        self.mode = next;
        // Tag heads staged by this payload are scoped to it: on any error
        // they are dropped (they were never written).
        let mark = self.staged.len();
        let r = value.serialize(&mut *self);
        let left = self.take_mode();
        let r = r.and_then(|()| {
            if left == Mode::Normal {
                Ok(())
            } else {
                Err(unsupported(
                    "payload of a reserved newtype name of the wrong shape",
                ))
            }
        });
        if r.is_err() {
            self.staged.truncate(mark);
        }
        r
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.plain()?;
        self.head(5, 1)?;
        self.serialize_str(variant)?;
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Compound<'a, W>, Error> {
        let remaining = self.container(4, len)?;
        Ok(Compound {
            ser: self,
            remaining,
            tag: None,
            variant: false,
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Compound<'a, W>, Error> {
        if self.mode == Mode::TagTuple {
            self.mode = Mode::Normal;
            if len != 2 {
                return Err(unsupported("a tag must be (u64, content)"));
            }
            return Ok(Compound {
                ser: self,
                remaining: Some(0),
                tag: Some(0),
                variant: false,
            });
        }
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, Error> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, Error> {
        self.plain()?;
        self.head(5, 1)?;
        self.serialize_str(variant)?;
        let mut c = self.serialize_seq(Some(len))?;
        c.variant = true;
        Ok(c)
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Compound<'a, W>, Error> {
        let remaining = self.container(5, len)?;
        Ok(Compound {
            ser: self,
            remaining,
            tag: None,
            variant: false,
        })
    }

    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a, W>, Error> {
        self.serialize_map(Some(len))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, Error> {
        self.plain()?;
        self.head(5, 1)?;
        self.serialize_str(variant)?;
        let mut c = self.serialize_map(Some(len))?;
        c.variant = true;
        Ok(c)
    }

    fn collect_str<T: Display + ?Sized>(self, value: &T) -> Result<(), Error> {
        if self.mode == Mode::ChunkedText {
            // An indefinite-length text string: each piece the Display
            // writes is a chunk, written as it comes.
            self.mode = Mode::Normal;
            struct Chunks<'s, W> {
                ser: &'s mut Serializer<W>,
                err: Option<Error>,
            }
            impl<W: Write> core::fmt::Write for Chunks<'_, W> {
                fn write_str(&mut self, s: &str) -> core::fmt::Result {
                    let r = self
                        .ser
                        .head(3, s.len() as u64)
                        .and_then(|()| self.ser.emit(s.as_bytes()));
                    r.map_err(|e| {
                        self.err = Some(e);
                        core::fmt::Error
                    })
                }
            }
            self.emit(&[0x7f])?;
            let mut c = Chunks {
                ser: &mut *self,
                err: None,
            };
            if core::fmt::write(&mut c, format_args!("{value}")).is_err() {
                return Err(c.err.take().unwrap_or_else(|| {
                    <Error as ser::Error>::custom("a Display implementation failed")
                }));
            }
            return self.emit(&[0xff]);
        }
        // Formatted into memory (its length comes first), up to the limit.
        struct Bounded {
            text: alloc::string::String,
            limit: usize,
            over: bool,
        }
        impl core::fmt::Write for Bounded {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                if s.len() > self.limit - self.text.len() {
                    self.over = true;
                    return Err(core::fmt::Error);
                }
                self.text.push_str(s);
                Ok(())
            }
        }
        let mut b = Bounded {
            text: alloc::string::String::new(),
            limit: self.max_text,
            over: false,
        };
        if core::fmt::write(&mut b, format_args!("{value}")).is_err() {
            if b.over {
                return Err(Error::without_offset(ErrorKind::ItemTooLarge {
                    limit: self.max_text,
                }));
            }
            return Err(<Error as ser::Error>::custom(
                "a Display implementation failed",
            ));
        }
        self.serialize_str(&b.text)
    }
}

impl<W: Write> ser::SerializeSeq for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.item()?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl<W: Write> ser::SerializeTuple for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        if let Some(seen) = self.tag.as_mut() {
            let mark = self.ser.staged.len();
            match *seen {
                0 => self.ser.mode = Mode::TagNumber,
                1 => {}
                _ => return Err(unsupported("a tag must be (u64, content)")),
            }
            *seen += 1;
            let first = *seen == 1;
            let r = value.serialize(&mut *self.ser);
            let left = self.ser.take_mode();
            if first && (r.is_err() || left == Mode::TagNumber) {
                self.ser.staged.truncate(mark);
                r?;
                return Err(unsupported("a tag number must be an unsigned integer"));
            }
            if r.is_err() {
                // The content failed before writing: the tag is dropped.
                let keep = mark.saturating_sub(1);
                if self.ser.staged.len() > keep {
                    self.ser.staged.truncate(keep);
                }
            }
            return r;
        }
        self.item()?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl<W: Write> ser::SerializeTupleStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.item()?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl<W: Write> ser::SerializeTupleVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.item()?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl<W: Write> ser::SerializeMap for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.item()?;
        key.serialize(&mut *self.ser)
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl<W: Write> ser::SerializeStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.item()?;
        ser::Serializer::serialize_str(&mut *self.ser, key)?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl<W: Write> ser::SerializeStructVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.item()?;
        ser::Serializer::serialize_str(&mut *self.ser, key)?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}
