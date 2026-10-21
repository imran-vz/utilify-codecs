//! Serializing records with serde.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{Display, Write as _};

use serde::ser::{self, Error as _, Impossible, Serialize};

use crate::error::{Error, ErrorKind, Limit, Result};
use crate::record::ByteRecord;
use crate::write::WriterCore;
use crate::writer::{Output, Writer};

/// Where serialized fields go, with the room left under the writer's
/// record limit (so formatted fields are bounded before they are built).
trait FieldSink {
    fn field(&mut self, bytes: &[u8]) -> Result<()>;
    fn end(&mut self) -> Result<()>;
    /// The most bytes the next field may have.
    fn room(&self) -> usize;
    /// The record limit, for errors.
    fn max(&self) -> usize;
    /// Formats `v` as the next field, within [`room`](Self::room).
    fn field_fmt(&mut self, v: &dyn Display) -> Result<()> {
        let mut c = Capped {
            s: String::new(),
            cap: self.room(),
            over: false,
        };
        if write!(c, "{v}").is_err() {
            return Err(format_error(c.over, self.max()));
        }
        self.field(c.s.as_bytes())
    }
}

/// A string that refuses to grow past `cap` (the formatting stops there).
struct Capped {
    s: String,
    cap: usize,
    over: bool,
}

impl core::fmt::Write for Capped {
    fn write_str(&mut self, piece: &str) -> core::fmt::Result {
        if piece.len() > self.cap - self.s.len() {
            self.over = true;
            return Err(core::fmt::Error);
        }
        self.s.push_str(piece);
        Ok(())
    }
}

/// The error of a formatting that stopped: over the room, or the value's
/// own `Display` failed.
fn format_error(over_room: bool, max: usize) -> Error {
    if over_room {
        return over(max);
    }
    Error::custom("a Display implementation returned an error")
}

struct CoreSink<'a> {
    core: &'a mut WriterCore,
    out: &'a mut Vec<u8>,
}

impl FieldSink for CoreSink<'_> {
    fn field(&mut self, bytes: &[u8]) -> Result<()> {
        self.core.field(self.out, bytes)
    }
    fn end(&mut self) -> Result<()> {
        self.core.end_record(self.out)
    }
    fn room(&self) -> usize {
        self.core.record_room()
    }
    fn max(&self) -> usize {
        self.core.opts.max_record_len
    }
}

/// A record gathered in memory (header names, a lone document struct),
/// within the writer's `max_record_len` (bytes of text) and `max_fields`,
/// checked before each field is stored.
struct Bounded<'r> {
    rec: &'r mut ByteRecord,
    max_len: usize,
    max_fields: usize,
}

impl<'r> Bounded<'r> {
    fn new(rec: &'r mut ByteRecord, core: &WriterCore) -> Self {
        Bounded {
            rec,
            max_len: core.opts.max_record_len,
            max_fields: core.opts.max_fields,
        }
    }
}

impl FieldSink for Bounded<'_> {
    fn field(&mut self, bytes: &[u8]) -> Result<()> {
        if self.rec.len() + 1 > self.max_fields {
            return Err(Error::new(ErrorKind::LimitExceeded {
                limit: Limit::Fields,
                max: self.max_fields,
            }));
        }
        if bytes.len() > self.room() {
            return Err(over(self.max_len));
        }
        self.rec.push_field(bytes);
        Ok(())
    }
    fn end(&mut self) -> Result<()> {
        Ok(())
    }
    fn room(&self) -> usize {
        // Field text plus one delimiter byte per field: never more than
        // the written record.
        self.max_len
            .saturating_sub(self.rec.as_slice().len())
            .saturating_sub(self.rec.len())
    }
    fn max(&self) -> usize {
        self.max_len
    }
    /// Formats straight into the record's buffer (no scratch copy), within
    /// the room; on failure the buffer is put back as it was.
    fn field_fmt(&mut self, v: &dyn Display) -> Result<()> {
        if self.rec.len() + 1 > self.max_fields {
            return Err(Error::new(ErrorKind::LimitExceeded {
                limit: Limit::Fields,
                max: self.max_fields,
            }));
        }
        struct Into<'b> {
            data: &'b mut Vec<u8>,
            end: usize,
            over: bool,
        }
        impl core::fmt::Write for Into<'_> {
            fn write_str(&mut self, piece: &str) -> core::fmt::Result {
                if piece.len() > self.end.saturating_sub(self.data.len()) {
                    self.over = true;
                    return Err(core::fmt::Error);
                }
                self.data.extend_from_slice(piece.as_bytes());
                Ok(())
            }
        }
        let start = self.rec.data.len();
        let mut into = Into {
            end: start.saturating_add(self.room()),
            data: &mut self.rec.data,
            over: false,
        };
        if write!(into, "{v}").is_err() {
            let over_room = into.over;
            self.rec.data.truncate(start);
            return Err(format_error(over_room, self.max_len));
        }
        self.rec.ends.push(self.rec.data.len());
        Ok(())
    }
}

fn over(max: usize) -> Error {
    Error::new(ErrorKind::LimitExceeded {
        limit: Limit::RecordLen,
        max,
    })
}

/// Serializes `value` as one record (preceded, the first time, by a header
/// from its field names if the writer wants one). On error the record is
/// ended where it stopped.
pub(crate) fn serialize_record<T: Serialize + ?Sized>(
    core: &mut WriterCore,
    out: &mut Vec<u8>,
    value: &T,
) -> Result<()> {
    core.check()?;
    let r = serialize_checked(core, out, value);
    r.map_err(|e| {
        let e = match e.position() {
            Some(_) => e,
            None => e.with_position(core.position()),
        };
        // The record may be partly written: the error is sticky.
        core.fail(e)
    })
}

fn serialize_checked<T: Serialize + ?Sized>(
    core: &mut WriterCore,
    out: &mut Vec<u8>,
    value: &T,
) -> Result<()> {
    if core.in_record() {
        return Err(Error::custom("a record is already open"));
    }
    if !core.header_done || core.names.is_some() {
        let mut names = ByteRecord::new();
        let named = match value.serialize(HeaderSer {
            names: Bounded::new(&mut names, core),
        }) {
            Ok(named) => named,
            // A sequence or tuple has no names: the pass stops at once,
            // before visiting any element.
            Err(e) if is_no_header(&e) => false,
            Err(e) => return Err(e),
        };
        if !core.header_done {
            core.header_done = true;
            if named {
                core.record(out, names.iter())?;
                core.names = Some(names);
            }
        } else if let Some(header) = &core.names {
            if named && names != *header {
                return Err(Error::custom(
                    "the field names differ from the header's (names and order must match)",
                ));
            }
        }
    }
    value.serialize(RecordSer {
        sink: &mut CoreSink {
            core: &mut *core,
            out: &mut *out,
        },
    })
}

/// Formats `v` as the next field of `sink`, within the room the record
/// limit leaves (nothing longer is ever built); an error from `v`'s
/// `Display` is an error, not a truncated field.
fn display<S: FieldSink>(sink: &mut S, v: impl Display) -> Result<()> {
    sink.field_fmt(&v)
}

fn nested(what: &str) -> Error {
    Error::custom(alloc::format!(
        "a field cannot hold {what} (only one level of struct, map, tuple or sequence makes a record)"
    ))
}

/// One field.
struct FieldSer<'s, S> {
    sink: &'s mut S,
}

macro_rules! display_field {
    ($($m:ident $t:ty)*) => {
        $(
            fn $m(self, v: $t) -> Result<()> {
                display(self.sink, v)
            }
        )*
    };
}

impl<S: FieldSink> ser::Serializer for FieldSer<'_, S> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Impossible<(), Error>;
    type SerializeTuple = Impossible<(), Error>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Impossible<(), Error>;
    type SerializeStructVariant = Impossible<(), Error>;

    fn serialize_bool(self, v: bool) -> Result<()> {
        self.sink.field(if v { b"true" } else { b"false" })
    }

    display_field! {
        serialize_i8 i8 serialize_i16 i16 serialize_i32 i32 serialize_i64 i64
        serialize_i128 i128 serialize_u8 u8 serialize_u16 u16 serialize_u32 u32
        serialize_u64 u64 serialize_u128 u128 serialize_f32 f32 serialize_f64 f64
    }

    fn serialize_char(self, v: char) -> Result<()> {
        let mut b = [0u8; 4];
        self.sink.field(v.encode_utf8(&mut b).as_bytes())
    }

    fn serialize_str(self, v: &str) -> Result<()> {
        self.sink.field(v.as_bytes())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        self.sink.field(v)
    }

    fn serialize_none(self) -> Result<()> {
        self.sink.field(b"")
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.sink.field(b"")
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.sink.field(b"")
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        self.sink.field(variant.as_bytes())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<()> {
        Err(nested("a newtype variant"))
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(nested("a sequence"))
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple> {
        Err(nested("a tuple"))
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(nested("a tuple struct"))
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(nested("a tuple variant"))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap> {
        Err(nested("a map"))
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct> {
        Err(nested("a struct"))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(nested("a struct variant"))
    }

    fn collect_str<T: Display + ?Sized>(self, value: &T) -> Result<()> {
        display(self.sink, value)
    }
}

/// One record: a struct, map, tuple or sequence of fields, or a scalar as a
/// record of one field.
struct RecordSer<'s, S> {
    sink: &'s mut S,
}

macro_rules! one_field_record {
    ($($m:ident $t:ty)*) => {
        $(
            fn $m(self, v: $t) -> Result<()> {
                FieldSer { sink: &mut *self.sink }.$m(v)?;
                self.sink.end()
            }
        )*
    };
}

impl<'s, S: FieldSink> ser::Serializer for RecordSer<'s, S> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Fields<'s, S>;
    type SerializeTuple = Fields<'s, S>;
    type SerializeTupleStruct = Fields<'s, S>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Fields<'s, S>;
    type SerializeStruct = Fields<'s, S>;
    type SerializeStructVariant = Impossible<(), Error>;

    one_field_record! {
        serialize_bool bool serialize_i8 i8 serialize_i16 i16 serialize_i32 i32
        serialize_i64 i64 serialize_i128 i128 serialize_u8 u8 serialize_u16 u16
        serialize_u32 u32 serialize_u64 u64 serialize_u128 u128 serialize_f32 f32
        serialize_f64 f64 serialize_char char serialize_str &str serialize_bytes &[u8]
    }

    fn collect_str<T: Display + ?Sized>(self, value: &T) -> Result<()> {
        FieldSer {
            sink: &mut *self.sink,
        }
        .collect_str(value)?;
        self.sink.end()
    }

    fn serialize_none(self) -> Result<()> {
        FieldSer {
            sink: &mut *self.sink,
        }
        .serialize_none()?;
        self.sink.end()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.serialize_none()
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.serialize_none()
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<()> {
        FieldSer {
            sink: &mut *self.sink,
        }
        .serialize_unit_variant(name, index, variant)?;
        self.sink.end()
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<()> {
        Err(Error::custom(
            "a record cannot be an enum variant with data",
        ))
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Fields<'s, S>> {
        Ok(Fields { sink: self.sink })
    }

    fn serialize_tuple(self, _: usize) -> Result<Fields<'s, S>> {
        Ok(Fields { sink: self.sink })
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Fields<'s, S>> {
        Ok(Fields { sink: self.sink })
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(Error::custom(
            "a record cannot be an enum variant with data",
        ))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Fields<'s, S>> {
        Ok(Fields { sink: self.sink })
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Fields<'s, S>> {
        Ok(Fields { sink: self.sink })
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(Error::custom(
            "a record cannot be an enum variant with data",
        ))
    }
}

/// The fields of a record being serialized.
struct Fields<'s, S> {
    sink: &'s mut S,
}

impl<S: FieldSink> Fields<'_, S> {
    fn value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        value.serialize(FieldSer {
            sink: &mut *self.sink,
        })
    }
}

impl<S: FieldSink> ser::SerializeSeq for Fields<'_, S> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.value(value)
    }
    fn end(self) -> Result<()> {
        self.sink.end()
    }
}

impl<S: FieldSink> ser::SerializeTuple for Fields<'_, S> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.value(value)
    }
    fn end(self) -> Result<()> {
        self.sink.end()
    }
}

impl<S: FieldSink> ser::SerializeTupleStruct for Fields<'_, S> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.value(value)
    }
    fn end(self) -> Result<()> {
        self.sink.end()
    }
}

impl<S: FieldSink> ser::SerializeMap for Fields<'_, S> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, _: &T) -> Result<()> {
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.value(value)
    }
    fn end(self) -> Result<()> {
        self.sink.end()
    }
}

impl<S: FieldSink> ser::SerializeStruct for Fields<'_, S> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, _: &'static str, value: &T) -> Result<()> {
        self.value(value)
    }
    fn end(self) -> Result<()> {
        self.sink.end()
    }
}

/// Collects a struct's field names or a map's keys; `Ok(false)` for any
/// other value (which gets no header).
struct HeaderSer<'n> {
    names: Bounded<'n>,
}

macro_rules! no_header {
    ($($m:ident $t:ty)*) => {
        $(
            fn $m(self, _: $t) -> Result<bool> {
                Ok(false)
            }
        )*
    };
}

impl<'n> ser::Serializer for HeaderSer<'n> {
    type Ok = bool;
    type Error = Error;
    type SerializeSeq = Skip;
    type SerializeTuple = Skip;
    type SerializeTupleStruct = Skip;
    type SerializeTupleVariant = Skip;
    type SerializeMap = Names<'n>;
    type SerializeStruct = Names<'n>;
    type SerializeStructVariant = Skip;

    no_header! {
        serialize_bool bool serialize_i8 i8 serialize_i16 i16 serialize_i32 i32
        serialize_i64 i64 serialize_i128 i128 serialize_u8 u8 serialize_u16 u16
        serialize_u32 u32 serialize_u64 u64 serialize_u128 u128 serialize_f32 f32
        serialize_f64 f64 serialize_char char serialize_str &str serialize_bytes &[u8]
        serialize_unit_struct &'static str
    }

    fn serialize_none(self) -> Result<bool> {
        Ok(false)
    }

    fn collect_str<T: Display + ?Sized>(self, _: &T) -> Result<bool> {
        Ok(false)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<bool> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<bool> {
        Ok(false)
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, _: &'static str) -> Result<bool> {
        Ok(false)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<bool> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<bool> {
        Ok(false)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Skip> {
        Err(no_header())
    }

    fn serialize_tuple(self, _: usize) -> Result<Skip> {
        Err(no_header())
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Skip> {
        Err(no_header())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Skip> {
        Err(no_header())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Names<'n>> {
        Ok(Names { names: self.names })
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Names<'n>> {
        Ok(Names { names: self.names })
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Skip> {
        Err(no_header())
    }
}

/// The names of a struct's fields or a map's keys, within the writer's
/// limits.
struct Names<'n> {
    names: Bounded<'n>,
}

impl ser::SerializeMap for Names<'_> {
    type Ok = bool;
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        key.serialize(FieldSer {
            sink: &mut self.names,
        })
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, _: &T) -> Result<()> {
        Ok(())
    }
    fn end(self) -> Result<bool> {
        Ok(true)
    }
}

impl ser::SerializeStruct for Names<'_> {
    type Ok = bool;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, _: &T) -> Result<()> {
        self.names.field(name.as_bytes())
    }
    fn end(self) -> Result<bool> {
        Ok(true)
    }
}

/// The header pass's private answer "this value has no names", given as
/// soon as a sequence or tuple starts (so its elements are never visited).
const NO_HEADER: &str = "\u{0}utilify-csv: no header";

fn no_header() -> Error {
    Error::new(ErrorKind::Serialize {
        message: NO_HEADER.into(),
    })
}

fn is_no_header(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::Serialize { message } if message == NO_HEADER)
}

/// A value that gets no header (its compound methods are never reached:
/// the header pass stops when they start).
struct Skip;

macro_rules! skip {
    ($($t:ident $m:ident ($($arg:ty),*))*) => {
        $(
            impl ser::$t for Skip {
                type Ok = bool;
                type Error = Error;
                fn $m<T: Serialize + ?Sized>(&mut self, $(_: $arg,)* _: &T) -> Result<()> {
                    Ok(())
                }
                fn end(self) -> Result<bool> {
                    Ok(false)
                }
            }
        )*
    };
}

skip! {
    SerializeSeq serialize_element ()
    SerializeTuple serialize_element ()
    SerializeTupleStruct serialize_field ()
    SerializeTupleVariant serialize_field ()
    SerializeStructVariant serialize_field (&'static str)
}

/// A serde serializer for a whole CSV document over a [`Writer`]: a
/// sequence (or tuple) of records, each serialized as
/// [`Writer::serialize`] does, or a single struct, map or scalar as one
/// record. With [`has_headers`](crate::WriteOptions::has_headers) the first
/// struct or map also writes its field names as a header.
///
/// The caller's `Serialize` runs synchronously: the writer's limits bound
/// what is accepted and emitted, not the work it does.
///
/// Memory: within the [`Writer`]'s bound (at most 8 KiB + 6 × `L` + 24 ×
/// `N` bytes of content, `L` = `max_record_len`, `N` the fields of the
/// header, capacity at most twice the content), which counts a document
/// struct or map gathered (names and fields) before it is written.
///
/// ```
/// use serde::Serialize;
/// use utilify_csv::{Serializer, Writer};
///
/// #[derive(Serialize)]
/// struct Row {
///     id: u32,
///     ok: bool,
/// }
/// let mut w = Writer::from_writer(Vec::new());
/// vec![Row { id: 1, ok: true }, Row { id: 2, ok: false }].serialize(Serializer::new(&mut w))?;
/// assert_eq!(w.into_inner()?, b"id,ok\r\n1,true\r\n2,false\r\n");
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug)]
pub struct Serializer<'w, W: Output> {
    writer: &'w mut Writer<W>,
}

impl<'w, W: Output> Serializer<'w, W> {
    /// A serializer writing to `writer`.
    pub fn new(writer: &'w mut Writer<W>) -> Self {
        Serializer { writer }
    }

    fn record<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.writer.serialize(value)
    }

    /// An unsupported document shape: a sticky error, like any other.
    fn variant_with_data(&mut self) -> Error {
        let e = Error::custom("a CSV document cannot be an enum variant with data")
            .with_position(self.writer.core.position());
        self.writer.core.fail(e)
    }

    /// Every entry point first: the stored data error, then a record left
    /// open by `write_field` (a document record must start a record), all
    /// before anything is visited or `Ok` is returned.
    fn enter(&mut self) -> Result<()> {
        self.writer.core.check()?;
        if self.writer.core.in_record() {
            let e = Error::custom("a record is already open")
                .with_position(self.writer.core.position());
            return Err(self.writer.core.fail(e));
        }
        Ok(())
    }
}

macro_rules! one_record {
    ($($m:ident $t:ty)*) => {
        $(
            fn $m(mut self, v: $t) -> Result<()> {
                self.enter()?;
                self.record(&v)
            }
        )*
    };
}

/// Every method of the document serializer starts with
/// `Serializer::enter`: the stored error first, then an open record,
/// before any payload is visited, any shape is refused or `Ok` returned.
impl<'w, W: Output> ser::Serializer for Serializer<'w, W> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = DocSeq<'w, W>;
    type SerializeTuple = DocSeq<'w, W>;
    type SerializeTupleStruct = DocSeq<'w, W>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = DocRecord<'w, W>;
    type SerializeStruct = DocRecord<'w, W>;
    type SerializeStructVariant = Impossible<(), Error>;

    one_record! {
        serialize_bool bool serialize_i8 i8 serialize_i16 i16 serialize_i32 i32
        serialize_i64 i64 serialize_i128 i128 serialize_u8 u8 serialize_u16 u16
        serialize_u32 u32 serialize_u64 u64 serialize_u128 u128 serialize_f32 f32
        serialize_f64 f64 serialize_char char serialize_str &str
    }

    fn serialize_bytes(mut self, v: &[u8]) -> Result<()> {
        self.enter()?;
        self.record(&Bytes(v))
    }

    fn collect_str<T: Display + ?Sized>(mut self, value: &T) -> Result<()> {
        self.enter()?;
        self.record(&Collect(value))
    }

    /// Nothing: an empty document.
    fn serialize_none(mut self) -> Result<()> {
        self.enter()
    }

    fn serialize_some<T: Serialize + ?Sized>(mut self, value: &T) -> Result<()> {
        self.enter()?;
        value.serialize(self)
    }

    /// Nothing: an empty document.
    fn serialize_unit(mut self) -> Result<()> {
        self.enter()
    }

    fn serialize_unit_struct(mut self, _: &'static str) -> Result<()> {
        self.enter()
    }

    fn serialize_unit_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<()> {
        self.enter()?;
        self.record(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        mut self,
        _: &'static str,
        value: &T,
    ) -> Result<()> {
        self.enter()?;
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<()> {
        self.enter()?;
        Err(self.variant_with_data())
    }

    fn serialize_seq(mut self, _: Option<usize>) -> Result<DocSeq<'w, W>> {
        self.enter()?;
        Ok(DocSeq {
            writer: self.writer,
        })
    }

    fn serialize_tuple(mut self, _: usize) -> Result<DocSeq<'w, W>> {
        self.enter()?;
        Ok(DocSeq {
            writer: self.writer,
        })
    }

    fn serialize_tuple_struct(mut self, _: &'static str, _: usize) -> Result<DocSeq<'w, W>> {
        self.enter()?;
        Ok(DocSeq {
            writer: self.writer,
        })
    }

    fn serialize_tuple_variant(
        mut self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        self.enter()?;
        Err(self.variant_with_data())
    }

    fn serialize_map(mut self, _: Option<usize>) -> Result<DocRecord<'w, W>> {
        self.enter()?;
        Ok(DocRecord::new(self.writer))
    }

    fn serialize_struct(mut self, _: &'static str, _: usize) -> Result<DocRecord<'w, W>> {
        self.enter()?;
        Ok(DocRecord::new(self.writer))
    }

    fn serialize_struct_variant(
        mut self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        self.enter()?;
        Err(self.variant_with_data())
    }
}

/// A `Display` value serialized with `collect_str` (bounded formatting).
struct Collect<'a, T: ?Sized>(&'a T);

impl<T: Display + ?Sized> Serialize for Collect<'_, T> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        s.collect_str(self.0)
    }
}

struct Bytes<'a>(&'a [u8]);

impl Serialize for Bytes<'_> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

/// The records of a document being serialized.
#[derive(Debug)]
pub struct DocSeq<'w, W: Output> {
    writer: &'w mut Writer<W>,
}

impl<W: Output> ser::SerializeSeq for DocSeq<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.writer.core.check()?;
        self.writer.serialize(value)
    }
    /// The writer's stored error, if any record of the document failed.
    fn end(self) -> Result<()> {
        self.writer.core.check()
    }
}

impl<W: Output> ser::SerializeTuple for DocSeq<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.writer.core.check()?;
        self.writer.serialize(value)
    }
    /// The writer's stored error, if any record of the document failed.
    fn end(self) -> Result<()> {
        self.writer.core.check()
    }
}

impl<W: Output> ser::SerializeTupleStruct for DocSeq<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.writer.core.check()?;
        self.writer.serialize(value)
    }
    /// The writer's stored error, if any record of the document failed.
    fn end(self) -> Result<()> {
        self.writer.core.check()
    }
}

/// A document that is one struct or map: its names and fields are
/// gathered (memory: one record), then written.
#[derive(Debug)]
pub struct DocRecord<'w, W: Output> {
    writer: &'w mut Writer<W>,
    /// Whether the names are needed: to write the header, or to check
    /// them against it (as for `Writer::serialize`). Without, names are
    /// not gathered and do not count against the record limit.
    want_names: bool,
    names: ByteRecord,
    fields: ByteRecord,
}

impl<'w, W: Output> DocRecord<'w, W> {
    fn new(writer: &'w mut Writer<W>) -> Self {
        let want_names = !writer.core.header_done || writer.core.names.is_some();
        DocRecord {
            writer,
            want_names,
            names: ByteRecord::new(),
            fields: ByteRecord::new(),
        }
    }

    /// Gathers one name or field: the stored error first; a failure is
    /// stored in the writer (with its position), so the document's end, and
    /// every later call, return it.
    fn gather(
        &mut self,
        f: impl FnOnce(&mut ByteRecord, &mut ByteRecord, &WriterCore) -> Result<()>,
    ) -> Result<()> {
        self.writer.core.check()?;
        let r = f(&mut self.names, &mut self.fields, &self.writer.core);
        r.map_err(|e| {
            let e = match e.position() {
                Some(_) => e,
                None => e.with_position(self.writer.core.position()),
            };
            self.writer.core.fail(e)
        })
    }

    fn finish(self) -> Result<()> {
        let w = self.writer;
        w.core.check()?;
        if w.core.in_record() {
            let e = Error::custom("a record is already open").with_position(w.core.position());
            return Err(w.core.fail(e));
        }
        // Deliver earlier output before accepting this record.
        w.drain()?;
        if !w.core.header_done {
            w.core.header_done = true;
            w.core.record(&mut w.buf, self.names.iter())?;
            w.core.names = Some(self.names);
        } else if let Some(header) = &w.core.names {
            if *header != self.names {
                let e = Error::custom("the field names differ from the header's")
                    .with_position(w.core.position());
                return Err(w.core.fail(e));
            }
        }
        w.core.record(&mut w.buf, self.fields.iter())?;
        w.maybe_flush()
    }
}

impl<W: Output> ser::SerializeMap for DocRecord<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        if !self.want_names {
            return self.writer.core.check();
        }
        self.gather(|names, _, core| {
            key.serialize(FieldSer {
                sink: &mut Bounded::new(names, core),
            })
        })
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.gather(|_, fields, core| {
            value.serialize(FieldSer {
                sink: &mut Bounded::new(fields, core),
            })
        })
    }
    fn serialize_entry<K: Serialize + ?Sized, V: Serialize + ?Sized>(
        &mut self,
        key: &K,
        value: &V,
    ) -> Result<()> {
        ser::SerializeMap::serialize_key(self, key)?;
        ser::SerializeMap::serialize_value(self, value)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output> ser::SerializeStruct for DocRecord<'_, W> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        name: &'static str,
        value: &T,
    ) -> Result<()> {
        let want_names = self.want_names;
        self.gather(|names, fields, core| {
            if want_names {
                Bounded::new(names, core).field(name.as_bytes())?;
            }
            value.serialize(FieldSer {
                sink: &mut Bounded::new(fields, core),
            })
        })
    }
    fn skip_field(&mut self, _: &'static str) -> Result<()> {
        self.writer.core.check()
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}

/// Serializes `value` (a sequence of records, or one struct, map or
/// scalar) as RFC 4180 CSV ([`WriteOptions::RFC4180`](crate::WriteOptions::RFC4180), with a header from
/// the first record's field names).
///
/// ```
/// #[derive(serde::Serialize)]
/// struct Row<'a> {
///     city: &'a str,
///     pop: u64,
/// }
/// let csv = utilify_csv::to_string(&[Row { city: "Oslo", pop: 709_037 }])?;
/// assert_eq!(csv, "city,pop\r\nOslo,709037\r\n");
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    let bytes = to_vec(value)?;
    String::from_utf8(bytes).map_err(|_| Error::new(crate::ErrorKind::InvalidUtf8))
}

/// Serializes `value` as CSV bytes (see [`to_string`]).
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    let mut w = Writer::from_writer(Vec::new());
    value.serialize(Serializer::new(&mut w))?;
    w.into_inner().map_err(Error::from)
}

/// Serializes `value` as CSV to a writer (see [`to_string`]), through an
/// 8 KiB buffer.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn to_writer<W: std::io::Write, T: Serialize + ?Sized>(writer: W, value: &T) -> Result<()> {
    let mut w = Writer::from_writer(writer);
    value.serialize(Serializer::new(&mut w))?;
    w.flush()
}
