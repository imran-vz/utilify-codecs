//! serde serialiser for AMF 0.

use alloc::vec::Vec;

use serde::ser::{self, Serialize};

use super::Value;
use super::encode::{write_long, write_utf8};
use crate::amf3::ser as a3;
use crate::serde_common::{
    ClassName, KeySer, MAGIC_DATE, MAGIC_EXT, capture_millis, check_externalized, exact_f64_i128,
    exact_f64_u128,
};
use crate::write::{Buffered, Out};
use crate::{EncodeOptions, Error, ErrorKind, Result};

/// Serialises `value` to AMF 0 with [`EncodeOptions::DEFAULT`].
///
/// Structs become anonymous objects (typed objects with
/// [`EncodeOptions::struct_class_names`]), maps ECMA arrays, sequences
/// strict arrays, numbers doubles; see the [crate documentation](crate)
/// for the whole mapping.
///
/// ```
/// use serde::Serialize;
/// use utilify_amf::amf0;
///
/// #[derive(Serialize)]
/// struct Hello<'a> { name: &'a str }
///
/// assert_eq!(
///     amf0::to_vec(&Hello { name: "AMF" })?,
///     b"\x03\x00\x04name\x02\x00\x03AMF\x00\x00\x09"
/// );
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    to_vec_with(value, &EncodeOptions::DEFAULT)
}

/// Serialises `value` to AMF 0.
pub fn to_vec_with<T: Serialize + ?Sized>(value: &T, options: &EncodeOptions) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    root(&mut State::new(*options), &mut out, value)?;
    Ok(out)
}

/// Serialises into memory, within [`EncodeOptions::max_buffered_bytes`]
/// (for the async writers).
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) fn to_vec_limited<T: Serialize + ?Sized>(
    value: &T,
    options: &EncodeOptions,
) -> Result<Vec<u8>> {
    let mut state = State::new(*options);
    let mut out = crate::write::Buffered::new(state.a3.budget.clone());
    root(&mut state, &mut out, value)?;
    Ok(out.finish())
}

/// Serialises `value` to AMF 0 and decodes the result into a [`Value`].
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value> {
    super::decode_with(&to_vec(value)?, &crate::DecodeOptions::FLEX)
}

/// Serialises `value` to `writer` with [`EncodeOptions::DEFAULT`]
/// (without flushing it). The value is serialised once without output
/// first, so one that cannot be serialised writes nothing (its
/// `Serialize` must give the same result both times); then bytes go
/// straight to the writer as they are produced, and only sequences and
/// maps of unknown length are buffered (within
/// [`EncodeOptions::max_buffered_bytes`]).
#[cfg(feature = "std")]
pub fn to_writer<W: std::io::Write, T: Serialize + ?Sized>(writer: W, value: &T) -> Result<()> {
    to_writer_with(writer, value, &EncodeOptions::DEFAULT)
}

/// Serialises `value` to `writer` (without flushing it).
#[cfg(feature = "std")]
pub fn to_writer_with<W: std::io::Write, T: Serialize + ?Sized>(
    writer: W,
    value: &T,
    options: &EncodeOptions,
) -> Result<()> {
    // A dry run first, so a value that cannot be serialised writes
    // nothing.
    root(
        &mut State::new(*options),
        &mut crate::write::Count(0),
        value,
    )?;
    root(
        &mut State::new(*options),
        &mut crate::write::IoOut(writer),
        value,
    )
}

/// One top-level value: plain, or after the AVM+ marker with
/// [`EncodeOptions::avm_plus`].
fn root<T: Serialize + ?Sized>(st: &mut State, out: &mut dyn Out, value: &T) -> Result<()> {
    if st.options.avm_plus {
        out.byte(0x11)?;
        return a3::element(&mut st.a3, out, value);
    }
    value.serialize(Ser { st, out })
}

/// The serialiser state of one AMF 0 message (with the AMF 3 tables of its
/// AVM+ values).
pub(crate) struct State {
    options: EncodeOptions,
    depth: usize,
    a3: a3::State,
}

impl State {
    fn new(options: EncodeOptions) -> Self {
        State {
            options,
            depth: 0,
            a3: a3::State::new(options),
        }
    }

    /// Clears what a failed value may have left behind.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    fn begin(&mut self) {
        self.depth = 0;
        self.a3.begin();
    }

    fn enter(&mut self) -> Result<()> {
        if self.depth >= self.options.serde_max_depth {
            return Err(Error::new(ErrorKind::DepthLimitExceeded {
                limit: self.options.serde_max_depth,
            }));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

/// The serialiser over a state and a sink.
pub(crate) struct Ser<'a> {
    st: &'a mut State,
    out: &'a mut dyn Out,
}

fn number(out: &mut dyn Out, n: f64) -> Result<()> {
    out.byte(0x00)?;
    out.put(&n.to_be_bytes())
}

fn string(out: &mut dyn Out, s: &str) -> Result<()> {
    if s.len() <= 0xFFFF {
        out.byte(0x02)?;
        write_utf8(out, s, "")
    } else {
        out.byte(0x0C)?;
        write_long(out, s, "string longer than 2^32 - 1 bytes")
    }
}

/// `UTF-8-empty object-end-marker` (AMF 0 §2.11).
fn object_end(out: &mut dyn Out) -> Result<()> {
    out.put(&[0x00, 0x00, 0x09])
}

fn strict_array_header(out: &mut dyn Out, n: usize) -> Result<()> {
    let n =
        u32::try_from(n).map_err(|_| Error::unencodable("strict array longer than 2^32 - 1"))?;
    out.byte(0x0A)?;
    out.put(&n.to_be_bytes())
}

fn ecma_header(out: &mut dyn Out, n: usize) -> Result<()> {
    let n = u32::try_from(n).map_err(|_| Error::unencodable("ECMA array larger than 2^32 - 1"))?;
    out.byte(0x08)?;
    out.put(&n.to_be_bytes())
}

impl<'a> Ser<'a> {
    fn reborrow(&mut self) -> Ser<'_> {
        Ser {
            st: &mut *self.st,
            out: &mut *self.out,
        }
    }

    /// `{variant: ...}`: an anonymous object with one property, whose
    /// value the caller writes, then closes with [`close_variant`].
    fn open_variant(&mut self, variant: &'static str) -> Result<()> {
        self.st.enter()?;
        self.out.byte(0x03)?;
        write_utf8(self.out, variant, "variant name longer than 65535 bytes")
    }
}

fn close_variant(st: &mut State, out: &mut dyn Out) -> Result<()> {
    st.leave();
    object_end(out)
}

impl<'a> ser::Serializer for Ser<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = SeqSer<'a>;
    type SerializeTuple = SeqSer<'a>;
    type SerializeTupleStruct = SeqSer<'a>;
    type SerializeTupleVariant = SeqSer<'a>;
    type SerializeMap = MapSer<'a>;
    type SerializeStruct = StructSer<'a>;
    type SerializeStructVariant = StructSer<'a>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, v: bool) -> Result<()> {
        self.out.put(&[0x01, u8::from(v)])
    }

    fn serialize_i8(self, v: i8) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_i16(self, v: i16) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_i32(self, v: i32) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_i64(self, v: i64) -> Result<()> {
        number(self.out, exact_f64_i128(v.into())?)
    }

    fn serialize_i128(self, v: i128) -> Result<()> {
        number(self.out, exact_f64_i128(v)?)
    }

    fn serialize_u8(self, v: u8) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_u16(self, v: u16) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_u32(self, v: u32) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_u64(self, v: u64) -> Result<()> {
        number(self.out, exact_f64_u128(v.into())?)
    }

    fn serialize_u128(self, v: u128) -> Result<()> {
        number(self.out, exact_f64_u128(v)?)
    }

    fn serialize_f32(self, v: f32) -> Result<()> {
        number(self.out, v.into())
    }

    fn serialize_f64(self, v: f64) -> Result<()> {
        number(self.out, v)
    }

    fn serialize_char(self, v: char) -> Result<()> {
        string(self.out, v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, v: &str) -> Result<()> {
        string(self.out, v)
    }

    /// A strict array of numbers (AMF 0 has no byte type).
    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        strict_array_header(self.out, v.len())?;
        for &b in v {
            number(self.out, b.into())?;
        }
        Ok(())
    }

    fn serialize_none(self) -> Result<()> {
        self.out.byte(0x05)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.out.byte(0x05)
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.out.byte(0x05)
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        string(self.out, variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<()> {
        if name == MAGIC_EXT {
            // Externalizable objects exist in AMF 3 only: switch with the
            // AVM+ marker (AMF 0 §3.1). The marker is written once the
            // payload's shape is known to be right.
            let class = check_externalized(value, &self.st.a3.budget)?;
            return value.serialize(AvmExt {
                st: &mut self.st.a3,
                out: self.out,
                class,
            });
        }
        if name == MAGIC_DATE {
            let millis = capture_millis(value)?;
            self.out.byte(0x0B)?;
            self.out.put(&millis.to_be_bytes())?;
            return self.out.put(&[0, 0]);
        }
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.open_variant(variant)?;
        value.serialize(self.reborrow())?;
        close_variant(self.st, self.out)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<SeqSer<'a>> {
        SeqSer::open(self, len, false)
    }

    fn serialize_tuple(self, len: usize) -> Result<SeqSer<'a>> {
        SeqSer::open(self, Some(len), false)
    }

    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<SeqSer<'a>> {
        SeqSer::open(self, Some(len), false)
    }

    fn serialize_tuple_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<SeqSer<'a>> {
        self.open_variant(variant)?;
        SeqSer::open(self, Some(len), true)
    }

    fn serialize_map(self, len: Option<usize>) -> Result<MapSer<'a>> {
        self.st.enter()?;
        if let Some(n) = len {
            ecma_header(self.out, n)?;
        }
        let buf = if len.is_none() {
            Some(Buffered::new(self.st.a3.budget.clone()))
        } else {
            None
        };
        Ok(MapSer {
            st: self.st,
            out: self.out,
            buf,
            count: 0,
        })
    }

    fn serialize_struct(self, name: &'static str, _: usize) -> Result<StructSer<'a>> {
        self.st.enter()?;
        if self.st.options.struct_class_names {
            self.out.byte(0x10)?;
            write_utf8(self.out, name, "class name longer than 65535 bytes")?;
        } else {
            self.out.byte(0x03)?;
        }
        Ok(StructSer(StructInner::Amf0 {
            st: self.st,
            out: self.out,
            close: false,
        }))
    }

    fn serialize_struct_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<StructSer<'a>> {
        self.open_variant(variant)?;
        self.st.enter()?;
        self.out.byte(0x03)?;
        Ok(StructSer(StructInner::Amf0 {
            st: self.st,
            out: self.out,
            close: true,
        }))
    }
}

/// A sequence: a strict array (AMF 0 §2.12); buffered when its length is
/// not known up front.
pub struct SeqSer<'a> {
    st: &'a mut State,
    out: &'a mut dyn Out,
    buf: Option<Buffered>,
    declared: Option<usize>,
    count: usize,
    close: bool,
}

impl<'a> SeqSer<'a> {
    fn open(ser: Ser<'a>, len: Option<usize>, close: bool) -> Result<Self> {
        ser.st.enter()?;
        if let Some(n) = len {
            strict_array_header(ser.out, n)?;
        }
        let buf = if len.is_none() {
            Some(Buffered::new(ser.st.a3.budget.clone()))
        } else {
            None
        };
        Ok(SeqSer {
            st: ser.st,
            out: ser.out,
            buf,
            declared: len,
            count: 0,
            close,
        })
    }

    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.count += 1;
        let out: &mut dyn Out = match &mut self.buf {
            Some(buf) => buf,
            None => &mut *self.out,
        };
        value.serialize(Ser {
            st: &mut *self.st,
            out,
        })
    }

    fn finish(self) -> Result<()> {
        if let Some(buf) = self.buf {
            strict_array_header(self.out, self.count)?;
            self.out.put(&buf.finish())?;
        } else if self.declared != Some(self.count) {
            return Err(Error::message(
                "sequence length differs from the declared length",
            ));
        }
        self.st.leave();
        if self.close {
            close_variant(self.st, self.out)?;
        }
        Ok(())
    }
}

macro_rules! seq_impl {
    ($($t:ident :: $m:ident),*) => {
        $(impl ser::$t for SeqSer<'_> {
            type Ok = ();
            type Error = Error;

            fn $m<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                self.element(value)
            }

            fn end(self) -> Result<()> {
                self.finish()
            }
        })*
    };
}

seq_impl!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

/// A map: an ECMA array (AMF 0 §2.10) whose count is its number of
/// entries; keys are strings or integers (in decimal).
pub struct MapSer<'a> {
    st: &'a mut State,
    out: &'a mut dyn Out,
    buf: Option<Buffered>,
    count: usize,
}

impl MapSer<'_> {
    fn sink(&mut self) -> &mut dyn Out {
        match &mut self.buf {
            Some(buf) => buf,
            None => &mut *self.out,
        }
    }
}

impl ser::SerializeMap for MapSer<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        self.count += 1;
        let out = self.sink();
        // Written straight to the output, not copied.
        key.serialize(KeySer(|key: &str| {
            write_utf8(&mut *out, key, "property name longer than 65535 bytes")
        }))
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let out: &mut dyn Out = match &mut self.buf {
            Some(buf) => buf,
            None => &mut *self.out,
        };
        value.serialize(Ser {
            st: &mut *self.st,
            out,
        })
    }

    fn end(mut self) -> Result<()> {
        if let Some(buf) = self.buf.take() {
            ecma_header(self.out, self.count)?;
            self.out.put(&buf.finish())?;
        }
        self.st.leave();
        object_end(self.out)
    }
}

/// A struct: an anonymous or typed object (AMF 0 §2.5, §2.18), or an
/// `Externalized` value after the AVM+ marker.
pub struct StructSer<'a>(StructInner<'a>);

enum StructInner<'a> {
    Amf0 {
        st: &'a mut State,
        out: &'a mut dyn Out,
        close: bool,
    },
}

impl StructSer<'_> {
    fn field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<()> {
        match &mut self.0 {
            StructInner::Amf0 { st, out, .. } => {
                write_utf8(*out, key, "field name longer than 65535 bytes")?;
                value.serialize(Ser { st, out })
            }
        }
    }

    fn finish(self) -> Result<()> {
        match self.0 {
            StructInner::Amf0 { st, out, close } => {
                st.leave();
                object_end(out)?;
                if close {
                    close_variant(st, out)?;
                }
                Ok(())
            }
        }
    }
}

impl ser::SerializeStruct for StructSer<'_> {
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
        self.finish()
    }
}

impl ser::SerializeStructVariant for StructSer<'_> {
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
        self.finish()
    }
}

/// A serde serialiser writing AMF 0 to a [`std::io::Write`]: use it as
/// `value.serialize(&mut serializer)`. The AMF 3 tables of AVM+ values
/// last for the serialiser's lifetime; [`to_writer`] makes one per value.
#[cfg(feature = "std")]
pub struct Serializer<W> {
    out: crate::write::IoOut<W>,
    state: State,
}

#[cfg(feature = "std")]
impl<W: std::io::Write> Serializer<W> {
    /// A serialiser writing to `writer`.
    pub fn new(writer: W, options: &EncodeOptions) -> Self {
        Serializer {
            out: crate::write::IoOut(writer),
            state: State::new(*options),
        }
    }

    /// The writer.
    pub fn into_inner(self) -> W {
        self.out.0
    }

    /// Serialises one value (after the AVM+ marker with
    /// [`EncodeOptions::avm_plus`]).
    pub fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.state.begin();
        root(&mut self.state, &mut self.out, value)
    }

    fn ser(&mut self) -> Ser<'_> {
        self.state.begin();
        Ser {
            st: &mut self.state,
            out: &mut self.out,
        }
    }
}

#[cfg(feature = "std")]
macro_rules! forward_ser {
    ($($f:ident($($a:ident: $t:ty),*);)*) => {
        $(fn $f(self, $($a: $t),*) -> Result<()> {
            self.ser().$f($($a),*)
        })*
    };
}

#[cfg(feature = "std")]
impl<'a, W: std::io::Write> ser::Serializer for &'a mut Serializer<W> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = SeqSer<'a>;
    type SerializeTuple = SeqSer<'a>;
    type SerializeTupleStruct = SeqSer<'a>;
    type SerializeTupleVariant = SeqSer<'a>;
    type SerializeMap = MapSer<'a>;
    type SerializeStruct = StructSer<'a>;
    type SerializeStructVariant = StructSer<'a>;

    fn is_human_readable(&self) -> bool {
        false
    }

    forward_ser! {
        serialize_bool(v: bool); serialize_i8(v: i8); serialize_i16(v: i16);
        serialize_i32(v: i32); serialize_i64(v: i64); serialize_i128(v: i128);
        serialize_u8(v: u8); serialize_u16(v: u16); serialize_u32(v: u32);
        serialize_u64(v: u64); serialize_u128(v: u128); serialize_f32(v: f32);
        serialize_f64(v: f64); serialize_char(v: char); serialize_str(v: &str);
        serialize_bytes(v: &[u8]); serialize_none(); serialize_unit();
        serialize_unit_struct(name: &'static str);
        serialize_unit_variant(name: &'static str, index: u32, variant: &'static str);
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        self.ser().serialize_some(value)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<()> {
        self.ser().serialize_newtype_struct(name, value)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.ser()
            .serialize_newtype_variant(name, index, variant, value)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<SeqSer<'a>> {
        self.ser().serialize_seq(len)
    }

    fn serialize_tuple(self, len: usize) -> Result<SeqSer<'a>> {
        self.ser().serialize_tuple(len)
    }

    fn serialize_tuple_struct(self, name: &'static str, len: usize) -> Result<SeqSer<'a>> {
        self.ser().serialize_tuple_struct(name, len)
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<SeqSer<'a>> {
        self.ser()
            .serialize_tuple_variant(name, index, variant, len)
    }

    fn serialize_map(self, len: Option<usize>) -> Result<MapSer<'a>> {
        self.ser().serialize_map(len)
    }

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<StructSer<'a>> {
        self.ser().serialize_struct(name, len)
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<StructSer<'a>> {
        self.ser()
            .serialize_struct_variant(name, index, variant, len)
    }
}

/// `$utilify_amf::Externalized` in AMF 0: the AVM+ marker, then the AMF 3
/// externalizable object, once the payload's shape is known to be right.
struct AvmExt<'a> {
    st: &'a mut a3::State,
    out: &'a mut dyn Out,
    class: ClassName,
}

fn bad_ext() -> Error {
    Error::message("the `$utilify_amf::Externalized` payload must be a struct {class_name, body}")
}

macro_rules! ext_bad {
    ($($f:ident($($t:ty),*);)*) => {
        $(fn $f(self, $(_: $t),*) -> Result<()> {
            Err(bad_ext())
        })*
    };
}

impl<'a> ser::Serializer for AvmExt<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = ser::Impossible<(), Error>;
    type SerializeTuple = ser::Impossible<(), Error>;
    type SerializeTupleStruct = ser::Impossible<(), Error>;
    type SerializeTupleVariant = ser::Impossible<(), Error>;
    type SerializeMap = ser::Impossible<(), Error>;
    type SerializeStruct = a3::StructSer<'a>;
    type SerializeStructVariant = ser::Impossible<(), Error>;

    fn is_human_readable(&self) -> bool {
        false
    }

    ext_bad! {
        serialize_bool(bool); serialize_i8(i8); serialize_i16(i16); serialize_i32(i32);
        serialize_i64(i64); serialize_i128(i128); serialize_u8(u8); serialize_u16(u16);
        serialize_u32(u32); serialize_u64(u64); serialize_u128(u128); serialize_f32(f32);
        serialize_f64(f64); serialize_char(char); serialize_str(&str); serialize_bytes(&[u8]);
        serialize_none(); serialize_unit(); serialize_unit_struct(&'static str);
        serialize_unit_variant(&'static str, u32, &'static str);
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<()> {
        Err(bad_ext())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, _: &T) -> Result<()> {
        Err(bad_ext())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<()> {
        Err(bad_ext())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(bad_ext())
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple> {
        Err(bad_ext())
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(bad_ext())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(bad_ext())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap> {
        Err(bad_ext())
    }

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<a3::StructSer<'a>> {
        if len != 2 {
            return Err(bad_ext());
        }
        self.out.byte(0x11)?;
        ser::Serializer::serialize_struct(
            a3::ExtSer {
                st: self.st,
                out: self.out,
                class: self.class,
            },
            name,
            len,
        )
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(bad_ext())
    }
}
