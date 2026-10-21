//! The serde data format (serialization only), built on [`Emitter`].
//!
//! See the crate documentation for how the serde data model maps to YAML.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use serde::ser::{self, Serialize};

use crate::emitter::Emitter;
use crate::error::{Error, ErrorKind, Result};
use crate::event::{Collection, Event, Scalar, ScalarValue, Tag};
use crate::options::{BytesFormat, EnumFormat, Options};

/// A serde [`Serializer`](serde::Serializer) writing YAML to a
/// [`core::fmt::Write`] sink.
///
/// Every value serialized with the same `Serializer` is one document of a
/// stream; call [`finish`](Serializer::finish) at the end.
///
/// ```
/// use serde::Serialize;
/// use utilify_yaml_emit::Serializer;
///
/// let mut ser = Serializer::new(String::new());
/// "first".serialize(&mut ser)?;
/// [1, 2].serialize(&mut ser)?;
/// assert_eq!(ser.finish()?, "first\n---\n- 1\n- 2\n");
/// # Ok::<(), utilify_yaml_emit::Error>(())
/// ```
#[derive(Debug)]
pub struct Serializer<W> {
    emitter: Emitter<W>,
    /// A local tag for the next node (`EnumFormat::Tag`).
    pending_tag: Option<&'static str>,
    /// Nested `serialize` calls in progress.
    depth: usize,
}

impl<W: fmt::Write> Serializer<W> {
    /// A serializer with the default options.
    pub fn new(writer: W) -> Serializer<W> {
        Serializer::with_options(writer, Options::YAML_1_2)
    }

    /// A serializer with the given options.
    pub fn with_options(writer: W, options: Options) -> Serializer<W> {
        Serializer::from_emitter(Emitter::with_options(writer, options))
    }

    /// A serializer writing to an existing emitter (for example one that
    /// is in the middle of a document: the value becomes the next node).
    pub fn from_emitter(emitter: Emitter<W>) -> Serializer<W> {
        Serializer {
            emitter,
            pending_tag: None,
            depth: 0,
        }
    }

    /// Ends the stream (see [`Emitter::finish`]) and returns the sink.
    pub fn finish(self) -> Result<W> {
        self.emitter.finish()
    }

    /// The emitter.
    pub fn emitter(&mut self) -> &mut Emitter<W> {
        &mut self.emitter
    }

    /// The emitter, without finishing the stream.
    pub fn into_emitter(self) -> Emitter<W> {
        self.emitter
    }

    /// Serializes a nested value, one recursion level deeper.
    fn nested<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        let limit = self.emitter.options().recursion_limit;
        if self.depth >= limit {
            return Err(Error::new(ErrorKind::RecursionLimitExceeded { limit }));
        }
        self.depth += 1;
        let r = value.serialize(&mut *self);
        self.depth -= 1;
        r
    }

    fn tag(&mut self) -> Option<Tag<'static>> {
        self.pending_tag.take().map(Tag::Local)
    }

    fn scalar(&mut self, value: ScalarValue<'_>) -> Result<()> {
        let mut s = Scalar::new(value);
        s.tag = self.tag();
        self.emitter.emit(Event::Scalar(s))
    }

    fn start(&mut self, seq: bool) -> Result<()> {
        let mut c = Collection::new();
        c.tag = self.tag();
        self.emitter.emit(if seq {
            Event::SequenceStart(c)
        } else {
            Event::MappingStart(c)
        })
    }

    fn end(&mut self, seq: bool) -> Result<()> {
        self.emitter.emit(if seq {
            Event::SequenceEnd
        } else {
            Event::MappingEnd
        })
    }

    /// Starts an enum variant's content. Returns whether a one-entry
    /// mapping was opened (to be closed after the content).
    fn variant(&mut self, variant: &'static str) -> Result<bool> {
        if self.emitter.options().enums == EnumFormat::Tag && self.pending_tag.is_none() {
            self.pending_tag = Some(variant);
            return Ok(false);
        }
        self.start(false)?;
        self.scalar(ScalarValue::Str(variant))?;
        Ok(true)
    }
}

#[cfg(feature = "std")]
impl<W: std::io::Write> Serializer<crate::IoWriter<W>> {
    /// A serializer writing to a [`std::io::Write`] sink (see
    /// [`Emitter::from_io`]).
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn from_io(writer: W, options: Options) -> Serializer<crate::IoWriter<W>> {
        Serializer::from_emitter(Emitter::from_io(writer, options))
    }
}

/// Standard base64 (RFC 4648 §4) with padding.
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl<'a, W: fmt::Write> ser::Serializer for &'a mut Serializer<W> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, W>;
    type SerializeTuple = Compound<'a, W>;
    type SerializeTupleStruct = Compound<'a, W>;
    type SerializeTupleVariant = Compound<'a, W>;
    type SerializeMap = Compound<'a, W>;
    type SerializeStruct = Compound<'a, W>;
    type SerializeStructVariant = Compound<'a, W>;

    fn serialize_bool(self, v: bool) -> Result<()> {
        self.scalar(ScalarValue::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> Result<()> {
        self.scalar(ScalarValue::Int(v.into()))
    }
    fn serialize_i16(self, v: i16) -> Result<()> {
        self.scalar(ScalarValue::Int(v.into()))
    }
    fn serialize_i32(self, v: i32) -> Result<()> {
        self.scalar(ScalarValue::Int(v.into()))
    }
    fn serialize_i64(self, v: i64) -> Result<()> {
        self.scalar(ScalarValue::Int(v.into()))
    }
    fn serialize_i128(self, v: i128) -> Result<()> {
        self.scalar(ScalarValue::Int(v))
    }
    fn serialize_u8(self, v: u8) -> Result<()> {
        self.scalar(ScalarValue::UInt(v.into()))
    }
    fn serialize_u16(self, v: u16) -> Result<()> {
        self.scalar(ScalarValue::UInt(v.into()))
    }
    fn serialize_u32(self, v: u32) -> Result<()> {
        self.scalar(ScalarValue::UInt(v.into()))
    }
    fn serialize_u64(self, v: u64) -> Result<()> {
        self.scalar(ScalarValue::UInt(v.into()))
    }
    fn serialize_u128(self, v: u128) -> Result<()> {
        self.scalar(ScalarValue::UInt(v))
    }
    fn serialize_f32(self, v: f32) -> Result<()> {
        self.scalar(ScalarValue::Float32(v))
    }
    fn serialize_f64(self, v: f64) -> Result<()> {
        self.scalar(ScalarValue::Float(v))
    }
    fn serialize_char(self, v: char) -> Result<()> {
        let mut b = [0u8; 4];
        self.scalar(ScalarValue::Str(v.encode_utf8(&mut b)))
    }
    fn serialize_str(self, v: &str) -> Result<()> {
        self.scalar(ScalarValue::Str(v))
    }
    /// Formats `value` into a buffer that stops at
    /// [`Options::max_event_len`], so a huge `Display` value fails with
    /// [`ErrorKind::EventTooLarge`] instead of being collected whole.
    fn collect_str<T: ?Sized + fmt::Display>(self, value: &T) -> Result<()> {
        struct Bounded {
            text: String,
            limit: usize,
            over: bool,
        }
        impl fmt::Write for Bounded {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                if self.text.len().saturating_add(s.len()) > self.limit {
                    self.over = true;
                    return Err(fmt::Error);
                }
                self.text.push_str(s);
                Ok(())
            }
        }
        let limit = self.emitter.options().max_event_len;
        let mut b = Bounded {
            text: String::new(),
            limit,
            over: false,
        };
        let r = fmt::Write::write_fmt(&mut b, format_args!("{value}"));
        if b.over {
            return Err(Error::new(ErrorKind::EventTooLarge { limit }));
        }
        if r.is_err() {
            return Err(<Error as ser::Error>::custom(
                "a Display implementation returned an error",
            ));
        }
        self.scalar(ScalarValue::Str(&b.text))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        // A node has one tag: under a pending variant tag, bytes stay a
        // sequence.
        if self.emitter.options().bytes == BytesFormat::Binary && self.pending_tag.is_none() {
            // Check the encoded size before encoding.
            let encoded = v.len().div_ceil(3).saturating_mul(4);
            self.emitter
                .check_event_len(encoded, None, Some(Tag::Yaml("binary")))?;
            let text = base64(v);
            let s = Scalar::new(ScalarValue::Str(&text)).tag(Tag::Yaml("binary"));
            return self.emitter.emit(Event::Scalar(s));
        }
        self.start(true)?;
        for &b in v {
            self.scalar(ScalarValue::UInt(b.into()))?;
        }
        self.end(true)
    }
    fn serialize_none(self) -> Result<()> {
        self.scalar(ScalarValue::Null)
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<()> {
        self.nested(value)
    }
    fn serialize_unit(self) -> Result<()> {
        self.scalar(ScalarValue::Null)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.scalar(ScalarValue::Null)
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<()> {
        self.scalar(ScalarValue::Str(variant))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<()> {
        self.nested(value)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        let wrapped = self.variant(variant)?;
        self.nested(value)?;
        if wrapped {
            self.end(false)?;
        }
        Ok(())
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Compound<'a, W>> {
        self.start(true)?;
        Ok(Compound::new(self, true, false))
    }
    fn serialize_tuple(self, len: usize) -> Result<Compound<'a, W>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a, W>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, W>> {
        let wrapped = self.variant(variant)?;
        self.start(true)?;
        Ok(Compound::new(self, true, wrapped))
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Compound<'a, W>> {
        self.start(false)?;
        Ok(Compound::new(self, false, false))
    }
    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<Compound<'a, W>> {
        self.serialize_map(None)
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, W>> {
        let wrapped = self.variant(variant)?;
        self.start(false)?;
        Ok(Compound::new(self, false, wrapped))
    }
}

/// The state of a sequence or mapping being serialized (the `Serialize*`
/// helper types of [`Serializer`]).
#[derive(Debug)]
pub struct Compound<'a, W> {
    ser: &'a mut Serializer<W>,
    seq: bool,
    /// Close the one-entry mapping of an enum variant too.
    wrapped: bool,
}

impl<'a, W: fmt::Write> Compound<'a, W> {
    fn new(ser: &'a mut Serializer<W>, seq: bool, wrapped: bool) -> Compound<'a, W> {
        Compound { ser, seq, wrapped }
    }

    fn field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<()> {
        self.ser.scalar(ScalarValue::Str(key))?;
        self.ser.nested(value)
    }

    fn close(self) -> Result<()> {
        self.ser.end(self.seq)?;
        if self.wrapped {
            self.ser.end(false)?;
        }
        Ok(())
    }
}

impl<W: fmt::Write> ser::SerializeSeq for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.ser.nested(value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

impl<W: fmt::Write> ser::SerializeTuple for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.ser.nested(value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

impl<W: fmt::Write> ser::SerializeTupleStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.ser.nested(value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

impl<W: fmt::Write> ser::SerializeTupleVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.ser.nested(value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

impl<W: fmt::Write> ser::SerializeMap for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<()> {
        self.ser.nested(key)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.ser.nested(value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

impl<W: fmt::Write> ser::SerializeStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

impl<W: fmt::Write> ser::SerializeStructVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<()> {
        self.close()
    }
}

/// Writes `value` as a YAML document with the default options
/// ([`Options::YAML_1_2`]). The result ends with a line break.
///
/// ```
/// use std::collections::BTreeMap;
///
/// let mut m = BTreeMap::new();
/// m.insert("on", vec![Some(1.5), None]);
/// assert_eq!(utilify_yaml_emit::to_string(&m)?, "on:\n  - 1.5\n  - null\n");
/// # Ok::<(), utilify_yaml_emit::Error>(())
/// ```
pub fn to_string<T: ?Sized + Serialize>(value: &T) -> Result<String> {
    to_string_with(value, &Options::YAML_1_2)
}

/// Writes `value` as a YAML document with the given options.
pub fn to_string_with<T: ?Sized + Serialize>(value: &T, options: &Options) -> Result<String> {
    let mut out = String::new();
    to_string_into(&mut out, value, options)?;
    Ok(out)
}

/// Appends `value` as a YAML document to `out`. On error `out` is left as
/// it was.
pub fn to_string_into<T: ?Sized + Serialize>(
    out: &mut String,
    value: &T,
    options: &Options,
) -> Result<()> {
    let start = out.len();
    let r = to_fmt_with(&mut *out, value, options);
    if r.is_err() {
        out.truncate(start);
    }
    r
}

/// Writes `value` as a YAML document to a [`core::fmt::Write`] sink. On
/// error, part of the document may have been written.
pub fn to_fmt<W: fmt::Write, T: ?Sized + Serialize>(writer: W, value: &T) -> Result<()> {
    to_fmt_with(writer, value, &Options::YAML_1_2)
}

/// Like [`to_fmt`], with the given options.
pub fn to_fmt_with<W: fmt::Write, T: ?Sized + Serialize>(
    writer: W,
    value: &T,
    options: &Options,
) -> Result<()> {
    let mut ser = Serializer::with_options(writer, *options);
    value.serialize(&mut ser)?;
    ser.finish().map(drop)
}

/// Writes `value` as a YAML document to a [`std::io::Write`] sink
/// (unbuffered: wrap files and sockets in a `BufWriter`). On error, part
/// of the document may have been written.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn to_writer<W: std::io::Write, T: ?Sized + Serialize>(writer: W, value: &T) -> Result<()> {
    to_writer_with(writer, value, &Options::YAML_1_2)
}

/// Like [`to_writer`], with the given options.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn to_writer_with<W: std::io::Write, T: ?Sized + Serialize>(
    writer: W,
    value: &T,
    options: &Options,
) -> Result<()> {
    let mut ser = Serializer::from_io(writer, *options);
    value.serialize(&mut ser)?;
    ser.finish().map(drop)
}

/// Writes `value` as a YAML document into bytes (UTF-8).
pub fn to_vec<T: ?Sized + Serialize>(value: &T) -> Result<Vec<u8>> {
    to_vec_with(value, &Options::YAML_1_2)
}

/// Like [`to_vec`], with the given options.
pub fn to_vec_with<T: ?Sized + Serialize>(value: &T, options: &Options) -> Result<Vec<u8>> {
    to_string_with(value, options).map(String::into_bytes)
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_rfc4648_vectors() {
        // RFC 4648 §10.
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want);
        }
    }
}
