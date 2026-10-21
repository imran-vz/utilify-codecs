//! The private serde protocol between this crate's value types and its own
//! serializer (LIBRARY_STANDARD "private serde protocols").
//!
//! Each type that needs special treatment serialises as a newtype struct
//! with one fixed reserved name (`$utilify_asn1::...`) around an ordinary
//! payload that carries every piece of metadata as data:
//!
//! | Name | Payload |
//! |---|---|
//! | `$utilify_asn1::Integer` | bytes: the contents octets |
//! | `$utilify_asn1::Real` | bytes: the contents octets |
//! | `$utilify_asn1::Enumerated` | `i64` |
//! | `$utilify_asn1::RawElement` | bytes: one complete encoding |
//! | `$utilify_asn1::Oid` | `(bool relative, bytes contents)` |
//! | `$utilify_asn1::Time` | `(u8 tag number, bytes contents)` |
//! | `$utilify_asn1::BitString` | `(u8 unused bits, bytes)` |
//! | `$utilify_asn1::CharString` | `(u8 tag number, str text)` |
//! | `$utilify_asn1::SetOf` | a sequence |
//! | `$utilify_asn1::Explicit` / `Implicit` | `(u8 class, u64 tag number, value)` |
//!
//! Foreign formats see the newtype and its payload, so the value round-trips
//! through them. This crate's serializer recognises the name, checks that
//! the payload has exactly this shape (anything else is an error before
//! anything is written), and keeps the protocol's state inside that one
//! payload.

use ::serde::ser::{self, Impossible, Serialize};

use super::ser::{Compound, Serializer};
use crate::encoder::Output;
use crate::error::{Error, ErrorKind, Result};
use crate::tag::{Class, Tag, universal};
use crate::types::integer::Integer;
use crate::types::strings::StringType;

/// The reserved names.
pub(crate) mod names {
    pub(crate) const INTEGER: &str = "$utilify_asn1::Integer";
    pub(crate) const REAL: &str = "$utilify_asn1::Real";
    pub(crate) const ENUMERATED: &str = "$utilify_asn1::Enumerated";
    pub(crate) const RAW: &str = "$utilify_asn1::RawElement";
    pub(crate) const OID: &str = "$utilify_asn1::Oid";
    pub(crate) const TIME: &str = "$utilify_asn1::Time";
    pub(crate) const BIT_STRING: &str = "$utilify_asn1::BitString";
    pub(crate) const CHAR_STRING: &str = "$utilify_asn1::CharString";
    pub(crate) const SET_OF: &str = "$utilify_asn1::SetOf";
    pub(crate) const EXPLICIT: &str = "$utilify_asn1::Explicit";
    pub(crate) const IMPLICIT: &str = "$utilify_asn1::Implicit";
    /// Deserialization only: the value of an absent tagged component.
    pub(crate) const ABSENT: &str = "$utilify_asn1::Absent";

    /// The reserved prefix: no other type may use it.
    pub(crate) const PREFIX: &str = "$utilify_asn1::";
}

/// Which protocol a reserved name selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Proto {
    Integer,
    Real,
    Enumerated,
    Raw,
    Oid,
    Time,
    Bits,
    Text,
    SetOf,
    Explicit,
    Implicit,
}

impl Proto {
    pub(crate) fn from_name(name: &str) -> Option<Proto> {
        Some(match name {
            names::INTEGER => Proto::Integer,
            names::REAL => Proto::Real,
            names::ENUMERATED => Proto::Enumerated,
            names::RAW => Proto::Raw,
            names::OID => Proto::Oid,
            names::TIME => Proto::Time,
            names::BIT_STRING => Proto::Bits,
            names::CHAR_STRING => Proto::Text,
            names::SET_OF => Proto::SetOf,
            names::EXPLICIT => Proto::Explicit,
            names::IMPLICIT => Proto::Implicit,
            _ => return None,
        })
    }

    fn arity(self) -> Option<usize> {
        match self {
            Proto::Oid | Proto::Time | Proto::Bits | Proto::Text => Some(2),
            Proto::Explicit | Proto::Implicit => Some(3),
            _ => None,
        }
    }
}

fn shape() -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        None,
        "a type using a reserved $utilify_asn1:: name sent a payload of the wrong shape",
    )
}

/// Generates the methods of `ser::Serializer` that reject their input.
macro_rules! reject {
    ($ok:ty; $($m:ident($t:ty))*) => {$(
        fn $m(self, _: $t) -> Result<$ok> {
            Err(shape())
        }
    )*};
}

macro_rules! reject_compound {
    ($ok:ty) => {
        fn serialize_none(self) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_unit(self) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_unit_struct(self, _: &'static str) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_unit_variant(self, _: &'static str, _: u32, _: &'static str) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_newtype_struct<T: Serialize + ?Sized>(
            self,
            _: &'static str,
            _: &T,
        ) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_newtype_variant<T: Serialize + ?Sized>(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: &T,
        ) -> Result<$ok> {
            Err(shape())
        }
        fn serialize_tuple_struct(
            self,
            _: &'static str,
            _: usize,
        ) -> Result<Impossible<$ok, Error>> {
            Err(shape())
        }
        fn serialize_tuple_variant(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: usize,
        ) -> Result<Impossible<$ok, Error>> {
            Err(shape())
        }
        fn serialize_map(self, _: Option<usize>) -> Result<Impossible<$ok, Error>> {
            Err(shape())
        }
        fn serialize_struct(self, _: &'static str, _: usize) -> Result<Impossible<$ok, Error>> {
            Err(shape())
        }
        fn serialize_struct_variant(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: usize,
        ) -> Result<Impossible<$ok, Error>> {
            Err(shape())
        }
    };
}

/// The payload of a reserved newtype, handed to this crate's serializer.
pub(crate) struct Payload<'a, 'e, O: Output> {
    pub(crate) ser: &'a mut Serializer<'e, O>,
    pub(crate) proto: Proto,
}

impl<'a, 'e, O: Output> ser::Serializer for Payload<'a, 'e, O> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, 'e, O>;
    type SerializeTuple = ProtoTuple<'a, 'e, O>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Impossible<(), Error>;
    type SerializeStructVariant = Impossible<(), Error>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        let number = match self.proto {
            Proto::Integer => universal::INTEGER,
            Proto::Real => universal::REAL,
            Proto::Raw => {
                self.ser.enter();
                return self.ser.enc.raw(v);
            }
            _ => return Err(shape()),
        };
        self.ser.enter();
        self.ser.enc.universal_value(number, v)
    }

    fn serialize_i64(self, v: i64) -> Result<()> {
        if self.proto != Proto::Enumerated {
            return Err(shape());
        }
        self.ser.enter();
        self.ser.enc.enumerated(Integer::from(v))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Compound<'a, 'e, O>> {
        if self.proto != Proto::SetOf {
            return Err(shape());
        }
        self.ser.start_set_of(len)
    }

    fn serialize_tuple(self, len: usize) -> Result<ProtoTuple<'a, 'e, O>> {
        if self.proto.arity() != Some(len) {
            return Err(shape());
        }
        let checkpoint = self.ser.enc.checkpoint();
        Ok(ProtoTuple {
            ser: self.ser,
            proto: self.proto,
            index: 0,
            scalars: [0; 2],
            checkpoint,
            staged: None,
            open_tag: None,
        })
    }

    reject!((); serialize_bool(bool) serialize_i8(i8) serialize_i16(i16) serialize_i32(i32)
        serialize_u8(u8) serialize_u16(u16) serialize_u32(u32) serialize_u64(u64)
        serialize_f32(f32) serialize_f64(f64) serialize_char(char) serialize_str(&str));
    reject_compound!(());
}

/// The fields of a tuple payload.
pub(crate) struct ProtoTuple<'a, 'e, O: Output> {
    ser: &'a mut Serializer<'e, O>,
    proto: Proto,
    index: usize,
    scalars: [u64; 2],
    /// The encoder before the payload: restored on any error.
    checkpoint: crate::encoder::Checkpoint,
    /// OBJECT IDENTIFIER / time contents, written at `end` once the payload
    /// is complete (they are small).
    staged: Option<(u64, alloc::vec::Vec<u8>)>,
    /// An EXPLICIT (`true`) or IMPLICIT tagging payload whose value is
    /// written, finished at `end`.
    open_tag: Option<bool>,
}

impl<O: Output> ProtoTuple<'_, '_, O> {
    /// The exact type of scalar field `i`.
    fn scalar_kind(&self, i: usize) -> ScalarKind {
        match (self.proto, i) {
            (Proto::Oid, 0) => ScalarKind::Bool,
            (Proto::Explicit | Proto::Implicit, 1) => ScalarKind::U64,
            _ => ScalarKind::U8,
        }
    }

    fn fail(&mut self, e: Error) -> Error {
        self.ser.enc.rollback(&self.checkpoint);
        e
    }
}

impl<O: Output> ser::SerializeTuple for ProtoTuple<'_, '_, O> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        match self.element(value) {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fail(e)),
        }
    }

    /// The payload is complete: check the field count, then commit.
    fn end(mut self) -> Result<()> {
        if Some(self.index) != self.proto.arity() {
            return Err(self.fail(shape()));
        }
        if let Some((number, contents)) = self.staged.take() {
            self.ser.enter();
            if let Err(e) = self.ser.enc.universal_value(number, &contents) {
                return Err(self.fail(e));
            }
        }
        if let Some(explicit) = self.open_tag.take() {
            if let Err(e) = self.ser.finish_tagged(explicit) {
                return Err(self.fail(e));
            }
        }
        Ok(())
    }
}

impl<O: Output> ProtoTuple<'_, '_, O> {
    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let i = self.index;
        self.index += 1;
        let last = self.proto.arity().map_or(0, |n| n - 1);
        if i < last {
            self.scalars[i] = value.serialize(Scalar(self.scalar_kind(i)))?;
            return Ok(());
        }
        if i != last {
            return Err(shape());
        }
        let [a, b] = self.scalars;
        match self.proto {
            Proto::Oid => {
                let number = if a != 0 {
                    universal::RELATIVE_OID
                } else {
                    universal::OBJECT_IDENTIFIER
                };
                self.staged = Some((
                    number,
                    value.serialize(Staged {
                        enc: &*self.ser.enc,
                        number,
                    })?,
                ));
                Ok(())
            }
            Proto::Time => {
                if a != universal::UTC_TIME && a != universal::GENERALIZED_TIME {
                    return Err(shape());
                }
                self.staged = Some((
                    a,
                    value.serialize(Staged {
                        enc: &*self.ser.enc,
                        number: a,
                    })?,
                ));
                Ok(())
            }
            Proto::Bits => {
                let unused = u8::try_from(a).map_err(|_| shape())?;
                value.serialize(Leaf {
                    ser: &mut *self.ser,
                    act: LeafAct::Bits(unused),
                })
            }
            Proto::Text => {
                let kind = StringType::from_tag_number(a).ok_or_else(shape)?;
                value.serialize(Leaf {
                    ser: &mut *self.ser,
                    act: LeafAct::Text(kind),
                })
            }
            Proto::Explicit | Proto::Implicit => {
                let class = match a {
                    0 => Class::Universal,
                    1 => Class::Application,
                    2 => Class::ContextSpecific,
                    3 => Class::Private,
                    _ => return Err(shape()),
                };
                let tag = Tag::new(class, true, b);
                let explicit = self.proto == Proto::Explicit;
                let mut c = self.ser.start_tagged(tag, explicit)?;
                self.open_tag = Some(explicit);
                c.field(value)
            }
            _ => Err(shape()),
        }
    }
}

/// The exact type a scalar field must have.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Bool,
    U8,
    U64,
}

/// Captures a scalar field of a payload, of exactly the expected type.
struct Scalar(ScalarKind);

impl ser::Serializer for Scalar {
    type Ok = u64;
    type Error = Error;
    type SerializeSeq = Impossible<u64, Error>;
    type SerializeTuple = Impossible<u64, Error>;
    type SerializeTupleStruct = Impossible<u64, Error>;
    type SerializeTupleVariant = Impossible<u64, Error>;
    type SerializeMap = Impossible<u64, Error>;
    type SerializeStruct = Impossible<u64, Error>;
    type SerializeStructVariant = Impossible<u64, Error>;

    fn is_human_readable(&self) -> bool {
        false
    }
    fn serialize_bool(self, v: bool) -> Result<u64> {
        if self.0 != ScalarKind::Bool {
            return Err(shape());
        }
        Ok(u64::from(v))
    }
    fn serialize_u8(self, v: u8) -> Result<u64> {
        if self.0 != ScalarKind::U8 {
            return Err(shape());
        }
        Ok(u64::from(v))
    }
    fn serialize_u64(self, v: u64) -> Result<u64> {
        if self.0 != ScalarKind::U64 {
            return Err(shape());
        }
        Ok(v)
    }
    reject!(u64; serialize_u16(u16) serialize_u32(u32)
        serialize_i8(i8) serialize_i16(i16) serialize_i32(i32) serialize_i64(i64)
        serialize_f32(f32) serialize_f64(f64) serialize_char(char) serialize_str(&str)
        serialize_bytes(&[u8]));
    fn serialize_seq(self, _: Option<usize>) -> Result<Impossible<u64, Error>> {
        Err(shape())
    }
    fn serialize_tuple(self, _: usize) -> Result<Impossible<u64, Error>> {
        Err(shape())
    }
    reject_compound!(u64);
}

#[derive(Clone, Copy)]
enum LeafAct {
    Bits(u8),
    Text(StringType),
}

/// The most contents octets an OBJECT IDENTIFIER / RELATIVE-OID or time
/// value may have when staged by the serde protocol (64 KiB, far beyond any
/// real value; time values have this limit everywhere).
pub(crate) const MAX_STAGED_LEN: usize = 64 * 1024;

/// Captures the bytes field of a small payload, to write at its end: checks
/// the limit and validates the borrowed contents before copying them.
struct Staged<'a, O: Output> {
    enc: &'a crate::encoder::Encoder<O>,
    number: u64,
}

impl<O: Output> ser::Serializer for Staged<'_, O> {
    type Ok = alloc::vec::Vec<u8>;
    type Error = Error;
    type SerializeSeq = Impossible<alloc::vec::Vec<u8>, Error>;
    type SerializeTuple = Impossible<alloc::vec::Vec<u8>, Error>;
    type SerializeTupleStruct = Impossible<alloc::vec::Vec<u8>, Error>;
    type SerializeTupleVariant = Impossible<alloc::vec::Vec<u8>, Error>;
    type SerializeMap = Impossible<alloc::vec::Vec<u8>, Error>;
    type SerializeStruct = Impossible<alloc::vec::Vec<u8>, Error>;
    type SerializeStructVariant = Impossible<alloc::vec::Vec<u8>, Error>;

    fn is_human_readable(&self) -> bool {
        false
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<alloc::vec::Vec<u8>> {
        if v.len() > MAX_STAGED_LEN {
            return Err(Error::new(
                ErrorKind::LengthLimit,
                None,
                "serde OBJECT IDENTIFIER and time contents are limited to 64 KiB",
            ));
        }
        self.enc.check_universal(self.number, v)?;
        Ok(v.to_vec())
    }
    reject!(alloc::vec::Vec<u8>; serialize_bool(bool) serialize_i8(i8) serialize_i16(i16)
        serialize_i32(i32) serialize_i64(i64) serialize_u8(u8) serialize_u16(u16)
        serialize_u32(u32) serialize_u64(u64) serialize_f32(f32) serialize_f64(f64)
        serialize_char(char) serialize_str(&str));
    fn serialize_seq(self, _: Option<usize>) -> Result<Impossible<alloc::vec::Vec<u8>, Error>> {
        Err(shape())
    }
    fn serialize_tuple(self, _: usize) -> Result<Impossible<alloc::vec::Vec<u8>, Error>> {
        Err(shape())
    }
    reject_compound!(alloc::vec::Vec<u8>);
}

/// The data field of a payload: written straight to the encoder, borrowed.
struct Leaf<'a, 'e, O: Output> {
    ser: &'a mut Serializer<'e, O>,
    act: LeafAct,
}

impl<O: Output> ser::Serializer for Leaf<'_, '_, O> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Impossible<(), Error>;
    type SerializeTuple = Impossible<(), Error>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Impossible<(), Error>;
    type SerializeStructVariant = Impossible<(), Error>;

    fn is_human_readable(&self) -> bool {
        false
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        self.ser.enter();
        match self.act {
            LeafAct::Bits(u) => self.ser.enc.bits(u, v),
            LeafAct::Text(_) => Err(shape()),
        }
    }
    fn serialize_str(self, v: &str) -> Result<()> {
        match self.act {
            LeafAct::Text(kind) => {
                self.ser.enter();
                self.ser.enc.text(kind, v)
            }
            _ => Err(shape()),
        }
    }
    reject!((); serialize_bool(bool) serialize_i8(i8) serialize_i16(i16) serialize_i32(i32)
        serialize_i64(i64) serialize_u8(u8) serialize_u16(u16) serialize_u32(u32)
        serialize_u64(u64) serialize_f32(f32) serialize_f64(f64) serialize_char(char));
    fn serialize_seq(self, _: Option<usize>) -> Result<Impossible<(), Error>> {
        Err(shape())
    }
    fn serialize_tuple(self, _: usize) -> Result<Impossible<(), Error>> {
        Err(shape())
    }
    reject_compound!(());
}
