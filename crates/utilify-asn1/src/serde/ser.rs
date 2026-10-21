//! The serde serializer, on top of [`Encoder`].

use alloc::vec::Vec;

use ::serde::ser::{self, Serialize};

use super::proto::{self, Payload, Proto};
use crate::encoder::{EncodeOptions, Encoder, Output};
use crate::error::{Error, ErrorKind, Result};
use crate::tag::Tag;
use crate::types::integer::Integer;
use crate::types::strings::StringType;

/// Serialise `value` as DER.
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    to_vec_with(value, EncodeOptions::der())
}

/// Serialise `value` under `options` (DER, CER or BER).
pub fn to_vec_with<T: Serialize + ?Sized>(value: &T, options: EncodeOptions) -> Result<Vec<u8>> {
    let mut enc = Encoder::new(options);
    value.serialize(&mut Serializer::new(&mut enc))?;
    nothing_written(&enc)?;
    enc.finish()
}

/// Serialise `value` as DER into `writer`.
#[cfg(feature = "std")]
pub fn to_writer<W: std::io::Write, T: Serialize + ?Sized>(writer: W, value: &T) -> Result<()> {
    to_writer_with(writer, value, EncodeOptions::der())
}

/// Serialise `value` under `options` into `writer`. Under CER and
/// indefinite-length BER the output streams as it is produced.
#[cfg(feature = "std")]
pub fn to_writer_with<W: std::io::Write, T: Serialize + ?Sized>(
    writer: W,
    value: &T,
    options: EncodeOptions,
) -> Result<()> {
    let mut enc = Encoder::with_output(crate::encoder::IoOutput(writer), options);
    value.serialize(&mut Serializer::new(&mut enc))?;
    nothing_written(&enc)?;
    enc.finish()?;
    Ok(())
}

/// The serde serializer: writes through an [`Encoder`], so the encoder's
/// rules and limits apply. See the [module docs](crate::serde) for the
/// mapping.
///
/// **Errors.** A value with a reserved `$utilify_asn1::` name is one step:
/// its payload's shape and field count are checked, small payloads are
/// written only once complete, and on any error the encoder's frames,
/// pending tags and this serializer's state are restored, so nothing of the
/// value is written. One case cannot be undone: `BitString` and `CharString`
/// contents stream as the payload's final field, so a payload that declares
/// two fields and then sends a third (breaking serde's tuple contract) is
/// detected only after the contents were written. If those bytes already
/// reached the output (top-level values, and under CER or indefinite BER
/// also values inside constructed elements), the encoder is poisoned and
/// returns errors from then on; nothing is silently corrupted. The same
/// holds for a user `Serialize` that fails after part of its value went
/// out.
#[derive(Debug)]
pub struct Serializer<'e, O: Output = Vec<u8>> {
    pub(super) enc: &'e mut Encoder<O>,
    /// The value being serialised is directly inside a tagging wrapper.
    in_wrapper: bool,
    /// `serialize_none` was called directly inside a tagging wrapper.
    wrapper_none: bool,
    /// `serialize_none` was called outside any tagging wrapper.
    untagged_none: bool,
}

impl<'e, O: Output> Serializer<'e, O> {
    /// A serializer writing to `encoder`.
    pub fn new(encoder: &'e mut Encoder<O>) -> Serializer<'e, O> {
        Serializer {
            enc: encoder,
            in_wrapper: false,
            wrapper_none: false,
            untagged_none: false,
        }
    }

    /// Clear the per-value flags at the start of a value.
    pub(super) fn enter(&mut self) {
        self.in_wrapper = false;
    }

    fn integer(&mut self, i: Integer<'_>) -> Result<()> {
        self.enter();
        self.enc.integer(i)
    }

    fn written(&self) -> u64 {
        self.enc.written()
    }
}

/// An absent value (`None`) at the top level has no encoding.
fn nothing_written<O: Output>(enc: &Encoder<O>) -> Result<()> {
    if enc.written() == 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            None,
            "the value has no encoding (an absent OPTIONAL at the top level)",
        ));
    }
    Ok(())
}

fn unsupported(what: &'static str) -> Error {
    Error::new(ErrorKind::Unsupported, None, what)
}

/// A compound value being written: what to do at the end.
#[derive(Debug)]
pub struct Compound<'a, 'e, O: Output> {
    ser: &'a mut Serializer<'e, O>,
    kind: CompoundKind,
    /// An untagged OPTIONAL component was absent.
    absent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CompoundKind {
    /// Ends one constructed element per count.
    Constructed(u8),
    /// A sequence of elements (SEQUENCE OF / SET OF).
    Elements,
    /// `[N] EXPLICIT`: the frame was begun; cancel it if the value is absent.
    Explicit,
    /// `[N] IMPLICIT`: the tag is pending on the encoder.
    Implicit,
}

impl<'a, 'e, O: Output> Compound<'a, 'e, O> {
    pub(super) fn field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        match self.kind {
            CompoundKind::Explicit | CompoundKind::Implicit => {
                self.ser.in_wrapper = true;
                self.ser.wrapper_none = false;
                let r = value.serialize(&mut *self.ser);
                self.ser.in_wrapper = false;
                r
            }
            CompoundKind::Elements => {
                let before = self.ser.written();
                self.ser.untagged_none = false;
                value.serialize(&mut *self.ser)?;
                self.ser.untagged_none = false;
                if self.ser.written() == before {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        None,
                        "every SEQUENCE OF / SET OF element must have an encoding (absent value in a collection)",
                    ));
                }
                Ok(())
            }
            CompoundKind::Constructed(_) => {
                let before = self.ser.written();
                self.ser.untagged_none = false;
                value.serialize(&mut *self.ser)?;
                let wrote = self.ser.written() != before;
                if wrote && self.absent {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        None,
                        "an absent untagged OPTIONAL component followed by a present one cannot be decoded; tag it with Explicit or Implicit",
                    ));
                }
                if !wrote && self.ser.untagged_none {
                    self.absent = true;
                }
                self.ser.untagged_none = false;
                Ok(())
            }
        }
    }

    pub(super) fn finish(self) -> Result<()> {
        // A nested value's absence never leaks to the enclosing one.
        self.ser.untagged_none = false;
        match self.kind {
            CompoundKind::Constructed(n) => {
                for _ in 0..n {
                    self.ser.enc.end()?;
                }
                Ok(())
            }
            CompoundKind::Elements => self.ser.enc.end(),
            CompoundKind::Explicit => {
                // X.690 8.14.3: an EXPLICIT tag wraps a complete encoding;
                // with nothing inside, the component is absent.
                self.ser.wrapper_none = false;
                if self.ser.enc.top_is_empty() {
                    self.ser.enc.cancel()
                } else {
                    self.ser.enc.end()
                }
            }
            CompoundKind::Implicit => {
                if self.ser.wrapper_none {
                    self.ser.wrapper_none = false;
                    self.ser.enc.clear_implicit();
                }
                Ok(())
            }
        }
    }
}

impl<'a, 'e, O: Output> ser::Serializer for &'a mut Serializer<'e, O> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, 'e, O>;
    type SerializeTuple = Compound<'a, 'e, O>;
    type SerializeTupleStruct = Compound<'a, 'e, O>;
    type SerializeTupleVariant = Compound<'a, 'e, O>;
    type SerializeMap = ser::Impossible<(), Error>;
    type SerializeStruct = Compound<'a, 'e, O>;
    type SerializeStructVariant = Compound<'a, 'e, O>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, v: bool) -> Result<()> {
        self.enter();
        self.enc.boolean(v)
    }
    fn serialize_i8(self, v: i8) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_i16(self, v: i16) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_i32(self, v: i32) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_i64(self, v: i64) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_i128(self, v: i128) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_u8(self, v: u8) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_u16(self, v: u16) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_u32(self, v: u32) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_u64(self, v: u64) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_u128(self, v: u128) -> Result<()> {
        self.integer(Integer::from(v))
    }
    fn serialize_f32(self, v: f32) -> Result<()> {
        self.enter();
        self.enc.real(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Result<()> {
        self.enter();
        self.enc.real(v)
    }
    fn serialize_char(self, v: char) -> Result<()> {
        let mut buf = [0u8; 4];
        self.serialize_str(v.encode_utf8(&mut buf))
    }
    fn serialize_str(self, v: &str) -> Result<()> {
        self.enter();
        self.enc.string(StringType::Utf8, v)
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        self.enter();
        self.enc.octet_string(v)
    }
    fn serialize_none(self) -> Result<()> {
        if core::mem::take(&mut self.in_wrapper) {
            self.wrapper_none = true;
        } else {
            self.untagged_none = true;
        }
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<()> {
        self.enter();
        self.enc.null()
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        index: u32,
        _variant: &'static str,
    ) -> Result<()> {
        self.enter();
        self.choice_tag()?;
        self.enc.enumerated(index)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<()> {
        if name.starts_with(proto::names::PREFIX) {
            // The private protocol: the payload's shape is checked, and its
            // state lives only in this call.
            let Some(p) = Proto::from_name(name) else {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    None,
                    "the $utilify_asn1:: newtype name prefix is reserved",
                ));
            };
            // The whole payload is one step: on any failure the encoder
            // (frames, pending tags) and these flags go back to how they
            // were (or the encoder is poisoned if bytes already went out).
            let cp = self.enc.checkpoint();
            let flags = (self.in_wrapper, self.wrapper_none, self.untagged_none);
            let r = value.serialize(Payload {
                ser: &mut *self,
                proto: p,
            });
            if r.is_err() {
                self.enc.rollback(&cp);
                (self.in_wrapper, self.wrapper_none, self.untagged_none) = flags;
            }
            return r;
        }
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        index: u32,
        _variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.enter();
        self.choice_tag()?;
        self.enc
            .begin_explicit(Tag::context(u64::from(index), true))?;
        value.serialize(&mut *self)?;
        self.untagged_none = false;
        if self.enc.top_is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                None,
                "a CHOICE alternative must have a value (8.14.3); None has no encoding here",
            ));
        }
        self.enc.end()
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Compound<'a, 'e, O>> {
        self.enter();
        self.enc.begin(Tag::SEQUENCE)?;
        Ok(Compound {
            ser: self,
            kind: CompoundKind::Elements,
            absent: false,
        })
    }
    fn serialize_tuple(self, _len: usize) -> Result<Compound<'a, 'e, O>> {
        self.enter();
        self.enc.begin(Tag::SEQUENCE)?;
        Ok(Compound {
            ser: self,
            kind: CompoundKind::Constructed(1),
            absent: false,
        })
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Compound<'a, 'e, O>> {
        self.serialize_tuple(len)
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, 'e, O>> {
        self.enter();
        self.choice_tag()?;
        self.enc
            .begin_explicit(Tag::context(u64::from(index), true))?;
        self.enc.begin(Tag::SEQUENCE)?;
        Ok(Compound {
            ser: self,
            kind: CompoundKind::Constructed(2),
            absent: false,
        })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<ser::Impossible<(), Error>> {
        Err(unsupported("maps have no ASN.1 mapping"))
    }
    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a, 'e, O>> {
        self.serialize_tuple(len)
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a, 'e, O>> {
        self.serialize_tuple_variant(name, index, variant, len)
    }
}

impl<'e, O: Output> Serializer<'e, O> {
    /// Open a SET OF (the `SetOf` protocol).
    pub(super) fn start_set_of(&mut self, _len: Option<usize>) -> Result<Compound<'_, 'e, O>> {
        self.enter();
        self.enc.begin_set_of()?;
        Ok(Compound {
            ser: self,
            kind: CompoundKind::Elements,
            absent: false,
        })
    }

    /// Open an EXPLICIT tag or set an IMPLICIT one (the tagging protocols).
    pub(super) fn start_tagged(&mut self, tag: Tag, explicit: bool) -> Result<Compound<'_, 'e, O>> {
        self.enter();
        let kind = if explicit {
            self.enc.begin_explicit(tag)?;
            CompoundKind::Explicit
        } else {
            // [M] IMPLICIT [N] IMPLICIT T is encoded with [M].
            if !self.enc.has_implicit() {
                self.enc.implicit(tag);
            }
            CompoundKind::Implicit
        };
        Ok(Compound {
            ser: self,
            kind,
            absent: false,
        })
    }

    /// Finish a tagging payload opened by [`Serializer::start_tagged`] whose
    /// value has been written.
    pub(super) fn finish_tagged(&mut self, explicit: bool) -> Result<()> {
        Compound {
            ser: self,
            kind: if explicit {
                CompoundKind::Explicit
            } else {
                CompoundKind::Implicit
            },
            absent: false,
        }
        .finish()
    }

    /// X.680 31.2.9: a CHOICE cannot be implicitly tagged. Whether an enum
    /// is a CHOICE or an ENUMERATED depends on its other variants, which the
    /// serializer cannot see, so IMPLICIT is refused on every enum; an
    /// implicitly tagged ENUMERATED uses [`Enumerated`](super::Enumerated).
    fn choice_tag(&mut self) -> Result<()> {
        if self.enc.has_implicit() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                None,
                "an IMPLICIT tag cannot be applied to an enum: a CHOICE cannot be implicitly tagged (X.680 31.2.9); use Enumerated for ENUMERATED",
            ));
        }
        Ok(())
    }
}

macro_rules! compound {
    ($trait:ident, $method:ident) => {
        impl<O: Output> ser::$trait for Compound<'_, '_, O> {
            type Ok = ();
            type Error = Error;
            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                self.field(value)
            }
            fn end(self) -> Result<()> {
                self.finish()
            }
        }
    };
}

compound!(SerializeSeq, serialize_element);
compound!(SerializeTuple, serialize_element);
compound!(SerializeTupleStruct, serialize_field);
compound!(SerializeTupleVariant, serialize_field);

impl<O: Output> ser::SerializeStruct for Compound<'_, '_, O> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        _key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(value)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<O: Output> ser::SerializeStructVariant for Compound<'_, '_, O> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        _key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(value)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
