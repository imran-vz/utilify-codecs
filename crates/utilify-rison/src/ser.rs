//! serde serialisation: a streaming [`Serializer`] over `core::fmt::Write`,
//! and [`to_value`], which the sorted-key entry points go through.
//!
//! Mapping (the same as [`to_value`] and the deserialiser's): unit, `None`
//! and unit structs are `!n`; `Some(x)` and newtype structs are `x`;
//! floats are written as JavaScript writes them (minus `e+`), NaN and
//! ±Infinity fail with [`ErrorKind::NonFiniteNumber`]; chars and strings
//! are ids or quoted strings; bytes are arrays of numbers; sequences and
//! tuples are arrays; maps and structs are objects; a unit variant is its
//! name, any other variant a one-member object `(Variant:content)`.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::{self, Write};

use serde::ser::{self, Impossible, Serialize};

use crate::number::{write_f32, write_f64};
use crate::{Array, EncodeOptions, Error, ErrorKind, Form, Map, Number, Result, Value};

// ---------------------------------------------------------------------------
// Entry points.

/// Serialises `value` as Rison, keys sorted (as the specification asks).
///
/// ```
/// #[derive(serde::Serialize)]
/// struct Query<'a> { q: &'a str, start: u32, tags: Vec<&'a str> }
///
/// let q = Query { q: "a b", start: 10, tags: vec!["x", "-1"] };
/// assert_eq!(utilify_rison::to_string(&q)?, "(q:'a b',start:10,tags:!(x,'-1'))");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    to_string_with(value, &EncodeOptions::SPEC)
}

/// Serialises `value` with the given options (form, key sorting, URI
/// encoding, recursion limit).
///
/// With `sort_keys` (the default) the value is first converted with
/// [`to_value`], then encoded; without it, output streams in the order
/// `Serialize` produces.
pub fn to_string_with<T: Serialize + ?Sized>(value: &T, opts: &EncodeOptions) -> Result<String> {
    let mut out = String::new();
    to_fmt_writer_with(&mut out, value, opts)?;
    Ok(out)
}

/// Serialises a map or struct as O-Rison (its members without the outer
/// `()`).
///
/// ```
/// #[derive(serde::Serialize)]
/// struct Page { q: String, start: u32 }
///
/// let p = Page { q: "*".into(), start: 10 };
/// assert_eq!(utilify_rison::to_string_object(&p)?, "q:'*',start:10");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn to_string_object<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    to_string_with(value, &EncodeOptions::SPEC.form(Form::ORison))
}

/// Serialises a sequence or tuple as A-Rison (its elements without the
/// outer `!()`).
///
/// ```
/// assert_eq!(utilify_rison::to_string_array(&["a", "b c"])?, "a,'b c'");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn to_string_array<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    to_string_with(value, &EncodeOptions::SPEC.form(Form::ARison))
}

/// Serialises `value` as Rison bytes (UTF-8), keys sorted.
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    to_string(value).map(String::into_bytes)
}

/// Serialises `value` as Rison into a `core::fmt::Write`, keys sorted.
pub fn to_fmt_writer<W: Write + ?Sized, T: Serialize + ?Sized>(
    writer: &mut W,
    value: &T,
) -> Result<()> {
    to_fmt_writer_with(writer, value, &EncodeOptions::SPEC)
}

fn to_fmt_writer_with<W: Write + ?Sized, T: Serialize + ?Sized>(
    writer: &mut W,
    value: &T,
    opts: &EncodeOptions,
) -> Result<()> {
    if opts.sort_keys {
        let v = to_value_limited(value, opts.serde_depth())?;
        opts.encode_fmt(&v, writer)
    } else {
        let mut ser = Serializer::with_options(writer, opts);
        value.serialize(&mut ser)
    }
}

/// Serialises `value` as Rison into a `std::io::Write`, keys sorted.
///
/// ```
/// let mut out = Vec::new();
/// utilify_rison::to_writer(&mut out, &(1, "two"))?;
/// assert_eq!(out, b"!(1,two)");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "std")]
pub fn to_writer<W: std::io::Write, T: Serialize + ?Sized>(writer: W, value: &T) -> Result<()> {
    to_writer_with(writer, value, &EncodeOptions::SPEC)
}

/// [`to_writer`] with options.
#[cfg(feature = "std")]
pub fn to_writer_with<W: std::io::Write, T: Serialize + ?Sized>(
    writer: W,
    value: &T,
    opts: &EncodeOptions,
) -> Result<()> {
    let mut w = crate::IoFmt::new(writer);
    let r = to_fmt_writer_with(&mut w, value, opts);
    w.finish(r)
}

/// Converts any `Serialize` value to a [`Value`] (recursion limit
/// [`DEFAULT_RECURSION_LIMIT`](crate::DEFAULT_RECURSION_LIMIT)).
///
/// NaN and ±Infinity fail with [`ErrorKind::NonFiniteNumber`]; 128-bit
/// integers are kept exactly.
///
/// ```
/// use std::collections::HashMap;
///
/// let v = utilify_rison::to_value(&HashMap::from([("b", 2), ("a", 1)]))?;
/// assert_eq!(v.to_string(), "(a:1,b:2)");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value> {
    to_value_limited(value, crate::DEFAULT_RECURSION_LIMIT)
}

fn to_value_limited<T: Serialize + ?Sized>(value: &T, limit: usize) -> Result<Value> {
    let mut depth = Depth { left: limit, limit };
    value.serialize(ValueSerializer { depth: &mut depth })
}

struct Depth {
    left: usize,
    limit: usize,
}

impl Depth {
    fn enter(&mut self) -> Result<()> {
        if self.left == 0 {
            return Err(Error::new(ErrorKind::DepthLimitExceeded {
                limit: self.limit,
            }));
        }
        self.left -= 1;
        Ok(())
    }

    fn exit(&mut self, levels: usize) {
        self.left += levels;
    }
}

fn non_finite() -> Error {
    Error::new(ErrorKind::NonFiniteNumber)
}

// ---------------------------------------------------------------------------
// The streaming serializer.

/// A streaming serde serializer writing Rison into a `core::fmt::Write`
/// (a `String`, a `fmt::Formatter`, …).
///
/// Keys are written in the order `Serialize` gives them; use [`to_string`]
/// / `to_writer` (which sort, building a [`Value`]
/// first) for the specification's sorted order. The output is valid Rison
/// either way.
///
/// ```
/// use serde::Serialize;
/// use utilify_rison::{EncodeOptions, Form, Serializer};
///
/// #[derive(Serialize)]
/// struct Q { start: u32, q: &'static str }
///
/// let mut out = String::new();
/// Q { start: 10, q: "a b" }.serialize(&mut Serializer::new(&mut out))?;
/// assert_eq!(out, "(start:10,q:'a b')");
///
/// let mut out = String::new();
/// let opts = EncodeOptions::SPEC.form(Form::ORison).uri(true);
/// Q { start: 10, q: "a b" }.serialize(&mut Serializer::with_options(&mut out, &opts))?;
/// assert_eq!(out, "start:10,q:'a+b'");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub struct Serializer<W> {
    out: W,
    uri: bool,
    form: Form,
    depth: Depth,
}

impl<W: Write> Serializer<W> {
    /// A serializer with [`EncodeOptions::SPEC`] (Rison form, no URI
    /// encoding).
    pub fn new(writer: W) -> Self {
        Self::with_options(writer, &EncodeOptions::SPEC)
    }

    /// A serializer using `opts`' form, URI encoding and nesting limit (the
    /// smaller of `max_depth` and `recursion_limit`, as for
    /// deserialisation; `sort_keys` does not apply: this type streams).
    pub fn with_options(writer: W, opts: &EncodeOptions) -> Self {
        Serializer {
            out: writer,
            uri: opts.uri,
            form: opts.form,
            depth: Depth {
                left: opts.serde_depth(),
                limit: opts.serde_depth(),
            },
        }
    }

    /// The writer.
    pub fn into_inner(self) -> W {
        self.out
    }

    fn emit(&mut self, f: impl FnOnce(&mut dyn Write) -> fmt::Result) -> Result<()> {
        let r = if self.uri {
            f(&mut crate::uri::UriWriter(&mut self.out))
        } else {
            f(&mut self.out)
        };
        r.map_err(|_| Error::new(ErrorKind::Fmt))
    }

    fn raw(&mut self, s: &str) -> Result<()> {
        self.emit(|w| w.write_str(s))
    }

    fn string(&mut self, s: &str) -> Result<()> {
        self.emit(|w| crate::encode::write_str(w, s))
    }

    /// The form for the value about to be written; nested values are
    /// plain Rison.
    fn take_form(&mut self) -> Form {
        core::mem::take(&mut self.form)
    }

    /// Scalars cannot be O-Rison or A-Rison.
    fn scalar(&mut self) -> Result<()> {
        match self.take_form() {
            Form::Rison => Ok(()),
            Form::ORison => Err(Error::new(ErrorKind::NotAnObject)),
            Form::ARison => Err(Error::new(ErrorKind::NotAnArray)),
        }
    }

    /// Opens a variant wrapper `(Variant:` (Rison) or `Variant:` (O-Rison).
    fn open_variant(&mut self, variant: &str) -> Result<(usize, &'static str)> {
        let form = self.take_form();
        if form == Form::ARison {
            return Err(Error::new(ErrorKind::NotAnArray));
        }
        self.depth.enter()?;
        if form == Form::Rison {
            self.raw("(")?;
        }
        self.string(variant)?;
        self.raw(":")?;
        Ok((1, if form == Form::Rison { ")" } else { "" }))
    }
}

impl<W: Write> Serializer<W> {
    fn open_seq(&mut self, levels: usize, close_extra: &'static str) -> Result<Compound<'_, W>> {
        let form = self.take_form();
        if form == Form::ORison {
            return Err(Error::new(ErrorKind::NotAnObject));
        }
        self.depth.enter()?;
        let close = if form == Form::ARison {
            ""
        } else {
            self.raw("!(")?;
            ")"
        };
        Ok(Compound {
            ser: self,
            first: true,
            close,
            close_extra,
            levels: levels + 1,
        })
    }

    fn open_map(&mut self, levels: usize, close_extra: &'static str) -> Result<Compound<'_, W>> {
        let form = self.take_form();
        if form == Form::ARison {
            return Err(Error::new(ErrorKind::NotAnArray));
        }
        self.depth.enter()?;
        let close = if form == Form::ORison {
            ""
        } else {
            self.raw("(")?;
            ")"
        };
        Ok(Compound {
            ser: self,
            first: true,
            close,
            close_extra,
            levels: levels + 1,
        })
    }
}

/// An open array or object in the streaming serializer.
pub struct Compound<'a, W> {
    ser: &'a mut Serializer<W>,
    first: bool,
    close: &'static str,
    close_extra: &'static str,
    levels: usize,
}

impl<W: Write> Compound<'_, W> {
    fn comma(&mut self) -> Result<()> {
        if !core::mem::take(&mut self.first) {
            self.ser.raw(",")?;
        }
        Ok(())
    }

    fn end(self) -> Result<()> {
        self.ser.raw(self.close)?;
        self.ser.raw(self.close_extra)?;
        self.ser.depth.exit(self.levels);
        Ok(())
    }

    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.comma()?;
        value.serialize(&mut *self.ser)
    }

    fn field<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<()> {
        self.comma()?;
        self.ser.string(key)?;
        self.ser.raw(":")?;
        value.serialize(&mut *self.ser)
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

    fn serialize_bool(self, v: bool) -> Result<()> {
        self.scalar()?;
        self.raw(if v { "!t" } else { "!f" })
    }

    fn serialize_i8(self, v: i8) -> Result<()> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i16(self, v: i16) -> Result<()> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i32(self, v: i32) -> Result<()> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i64(self, v: i64) -> Result<()> {
        self.scalar()?;
        self.emit(|w| write!(w, "{v}"))
    }

    fn serialize_i128(self, v: i128) -> Result<()> {
        self.scalar()?;
        self.emit(|w| write!(w, "{v}"))
    }

    fn serialize_u8(self, v: u8) -> Result<()> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u16(self, v: u16) -> Result<()> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u32(self, v: u32) -> Result<()> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u64(self, v: u64) -> Result<()> {
        self.scalar()?;
        self.emit(|w| write!(w, "{v}"))
    }

    fn serialize_u128(self, v: u128) -> Result<()> {
        self.scalar()?;
        self.emit(|w| write!(w, "{v}"))
    }

    fn serialize_f32(self, v: f32) -> Result<()> {
        self.scalar()?;
        if !v.is_finite() {
            return Err(non_finite());
        }
        self.emit(|w| write_f32(w, v))
    }

    fn serialize_f64(self, v: f64) -> Result<()> {
        self.scalar()?;
        if !v.is_finite() {
            return Err(non_finite());
        }
        self.emit(|w| write_f64(w, v))
    }

    fn serialize_char(self, v: char) -> Result<()> {
        let mut buf = [0u8; 4];
        self.serialize_str(v.encode_utf8(&mut buf))
    }

    fn serialize_str(self, v: &str) -> Result<()> {
        self.scalar()?;
        self.string(v)
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        let mut seq = self.open_seq(0, "")?;
        for b in v {
            seq.comma()?;
            seq.ser.emit(|w| write!(w, "{b}"))?;
        }
        seq.end()
    }

    fn serialize_none(self) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.scalar()?;
        self.raw("!n")
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<()> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        let (levels, close) = self.open_variant(variant)?;
        value.serialize(&mut *self)?;
        self.raw(close)?;
        self.depth.exit(levels);
        Ok(())
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Compound<'a, W>> {
        self.open_seq(0, "")
    }

    fn serialize_tuple(self, _len: usize) -> Result<Compound<'a, W>> {
        self.open_seq(0, "")
    }

    fn serialize_tuple_struct(self, _name: &'static str, _len: usize) -> Result<Compound<'a, W>> {
        self.open_seq(0, "")
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, W>> {
        let (levels, close) = self.open_variant(variant)?;
        self.open_seq(levels, close)
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Compound<'a, W>> {
        self.open_map(0, "")
    }

    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<Compound<'a, W>> {
        self.open_map(0, "")
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, W>> {
        let (levels, close) = self.open_variant(variant)?;
        self.open_map(levels, close)
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<()> {
        self.serialize_str(&value.to_string())
    }
}

impl<W: Write> ser::SerializeSeq for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

impl<W: Write> ser::SerializeTuple for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

impl<W: Write> ser::SerializeTupleStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

impl<W: Write> ser::SerializeTupleVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

impl<W: Write> ser::SerializeMap for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        self.comma()?;
        let k = key.serialize(KeySerializer)?;
        self.ser.string(&k)?;
        self.ser.raw(":")
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        value.serialize(&mut *self.ser)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

impl<W: Write> ser::SerializeStruct for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

impl<W: Write> ser::SerializeStructVariant for Compound<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<()> {
        Compound::end(self)
    }
}

// ---------------------------------------------------------------------------
// Map keys: strings, chars, integers, finite floats, unit variants.

struct KeySerializer;

fn key_error() -> Error {
    Error::new(ErrorKind::KeyMustBeString)
}

macro_rules! key_display {
    ($($f:ident: $t:ty),*) => {$(
        fn $f(self, v: $t) -> Result<String> {
            Ok(v.to_string())
        }
    )*};
}

impl ser::Serializer for KeySerializer {
    type Ok = String;
    type Error = Error;
    type SerializeSeq = Impossible<String, Error>;
    type SerializeTuple = Impossible<String, Error>;
    type SerializeTupleStruct = Impossible<String, Error>;
    type SerializeTupleVariant = Impossible<String, Error>;
    type SerializeMap = Impossible<String, Error>;
    type SerializeStruct = Impossible<String, Error>;
    type SerializeStructVariant = Impossible<String, Error>;

    key_display!(
        serialize_i8: i8, serialize_i16: i16, serialize_i32: i32, serialize_i64: i64,
        serialize_i128: i128, serialize_u8: u8, serialize_u16: u16, serialize_u32: u32,
        serialize_u64: u64, serialize_u128: u128, serialize_char: char
    );

    fn serialize_bool(self, _v: bool) -> Result<String> {
        Err(key_error())
    }
    fn serialize_f32(self, v: f32) -> Result<String> {
        if !v.is_finite() {
            return Err(key_error());
        }
        let mut s = String::new();
        write_f32(&mut s, v).map_err(|_| key_error())?;
        Ok(s)
    }
    fn serialize_f64(self, v: f64) -> Result<String> {
        if !v.is_finite() {
            return Err(key_error());
        }
        let mut s = String::new();
        write_f64(&mut s, v).map_err(|_| key_error())?;
        Ok(s)
    }
    fn serialize_str(self, v: &str) -> Result<String> {
        Ok(String::from(v))
    }
    fn serialize_bytes(self, _v: &[u8]) -> Result<String> {
        Err(key_error())
    }
    fn serialize_none(self) -> Result<String> {
        Err(key_error())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<String> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<String> {
        Err(key_error())
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<String> {
        Err(key_error())
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<String> {
        Ok(String::from(variant))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<String> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<String> {
        Err(key_error())
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(key_error())
    }
    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple> {
        Err(key_error())
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(key_error())
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(key_error())
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap> {
        Err(key_error())
    }
    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<Self::SerializeStruct> {
        Err(key_error())
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(key_error())
    }
}

// ---------------------------------------------------------------------------
// Serialising into a Value.

struct ValueSerializer<'d> {
    depth: &'d mut Depth,
}

fn wrap_variant(variant: &str, value: Value) -> Value {
    let mut m = BTreeMap::new();
    m.insert(String::from(variant), value);
    Value::Object(Map::from(m))
}

impl<'d> ser::Serializer for ValueSerializer<'d> {
    type Ok = Value;
    type Error = Error;
    type SerializeSeq = SeqBuilder<'d>;
    type SerializeTuple = SeqBuilder<'d>;
    type SerializeTupleStruct = SeqBuilder<'d>;
    type SerializeTupleVariant = SeqBuilder<'d>;
    type SerializeMap = MapBuilder<'d>;
    type SerializeStruct = MapBuilder<'d>;
    type SerializeStructVariant = MapBuilder<'d>;

    fn serialize_bool(self, v: bool) -> Result<Value> {
        Ok(Value::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_i16(self, v: i16) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_i32(self, v: i32) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_i64(self, v: i64) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_i128(self, v: i128) -> Result<Value> {
        Ok(Value::Number(Number::from(v)))
    }
    fn serialize_u8(self, v: u8) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_u16(self, v: u16) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_u32(self, v: u32) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_u64(self, v: u64) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_u128(self, v: u128) -> Result<Value> {
        Ok(Value::Number(Number::from(v)))
    }
    fn serialize_f32(self, v: f32) -> Result<Value> {
        if !v.is_finite() {
            return Err(non_finite());
        }
        Ok(Value::Number(Number::float(crate::number::f32_to_f64(v))))
    }
    fn serialize_f64(self, v: f64) -> Result<Value> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(non_finite)
    }
    fn serialize_char(self, v: char) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_str(self, v: &str) -> Result<Value> {
        Ok(Value::from(v))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Value> {
        // An array, so it counts as a nesting level (as when streaming and
        // deserialising).
        self.depth.enter()?;
        self.depth.exit(1);
        Ok(Value::Array(v.iter().copied().map(Value::from).collect()))
    }
    fn serialize_none(self) -> Result<Value> {
        Ok(Value::Null)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Value> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<Value> {
        Ok(Value::Null)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<Value> {
        Ok(Value::Null)
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<Value> {
        Ok(Value::from(variant))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Value> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Value> {
        self.depth.enter()?;
        let inner = value.serialize(ValueSerializer {
            depth: &mut *self.depth,
        });
        self.depth.exit(1);
        Ok(wrap_variant(variant, inner?))
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<SeqBuilder<'d>> {
        self.depth.enter()?;
        Ok(SeqBuilder {
            depth: self.depth,
            items: Vec::with_capacity(len.unwrap_or(0).min(4096)),
            variant: None,
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<SeqBuilder<'d>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<SeqBuilder<'d>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<SeqBuilder<'d>> {
        self.depth.enter()?;
        let mut seq = self.serialize_seq(Some(len))?;
        seq.variant = Some(variant);
        Ok(seq)
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<MapBuilder<'d>> {
        self.depth.enter()?;
        Ok(MapBuilder {
            depth: self.depth,
            map: BTreeMap::new(),
            key: None,
            variant: None,
        })
    }
    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<MapBuilder<'d>> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<MapBuilder<'d>> {
        self.depth.enter()?;
        let mut map = self.serialize_map(Some(len))?;
        map.variant = Some(variant);
        Ok(map)
    }
    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<Value> {
        Ok(Value::String(value.to_string()))
    }
}

struct SeqBuilder<'d> {
    depth: &'d mut Depth,
    items: Vec<Value>,
    variant: Option<&'static str>,
}

impl SeqBuilder<'_> {
    fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let v = value.serialize(ValueSerializer {
            depth: &mut *self.depth,
        })?;
        self.items.push(v);
        Ok(())
    }

    fn finish(mut self) -> Value {
        let arr = Value::Array(Array::from(core::mem::take(&mut self.items)));
        match self.variant {
            Some(name) => {
                self.depth.exit(2);
                wrap_variant(name, arr)
            }
            None => {
                self.depth.exit(1);
                arr
            }
        }
    }
}

macro_rules! seq_impl {
    ($($tr:ident :: $m:ident),*) => {$(
        impl ser::$tr for SeqBuilder<'_> {
            type Ok = Value;
            type Error = Error;
            fn $m<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                self.push(value)
            }
            fn end(self) -> Result<Value> {
                Ok(self.finish())
            }
        }
    )*};
}
seq_impl!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

struct MapBuilder<'d> {
    depth: &'d mut Depth,
    map: BTreeMap<String, Value>,
    key: Option<String>,
    variant: Option<&'static str>,
}

impl MapBuilder<'_> {
    fn insert<T: Serialize + ?Sized>(&mut self, key: String, value: &T) -> Result<()> {
        let v = value.serialize(ValueSerializer {
            depth: &mut *self.depth,
        })?;
        self.map.insert(key, v);
        Ok(())
    }

    fn finish(mut self) -> Value {
        let obj = Value::Object(Map::from(core::mem::take(&mut self.map)));
        match self.variant {
            Some(name) => {
                self.depth.exit(2);
                wrap_variant(name, obj)
            }
            None => {
                self.depth.exit(1);
                obj
            }
        }
    }
}

impl ser::SerializeMap for MapBuilder<'_> {
    type Ok = Value;
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        self.key = Some(key.serialize(KeySerializer)?);
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let key = self.key.take().unwrap_or_default();
        self.insert(key, value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

impl ser::SerializeStruct for MapBuilder<'_> {
    type Ok = Value;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.insert(String::from(key), value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

impl ser::SerializeStructVariant for MapBuilder<'_> {
    type Ok = Value;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.insert(String::from(key), value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}
