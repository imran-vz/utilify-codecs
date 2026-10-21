//! The serde [`Serializer`]: Rust values to MessagePack (see the crate docs
//! for the data model mapping).

use alloc::vec::Vec;

use serde::ser::{self, Serialize};

use super::{EXT_TOKEN, PAYLOAD_TOKEN, RAW_STR_TOKEN, TIMESTAMP_TOKEN};
use crate::FloatFormat;
use crate::encode::{
    EncodeOptions, Output, Staged, StructRepr, VariantRepr, len32, write_array_header, write_bin,
    write_ext, write_f32_raw, write_f64, write_int, write_map_header, write_str, write_timestamp,
    write_uint,
};
use crate::error::{EncodeError, EncodeErrorKind};
use crate::time::Timestamp;
use crate::value::Value;

macro_rules! capture_int {
    ($($f:ident: $t:ty),*) => {$(
        fn $f(self, v: $t) -> Result<(), EncodeError> {
            // An integer is a whole tuple element, never anything else.
            if self.depth != 1 || self.written || self.n_ints + 1 != self.elems {
                return Err(capture_error());
            }
            self.ints[self.n_ints] = i128::from(v);
            self.n_ints += 1;
            Ok(())
        }
    )*};
}

macro_rules! reject {
    ($($f:ident($($a:ident: $t:ty),*)),*) => {$(
        fn $f(self, $($a: $t),*) -> Result<(), EncodeError> {
            $(let _ = $a;)*
            Err(capture_error())
        }
    )*};
}

/// A serde serializer writing MessagePack to an [`Output`] (any
/// `std::io::Write` with `std`, or a `Vec<u8>`).
///
/// ```
/// use serde::Serialize;
///
/// #[derive(Serialize)]
/// struct Point { x: i32, y: i32 }
///
/// let mut out = Vec::new();
/// Point { x: 1, y: -1 }.serialize(&mut utilify_msgpack::Serializer::new(&mut out)).unwrap();
/// assert_eq!(out, b"\x82\xa1x\x01\xa1y\xff");
/// ```
#[derive(Debug)]
pub struct Serializer<W> {
    out: W,
    opts: EncodeOptions,
    /// Staging budget when `out` is not itself staged (see [`Output`]).
    left: usize,
}

impl<W: Output> Serializer<W> {
    /// A serializer with [`EncodeOptions::SMALLEST`].
    pub fn new(out: W) -> Self {
        Self::with_options(out, EncodeOptions::SMALLEST)
    }

    /// A serializer with `opts`.
    ///
    /// Sequences and maps of unknown length are staged in memory to write
    /// the smallest header; all such buffers together hold at most
    /// [`EncodeOptions::max_message_len`] bytes (beyond it:
    /// [`EncodeErrorKind::MessageTooLong`], before allocating more).
    pub fn with_options(out: W, opts: EncodeOptions) -> Self {
        Serializer {
            out,
            opts,
            left: opts.max_message_len,
        }
    }

    /// The output.
    pub fn get_ref(&self) -> &W {
        &self.out
    }

    /// The output, mutably.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    /// The output.
    pub fn into_inner(self) -> W {
        self.out
    }

    fn variant(&mut self, index: u32, name: &'static str) -> Result<(), EncodeError> {
        match self.opts.variants {
            VariantRepr::Name => write_str(&mut self.out, name.as_bytes()),
            VariantRepr::Index => write_uint(&mut self.out, u64::from(index)),
        }
    }
}

/// Serializes `value` to a new buffer with [`EncodeOptions::SMALLEST`].
///
/// ```
/// let bytes = utilify_msgpack::to_vec(&(1u8, "a", [true])).unwrap();
/// assert_eq!(bytes, b"\x93\x01\xa1a\x91\xc3");
/// ```
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, EncodeError> {
    to_vec_with(value, &EncodeOptions::SMALLEST)
}

/// Serializes `value` to a new buffer with `opts`.
///
/// ```
/// use utilify_msgpack::EncodeOptions;
///
/// #[derive(serde::Serialize)]
/// enum Shape { Circle { r: u8 } }
///
/// let v = Shape::Circle { r: 2 };
/// assert_eq!(utilify_msgpack::to_vec(&v).unwrap(), b"\x81\xa6Circle\x81\xa1r\x02");
/// assert_eq!(utilify_msgpack::to_vec_with(&v, &EncodeOptions::COMPACT).unwrap(), b"\x81\x00\x91\x02");
/// ```
pub fn to_vec_with<T: Serialize + ?Sized>(
    value: &T,
    opts: &EncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    let mut out = Vec::new();
    value.serialize(&mut Serializer::with_options(&mut out, *opts))?;
    Ok(out)
}

/// Serializes `value` to `writer` with [`EncodeOptions::SMALLEST`]. Many
/// small writes: use a `BufWriter` for unbuffered writers.
///
/// Serde streams the value, so an error found part way (a `Serialize`
/// impl failing, invalid UTF-8 or a bad timestamp payload, the staging
/// limit) can leave part of the encoding in `writer`; [`to_vec`] never
/// returns partial output, and [`crate::encode_to_writer`] checks a
/// [`Value`] before writing.
#[cfg(feature = "std")]
pub fn to_writer<W: std::io::Write, T: Serialize + ?Sized>(
    writer: W,
    value: &T,
) -> Result<(), EncodeError> {
    to_writer_with(writer, value, &EncodeOptions::SMALLEST)
}

/// Serializes `value` to `writer` with `opts`.
#[cfg(feature = "std")]
pub fn to_writer_with<W: std::io::Write, T: Serialize + ?Sized>(
    writer: W,
    value: &T,
    opts: &EncodeOptions,
) -> Result<(), EncodeError> {
    value.serialize(&mut Serializer::with_options(writer, *opts))
}

/// Converts `value` to a [`Value`] (through its MessagePack encoding).
///
/// ```
/// use utilify_msgpack::Value;
///
/// let v = utilify_msgpack::to_value(&[(1, "a")]).unwrap();
/// assert_eq!(v, Value::from(vec![Value::from(vec![Value::from(1), Value::from("a")])]));
/// ```
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, EncodeError> {
    // Invalid UTF-8 in a `Value` String survives the trip.
    let bytes = to_vec_with(value, &EncodeOptions::new().allow_invalid_utf8(true))?;
    crate::decode::DecodeOptions::new()
        .allow_invalid_utf8(true)
        .max_depth(usize::MAX)
        .decode(&bytes)
        .map_err(<EncodeError as ser::Error>::custom)
}

impl<'a, W: Output> ser::Serializer for &'a mut Serializer<W> {
    type Ok = ();
    type Error = EncodeError;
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

    fn serialize_bool(self, v: bool) -> Result<(), EncodeError> {
        self.out.write_bytes(&[if v { 0xc3 } else { 0xc2 }])
    }

    fn serialize_i8(self, v: i8) -> Result<(), EncodeError> {
        write_int(&mut self.out, i64::from(v))
    }

    fn serialize_i16(self, v: i16) -> Result<(), EncodeError> {
        write_int(&mut self.out, i64::from(v))
    }

    fn serialize_i32(self, v: i32) -> Result<(), EncodeError> {
        write_int(&mut self.out, i64::from(v))
    }

    fn serialize_i64(self, v: i64) -> Result<(), EncodeError> {
        write_int(&mut self.out, v)
    }

    fn serialize_i128(self, v: i128) -> Result<(), EncodeError> {
        if let Ok(u) = u64::try_from(v) {
            write_uint(&mut self.out, u)
        } else if let Ok(i) = i64::try_from(v) {
            write_int(&mut self.out, i)
        } else {
            Err(EncodeError::new(EncodeErrorKind::IntegerOutOfRange))
        }
    }

    fn serialize_u8(self, v: u8) -> Result<(), EncodeError> {
        write_uint(&mut self.out, u64::from(v))
    }

    fn serialize_u16(self, v: u16) -> Result<(), EncodeError> {
        write_uint(&mut self.out, u64::from(v))
    }

    fn serialize_u32(self, v: u32) -> Result<(), EncodeError> {
        write_uint(&mut self.out, u64::from(v))
    }

    fn serialize_u64(self, v: u64) -> Result<(), EncodeError> {
        write_uint(&mut self.out, v)
    }

    fn serialize_u128(self, v: u128) -> Result<(), EncodeError> {
        match u64::try_from(v) {
            Ok(u) => write_uint(&mut self.out, u),
            Err(_) => Err(EncodeError::new(EncodeErrorKind::IntegerOutOfRange)),
        }
    }

    /// float 32, or float 64 with [`FloatFormat::Float64`].
    fn serialize_f32(self, v: f32) -> Result<(), EncodeError> {
        match self.opts.float {
            FloatFormat::Float64 => write_f64(&mut self.out, f64::from(v), FloatFormat::Float64),
            _ => write_f32_raw(&mut self.out, v),
        }
    }

    /// The smallest exact float format (see [`FloatFormat`]).
    fn serialize_f64(self, v: f64) -> Result<(), EncodeError> {
        write_f64(&mut self.out, v, self.opts.float)
    }

    fn serialize_char(self, v: char) -> Result<(), EncodeError> {
        let mut buf = [0u8; 4];
        write_str(&mut self.out, v.encode_utf8(&mut buf).as_bytes())
    }

    fn serialize_str(self, v: &str) -> Result<(), EncodeError> {
        write_str(&mut self.out, v.as_bytes())
    }

    /// Formats `value` twice, once to measure (nothing stored, stopping at
    /// the staging budget or the str limit) and once straight to the
    /// output: no temporary `String`. `Display` must print the same text
    /// both times; a 64-bit hash of both passes detects (with high
    /// probability, not certainty) one that does not.
    fn collect_str<T: core::fmt::Display + ?Sized>(self, value: &T) -> Result<(), EncodeError> {
        use core::fmt::Write;
        struct Measure {
            len: usize,
            cap: usize,
            hash: u64,
        }
        impl Write for Measure {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                self.hash = crate::encode::fnv1a(self.hash, s.as_bytes());
                self.len = self.len.saturating_add(s.len());
                if self.len > self.cap {
                    Err(core::fmt::Error)
                } else {
                    Ok(())
                }
            }
        }
        struct Stream<'o, W> {
            out: &'o mut W,
            left: usize,
            hash: u64,
            err: Option<EncodeError>,
        }
        impl<W: Output> Write for Stream<'_, W> {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                self.hash = crate::encode::fnv1a(self.hash, s.as_bytes());
                if s.len() > self.left {
                    self.err = Some(changed_text());
                    return Err(core::fmt::Error);
                }
                self.left -= s.len();
                self.out.write_bytes(s.as_bytes()).map_err(|e| {
                    self.err = Some(e);
                    core::fmt::Error
                })
            }
        }
        let staged = self.out.staging_left();
        let cap = staged.unwrap_or(usize::MAX).min(u32::MAX as usize);
        let mut m = Measure {
            len: 0,
            cap,
            hash: crate::encode::FNV_OFFSET,
        };
        if write!(m, "{value}").is_err() {
            return Err(if m.len > cap && staged.is_some_and(|s| m.len > s) {
                EncodeError::new(EncodeErrorKind::MessageTooLong {
                    limit: self.opts.max_message_len,
                })
            } else if m.len > cap {
                EncodeError::too_long("string", m.len)
            } else {
                <EncodeError as ser::Error>::custom("a Display implementation returned an error")
            });
        }
        crate::encode::write_str_header(&mut self.out, len32("string", m.len)?)?;
        let mut s = Stream {
            out: &mut self.out,
            left: m.len,
            hash: crate::encode::FNV_OFFSET,
            err: None,
        };
        if write!(s, "{value}").is_err() {
            return Err(s.err.unwrap_or_else(changed_text));
        }
        // Same length and (with high probability) the same text: a
        // non-repeatable `Display` is detected, not prevented.
        if s.left != 0 || s.hash != m.hash {
            return Err(changed_text());
        }
        Ok(())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), EncodeError> {
        write_bin(&mut self.out, v)
    }

    fn serialize_none(self) -> Result<(), EncodeError> {
        self.out.write_bytes(&[0xc0])
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), EncodeError> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), EncodeError> {
        self.out.write_bytes(&[0xc0])
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), EncodeError> {
        self.out.write_bytes(&[0xc0])
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<(), EncodeError> {
        self.variant(index, variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), EncodeError> {
        match name {
            EXT_TOKEN => Capture::run(self, Mode::Ext, value),
            TIMESTAMP_TOKEN => Capture::run(self, Mode::Timestamp, value),
            RAW_STR_TOKEN => Capture::run(self, Mode::RawStr, value),
            _ => value.serialize(self),
        }
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), EncodeError> {
        write_map_header(&mut self.out, 1)?;
        self.variant(index, variant)?;
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Compound<'a, W>, EncodeError> {
        match len {
            Some(n) => {
                write_array_header(&mut self.out, len32("array", n)?)?;
                Ok(Compound::direct(self, false))
            }
            None => Ok(Compound::buffered(self, false)),
        }
    }

    fn serialize_tuple(self, len: usize) -> Result<Compound<'a, W>, EncodeError> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, EncodeError> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, EncodeError> {
        write_map_header(&mut self.out, 1)?;
        self.variant(index, variant)?;
        self.serialize_seq(Some(len))
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Compound<'a, W>, EncodeError> {
        match len {
            Some(n) => {
                write_map_header(&mut self.out, len32("map", n)?)?;
                Ok(Compound::direct(self, false))
            }
            None => Ok(Compound::buffered(self, true)),
        }
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, EncodeError> {
        let n = len32("map", len)?;
        match self.opts.structs {
            StructRepr::Array => {
                write_array_header(&mut self.out, n)?;
                Ok(Compound::direct(self, true))
            }
            _ => {
                write_map_header(&mut self.out, n)?;
                Ok(Compound::direct(self, false))
            }
        }
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a, W>, EncodeError> {
        write_map_header(&mut self.out, 1)?;
        self.variant(index, variant)?;
        self.serialize_struct(variant, len)
    }
}

/// The serializer state of an array, map or struct in progress (the
/// `Serialize*` types of [`Serializer`]).
#[derive(Debug)]
pub struct Compound<'a, W> {
    ser: &'a mut Serializer<W>,
    /// Structs written as arrays (field names dropped).
    array_struct: bool,
    /// Unknown length: items go to a staging buffer, then the header and
    /// the buffer are written (`is_map`, item count, serializer).
    buffer: Option<(bool, usize, Serializer<Staged>)>,
}

impl<'a, W: Output> Compound<'a, W> {
    fn direct(ser: &'a mut Serializer<W>, array_struct: bool) -> Self {
        Compound {
            ser,
            array_struct,
            buffer: None,
        }
    }

    fn buffered(ser: &'a mut Serializer<W>, is_map: bool) -> Self {
        let opts = ser.opts;
        // Every staging buffer draws on one budget: what the enclosing
        // buffer (or the top level) has left.
        let left = ser.out.staging_left().unwrap_or(ser.left);
        let staged = Staged::new(left, opts.max_message_len);
        Compound {
            ser,
            array_struct: false,
            buffer: Some((is_map, 0, Serializer::with_options(staged, opts))),
        }
    }

    fn item<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        match &mut self.buffer {
            Some((_, count, buf)) => {
                *count += 1;
                value.serialize(buf)
            }
            None => value.serialize(&mut *self.ser),
        }
    }

    fn finish(self) -> Result<(), EncodeError> {
        if let Some((is_map, count, buf)) = self.buffer {
            // The staged bytes, already charged, move to the enclosing
            // output; the budget left is what the child left.
            self.ser.out.adopt_staging(buf.out.left);
            if is_map {
                write_map_header(&mut self.ser.out, len32("map", count / 2)?)?;
            } else {
                write_array_header(&mut self.ser.out, len32("array", count)?)?;
            }
            self.ser.out.append_staged(&buf.out.bytes)?;
        }
        Ok(())
    }
}

impl<W: Output> ser::SerializeSeq for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        self.item(value)
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeTuple for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        self.item(value)
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeTupleStruct for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        self.item(value)
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeTupleVariant for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        self.item(value)
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeMap for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), EncodeError> {
        self.item(key)
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        self.item(value)
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeStruct for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), EncodeError> {
        if !self.array_struct {
            write_str(&mut self.ser.out, key.as_bytes())?;
        }
        value.serialize(&mut *self.ser)
    }

    fn skip_field(&mut self, _key: &'static str) -> Result<(), EncodeError> {
        if self.array_struct {
            return Err(EncodeError::new(EncodeErrorKind::SkippedFieldInArray));
        }
        Ok(())
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeStructVariant for Compound<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), EncodeError> {
        ser::SerializeStruct::serialize_field(self, key, value)
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), EncodeError> {
        ser::SerializeStruct::skip_field(self, key)
    }

    fn end(self) -> Result<(), EncodeError> {
        self.finish()
    }
}

fn changed_text() -> EncodeError {
    <EncodeError as ser::Error>::custom(
        "a Display implementation printed different text when called again",
    )
}

/// Receives an `ExtensionType` payload, which must be exactly one sequence
/// of known length of `u8`s (how `Ext<T>` serializes it), into the
/// capture's staging buffer: the length is checked against the staging
/// budget (and 12 bytes for a checked timestamp) before anything is kept.
struct PayloadSink<'b> {
    out: &'b mut Vec<u8>,
    budget: usize,
    limit: usize,
    timestamp: bool,
    len: Option<usize>,
    ended: bool,
}

impl ser::Serializer for &mut PayloadSink<'_> {
    type Ok = ();
    type Error = EncodeError;
    type SerializeSeq = Self;
    type SerializeTuple = ser::Impossible<(), EncodeError>;
    type SerializeTupleStruct = ser::Impossible<(), EncodeError>;
    type SerializeTupleVariant = ser::Impossible<(), EncodeError>;
    type SerializeMap = ser::Impossible<(), EncodeError>;
    type SerializeStruct = ser::Impossible<(), EncodeError>;
    type SerializeStructVariant = ser::Impossible<(), EncodeError>;

    reject!(
        serialize_bool(v: bool),
        serialize_f32(v: f32),
        serialize_f64(v: f64),
        serialize_char(v: char),
        serialize_str(v: &str),
        serialize_none(),
        serialize_unit(),
        serialize_unit_struct(n: &'static str),
        serialize_unit_variant(n: &'static str, i: u32, v: &'static str),
        serialize_i8(v: i8),
        serialize_i16(v: i16),
        serialize_i32(v: i32),
        serialize_i64(v: i64),
        serialize_u16(v: u16),
        serialize_u32(v: u32),
        serialize_u64(v: u64),
        serialize_i128(v: i128),
        serialize_u128(v: u128),
        serialize_bytes(v: &[u8])
    );

    fn serialize_u8(self, b: u8) -> Result<(), EncodeError> {
        match self.len {
            Some(len) if !self.ended && self.out.len() < len => {
                self.out.push(b);
                Ok(())
            }
            _ => Err(capture_error()),
        }
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    /// Exactly one sequence of known length, checked before anything is
    /// staged.
    fn serialize_seq(self, len: Option<usize>) -> Result<Self, EncodeError> {
        let (Some(len), None) = (len, self.len) else {
            return Err(capture_error());
        };
        if self.timestamp && len > 12 {
            return Err(EncodeError::new(EncodeErrorKind::InvalidTimestamp));
        }
        len32("extension", len)?;
        if len > self.budget {
            return Err(EncodeError::new(EncodeErrorKind::MessageTooLong {
                limit: self.limit,
            }));
        }
        self.len = Some(len);
        Ok(self)
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, EncodeError> {
        Err(capture_error())
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, EncodeError> {
        Err(capture_error())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, EncodeError> {
        Err(capture_error())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, EncodeError> {
        Err(capture_error())
    }

    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, EncodeError> {
        Err(capture_error())
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, EncodeError> {
        Err(capture_error())
    }
}

impl ser::SerializeSeq for &mut PayloadSink<'_> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), EncodeError> {
        if self.ended || Some(self.out.len()) != self.len {
            return Err(capture_error());
        }
        self.ended = true;
        Ok(())
    }
}

fn capture_error() -> EncodeError {
    <EncodeError as ser::Error>::custom("invalid payload for a reserved utilify_msgpack newtype")
}

/// What a reserved newtype carries.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// `(type: i8, data: bytes)`, written as an extension.
    Ext,
    /// `(seconds: i64, nanoseconds: u32)`, written as a timestamp.
    Timestamp,
    /// `bytes`, written as a str (invalid UTF-8 only if allowed).
    RawStr,
}

/// Reads the payload of a reserved newtype completely, staging its bytes
/// (within the staging budget), and writes it only once the payload has
/// finished with its exact shape: on any error the output is unchanged.
///
/// Shapes are exact: an extension or timestamp is a 2-tuple (not a
/// sequence or tuple struct, nothing nested in it), a raw string is bare
/// bytes. Declared lengths other than 2, tuple structs, sequences and
/// nested values are rejected before a byte is written. A `Serialize` impl
/// that declares 2 elements and then sends a third (breaking serde's
/// contract) is caught only after the extension has been written.
struct Capture<'a, W> {
    ser: &'a mut Serializer<W>,
    mode: Mode,
    ints: [i128; 2],
    n_ints: usize,
    written: bool,
    /// The staged bytes of an extension or raw string.
    staged: Vec<u8>,
    /// Bytes that may be staged.
    budget: usize,
    /// 0 outside the tuple, 1 inside it, 2 once it ended.
    depth: u8,
    /// Tuple elements started.
    elems: usize,
}

impl<'a, W: Output> Capture<'a, W> {
    fn run<T: Serialize + ?Sized>(
        ser: &'a mut Serializer<W>,
        mode: Mode,
        value: &T,
    ) -> Result<(), EncodeError> {
        let budget = ser.out.staging_left().unwrap_or(ser.left);
        let mut c = Capture {
            ser,
            mode,
            ints: [0; 2],
            n_ints: 0,
            written: false,
            staged: Vec::new(),
            budget,
            depth: 0,
            elems: 0,
        };
        value.serialize(&mut c)?;
        // The payload finished with its exact shape: check, then write.
        let opts = c.ser.opts;
        match (c.mode, c.n_ints, c.written, c.depth) {
            (Mode::Timestamp, 2, false, 2) => {
                let t = i64::try_from(c.ints[0])
                    .ok()
                    .zip(u32::try_from(c.ints[1]).ok())
                    .and_then(|(s, n)| Timestamp::new(s, n))
                    .ok_or_else(capture_error)?;
                write_timestamp(&mut c.ser.out, t)
            }
            (Mode::Ext, 1, true, 2) => {
                let t = i8::try_from(c.ints[0]).map_err(|_| capture_error())?;
                opts.check_ext(t, &c.staged)?;
                write_ext(&mut c.ser.out, t, &c.staged)
            }
            // Checked before it was staged.
            (Mode::RawStr, 0, true, 0) => write_str(&mut c.ser.out, &c.staged),
            _ => Err(capture_error()),
        }
    }
}

impl<W: Output> ser::Serializer for &mut Capture<'_, W> {
    type Ok = ();
    type Error = EncodeError;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = ser::Impossible<(), EncodeError>;
    type SerializeMap = ser::Impossible<(), EncodeError>;
    type SerializeStruct = ser::Impossible<(), EncodeError>;
    type SerializeStructVariant = ser::Impossible<(), EncodeError>;

    capture_int!(serialize_i8: i8, serialize_i16: i16, serialize_i32: i32, serialize_i64: i64,
        serialize_u8: u8, serialize_u16: u16, serialize_u32: u32, serialize_u64: u64);
    reject!(
        serialize_bool(v: bool),
        serialize_f32(v: f32),
        serialize_f64(v: f64),
        serialize_char(v: char),
        serialize_str(v: &str),
        serialize_none(),
        serialize_unit(),
        serialize_unit_struct(n: &'static str),
        serialize_unit_variant(n: &'static str, i: u32, v: &'static str),
        serialize_i128(v: i128),
        serialize_u128(v: u128)
    );

    /// The data of an extension (second tuple element) or a raw string:
    /// staged within the budget, written once the payload is complete.
    fn serialize_bytes(self, v: &[u8]) -> Result<(), EncodeError> {
        if self.written {
            return Err(capture_error());
        }
        match (self.mode, self.n_ints, self.depth, self.elems) {
            (Mode::Ext, 1, 1, 2) | (Mode::RawStr, 0, 0, 0) => {}
            _ => return Err(capture_error()),
        }
        len32(
            if self.mode == Mode::Ext {
                "extension"
            } else {
                "string"
            },
            v.len(),
        )?;
        if v.len() > self.budget {
            return Err(EncodeError::new(EncodeErrorKind::MessageTooLong {
                limit: self.ser.opts.max_message_len,
            }));
        }
        // Checked on the borrowed bytes, before anything is copied.
        let opts = self.ser.opts;
        if self.mode == Mode::Ext {
            let t = i8::try_from(self.ints[0]).map_err(|_| capture_error())?;
            opts.check_ext(t, v)?;
        } else {
            opts.check_str(v)?;
        }
        self.staged.extend_from_slice(v);
        self.written = true;
        Ok(())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        v: &T,
    ) -> Result<(), EncodeError> {
        // No wrappers inside a reserved payload, except the marker of an
        // `ExtensionType` payload in the data position.
        if name != PAYLOAD_TOKEN
            || self.written
            || self.mode != Mode::Ext
            || self.n_ints != 1
            || self.depth != 1
            || self.elems != 2
        {
            return Err(capture_error());
        }
        let type_id = i8::try_from(self.ints[0]).map_err(|_| capture_error())?;
        let mut sink = PayloadSink {
            out: &mut self.staged,
            budget: self.budget,
            limit: self.ser.opts.max_message_len,
            timestamp: type_id == -1 && self.ser.opts.timestamps,
            len: None,
            ended: false,
        };
        v.serialize(&mut sink)?;
        if !sink.ended {
            return Err(capture_error());
        }
        self.written = true;
        Ok(())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self, EncodeError> {
        Err(capture_error())
    }

    /// The one 2-tuple of an extension or timestamp, at the top.
    fn serialize_tuple(self, len: usize) -> Result<Self, EncodeError> {
        if self.depth != 0 || len != 2 || matches!(self.mode, Mode::RawStr) {
            return Err(capture_error());
        }
        self.depth = 1;
        Ok(self)
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Self, EncodeError> {
        Err(capture_error())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, EncodeError> {
        Err(capture_error())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, EncodeError> {
        Err(capture_error())
    }

    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, EncodeError> {
        Err(capture_error())
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, EncodeError> {
        Err(capture_error())
    }
}

impl<W: Output> ser::SerializeSeq for &mut Capture<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, _: &T) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    fn end(self) -> Result<(), EncodeError> {
        Err(capture_error())
    }
}

impl<W: Output> ser::SerializeTuple for &mut Capture<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), EncodeError> {
        if self.depth != 1 || self.elems >= 2 {
            return Err(capture_error());
        }
        self.elems += 1;
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), EncodeError> {
        if self.depth != 1 || self.elems != 2 {
            return Err(capture_error());
        }
        self.depth = 2;
        Ok(())
    }
}

impl<W: Output> ser::SerializeTupleStruct for &mut Capture<'_, W> {
    type Ok = ();
    type Error = EncodeError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, _: &T) -> Result<(), EncodeError> {
        Err(capture_error())
    }

    fn end(self) -> Result<(), EncodeError> {
        Err(capture_error())
    }
}

/// Serializes into memory, at most `opts.max_message_len` bytes in all.
#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
pub(crate) fn serialize_limited<T: serde::Serialize + ?Sized>(
    value: &T,
    opts: &EncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    let mut ser = crate::Serializer::with_options(
        crate::encode::Staged::new(opts.max_message_len, opts.max_message_len),
        *opts,
    );
    value.serialize(&mut ser)?;
    Ok(ser.into_inner().bytes)
}
