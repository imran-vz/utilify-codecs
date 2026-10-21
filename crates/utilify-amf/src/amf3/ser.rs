//! serde serialiser for AMF 3.

use alloc::boxed::Box;
use alloc::vec::Vec;

use serde::ser::{self, Serialize};

use super::encode::len28;
use super::{INTEGER_RANGE, Value};
use crate::collections::Map;
use crate::serde_common::{
    ClassName, KeySer, MAGIC_DATE, MAGIC_EXT, Names, Probed, capture_millis, check_externalized,
    exact_f64_i128, exact_f64_u128, probe, same_name,
};
use crate::write::{Budget, Buffered, Out};
use crate::{EncodeOptions, Error, ErrorKind, Result};

/// Largest length, count or index a U29 header can carry next to its flag
/// bit (AMF 3 §1.3.2: 2^28 - 1).
const MAX_U28: usize = (1 << 28) - 1;

/// Serialises `value` to AMF 3 with [`EncodeOptions::DEFAULT`].
///
/// Structs become objects with sealed traits (sent by reference after the
/// first object of a struct), maps anonymous dynamic objects, sequences
/// dense arrays, bytes byte arrays; see the [crate documentation](crate)
/// for the whole mapping.
///
/// ```
/// use serde::Serialize;
/// use utilify_amf::amf3;
///
/// #[derive(Serialize)]
/// struct Point { x: i32, y: i32 }
///
/// let bytes = amf3::to_vec(&[Point { x: 1, y: 2 }, Point { x: 3, y: 4 }])?;
/// // array, object with traits (2 sealed names "x", "y"), then an object
/// // using traits reference 0.
/// assert_eq!(bytes, b"\x09\x05\x01\x0A\x23\x01\x03x\x03y\x04\x01\x04\x02\x0A\x01\x04\x03\x04\x04");
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    to_vec_with(value, &EncodeOptions::DEFAULT)
}

/// Serialises `value` to AMF 3.
pub fn to_vec_with<T: Serialize + ?Sized>(value: &T, options: &EncodeOptions) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    element(&mut State::new(*options), &mut out, value)?;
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
    let mut out = crate::write::Buffered::new(state.budget.clone());
    element(&mut state, &mut out, value)?;
    Ok(out.finish())
}

/// Serialises `value` to AMF 3 and decodes the result into a [`Value`].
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
    element(
        &mut State::new(*options),
        &mut crate::write::Count(0),
        value,
    )?;
    let mut out = crate::write::IoOut(writer);
    element(&mut State::new(*options), &mut out, value)
}

/// The serialiser state of one AMF 3 message: its reference tables.
pub(crate) struct State {
    pub(crate) options: EncodeOptions,
    depth: usize,
    /// String-table indices by content.
    strings: Map<Box<str>, u32>,
    /// Entries in the decoder's string table (inline strings may repeat
    /// while a struct is buffered; the first index is kept).
    string_count: u32,
    /// Traits-table indices.
    traits: Map<TraitsKey, u32>,
    traits_count: u32,
    /// Field names of the struct the next value serialises as.
    pending: Option<Probed>,
    /// Bytes temporary buffers may still hold.
    pub(crate) budget: Budget,
    /// While a struct whose names were not probed buffers its fields:
    /// table entries those fields create, in order, registered once the
    /// struct's traits are written.
    journal: Option<Vec<Entry>>,
}

/// A deferred table entry.
enum Entry {
    String(Box<str>),
    /// An inline string too long to intern: it only takes a table index.
    Skip,
    Traits(TraitsKey),
}

/// Bytes charged for one retained table entry besides its content.
const TABLE_ENTRY: usize = 48;

impl TraitsKey {
    fn size(&self) -> usize {
        match self {
            TraitsKey::Sealed { names, .. } => names.len() * 16,
            TraitsKey::External(c) => c.len(),
            _ => 0,
        }
    }
}

impl Entry {
    /// Bytes an entry holds while journalled.
    fn size(&self) -> usize {
        core::mem::size_of::<Entry>()
            + match self {
                Entry::String(s) => s.len(),
                Entry::Traits(TraitsKey::Sealed { names, .. }) => names.len() * 16,
                Entry::Traits(TraitsKey::External(c)) => c.len(),
                _ => 0,
            }
    }
}

/// Longest string the serialiser keeps in its string table (longer ones
/// are always sent inline, so they are never copied).
const MAX_INTERNED: usize = 256;

/// What identifies traits: sealed traits by the addresses of their
/// `'static` names (no content hashing per object), the anonymous
/// dynamic traits, and externalizable traits by class name.
#[derive(PartialEq, Eq, Hash, PartialOrd, Ord)]
enum TraitsKey {
    Sealed {
        class: (usize, usize),
        names: Vec<(usize, usize)>,
    },
    Dynamic,
    External(Box<str>),
    /// Traits that are never sent by reference (an externalizable class
    /// name too long to keep): only their table index counts.
    Unique(u32),
}

fn addr(s: &'static str) -> (usize, usize) {
    (s.as_ptr() as usize, s.len())
}

impl State {
    pub(crate) fn new(options: EncodeOptions) -> Self {
        State {
            options,
            depth: 0,
            strings: Map::new(),
            string_count: 0,
            traits: Map::new(),
            traits_count: 0,
            pending: None,
            budget: Budget::new(options.max_buffered_bytes.into()),
            journal: None,
        }
    }

    /// Clears what a failed value may have left behind, before the next
    /// top-level value (the public serialiser can be reused).
    pub(crate) fn begin(&mut self) {
        self.depth = 0;
        self.pending = None;
        if let Some(j) = self.journal.take() {
            for e in j {
                crate::write::refund(&self.budget, e.size());
            }
        }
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

    /// Keeps a string for later references, if the budget holds it (the
    /// tables are kept for the whole serialisation); otherwise it only takes
    /// its index, and later copies are sent inline, which the specification
    /// also allows.
    fn register_string(&mut self, s: Box<str>) {
        let index = self.string_count;
        self.string_count = self.string_count.saturating_add(1);
        let cost = s.len() + TABLE_ENTRY;
        if (index as usize) < MAX_U28
            && !self.strings.contains_key(&s)
            && crate::write::take(&self.budget, cost).is_ok()
        {
            self.strings.insert(s, index);
        }
    }

    /// Keeps traits for later references, if the budget holds them.
    fn register_traits(&mut self, key: TraitsKey) {
        let cost = key.size() + TABLE_ENTRY;
        if self.traits_count < (1 << 27) - 1
            && !self.traits.contains_key(&key)
            && crate::write::take(&self.budget, cost).is_ok()
        {
            self.traits.insert(key, self.traits_count);
        }
        self.traits_count = self.traits_count.saturating_add(1);
    }

    fn apply(&mut self, entries: Vec<Entry>) {
        match &mut self.journal {
            Some(j) => j.extend(entries),
            None => {
                for e in entries {
                    crate::write::refund(&self.budget, e.size());
                    match e {
                        Entry::String(s) => self.register_string(s),
                        Entry::Skip => self.string_count = self.string_count.saturating_add(1),
                        Entry::Traits(k) => self.register_traits(k),
                    }
                }
            }
        }
    }

    /// Records a table entry: now, or in the journal (charged) while a
    /// struct is buffered.
    fn record(&mut self, e: Entry) -> Result<()> {
        match &mut self.journal {
            Some(j) => {
                crate::write::take(&self.budget, e.size())?;
                j.push(e);
            }
            None => match e {
                Entry::String(s) => self.register_string(s),
                Entry::Skip => self.string_count = self.string_count.saturating_add(1),
                Entry::Traits(k) => self.register_traits(k),
            },
        }
        Ok(())
    }

    /// `UTF-8-vr` (AMF 3 §1.3.2).
    pub(crate) fn write_string(&mut self, out: &mut dyn Out, s: &str) -> Result<()> {
        if s.is_empty() {
            return out.byte(0x01);
        }
        let refs = self.options.string_references;
        let interned = refs && s.len() <= MAX_INTERNED;
        if interned {
            if let Some(&index) = self.strings.get(s) {
                return out.u29(index << 1);
            }
        }
        let len = len28(s.len(), "string longer than 2^28 - 1 bytes")?;
        out.u29((len << 1) | 1)?;
        out.put(s.as_bytes())?;
        if interned {
            self.record(Entry::String(s.into()))?;
        } else if refs {
            // The decoder still gives it a table index.
            self.record(Entry::Skip)?;
        }
        Ok(())
    }

    /// Writes a traits reference, or the inline traits.
    fn write_traits(
        &mut self,
        out: &mut dyn Out,
        key: TraitsKey,
        inline: impl FnOnce(&mut State, &mut dyn Out) -> Result<()>,
    ) -> Result<()> {
        let refs = self.options.traits_references;
        if refs {
            if let Some(&index) = self.traits.get(&key) {
                return out.u29((index << 2) | 0b01);
            }
        }
        inline(self, out)?;
        if refs {
            self.record(Entry::Traits(key))?;
        } else {
            self.traits_count = self.traits_count.saturating_add(1);
        }
        Ok(())
    }

    /// An anonymous dynamic object's marker and traits.
    fn open_dynamic(&mut self, out: &mut dyn Out) -> Result<()> {
        out.byte(0x0A)?;
        self.write_traits(out, TraitsKey::Dynamic, |st, out| {
            // U29O-traits: 0 sealed members, dynamic; class name "".
            out.byte(0x0B)?;
            st.write_string(out, "")
        })
    }

    /// An object with sealed traits.
    fn open_sealed(
        &mut self,
        out: &mut dyn Out,
        class: &'static str,
        names: &[&'static str],
    ) -> Result<()> {
        if names.len() > (1 << 25) - 1 {
            return Err(Error::unencodable("more than 2^25 - 1 sealed members"));
        }
        out.byte(0x0A)?;
        // The lookup key is temporary (the table keeps its own copy).
        let cost = names.len().saturating_mul(16);
        crate::write::take(&self.budget, cost)?;
        let key = TraitsKey::Sealed {
            class: addr(class),
            names: names.iter().map(|n| addr(n)).collect(),
        };
        let r = self.write_traits(out, key, |st, out| {
            out.u29(((names.len() as u32) << 4) | 0b0011)?;
            st.write_string(out, class)?;
            for name in names {
                st.write_string(out, name)?;
            }
            Ok(())
        });
        crate::write::refund(&self.budget, cost);
        r
    }
}

/// Serialises one value, probing it first for the names of a struct.
pub(crate) fn element<T: Serialize + ?Sized>(
    st: &mut State,
    out: &mut dyn Out,
    value: &T,
) -> Result<()> {
    st.pending = None;
    st.pending = probe(value, st.options.serde_max_depth, &st.budget)?;
    value.serialize(Ser { st, out })
}

/// The serialiser over a state and a sink.
pub(crate) struct Ser<'a> {
    pub(crate) st: &'a mut State,
    pub(crate) out: &'a mut dyn Out,
}

impl Ser<'_> {
    fn int(self, v: i128) -> Result<()> {
        if let Ok(i) = i32::try_from(v) {
            if INTEGER_RANGE.contains(&i) {
                self.out.byte(0x04)?;
                return self.out.u29((i as u32) & 0x1FFF_FFFF);
            }
        }
        self.double(exact_f64_i128(v)?)
    }

    fn double(self, d: f64) -> Result<()> {
        self.out.byte(0x05)?;
        self.out.put(&d.to_be_bytes())
    }

    /// `{variant: ...}`: an anonymous dynamic object with one member, whose
    /// value the caller writes, then closes with [`close_variant`].
    fn open_variant(&mut self, variant: &'static str) -> Result<()> {
        self.st.enter()?;
        self.st.open_dynamic(self.out)?;
        self.st.write_string(self.out, variant)
    }
}

fn close_variant(st: &mut State, out: &mut dyn Out) -> Result<()> {
    st.leave();
    out.byte(0x01)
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
        self.out.byte(if v { 0x03 } else { 0x02 })
    }

    fn serialize_i8(self, v: i8) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_i16(self, v: i16) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_i32(self, v: i32) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_i64(self, v: i64) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_i128(self, v: i128) -> Result<()> {
        self.int(v)
    }

    fn serialize_u8(self, v: u8) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_u16(self, v: u16) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_u32(self, v: u32) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_u64(self, v: u64) -> Result<()> {
        self.int(v.into())
    }

    fn serialize_u128(self, v: u128) -> Result<()> {
        match i128::try_from(v) {
            Ok(v) => self.int(v),
            Err(_) => self.double(exact_f64_u128(v)?),
        }
    }

    fn serialize_f32(self, v: f32) -> Result<()> {
        self.double(v.into())
    }

    fn serialize_f64(self, v: f64) -> Result<()> {
        self.double(v)
    }

    fn serialize_char(self, v: char) -> Result<()> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, v: &str) -> Result<()> {
        self.out.byte(0x06)?;
        self.st.write_string(self.out, v)
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<()> {
        let len = len28(v.len(), "byte array longer than 2^28 - 1")?;
        self.out.byte(0x0C)?;
        self.out.u29((len << 1) | 1)?;
        self.out.put(v)
    }

    fn serialize_none(self) -> Result<()> {
        self.out.byte(0x01)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.out.byte(0x01)
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.out.byte(0x01)
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<()> {
        if name == MAGIC_EXT {
            let class = check_externalized(value, &self.st.budget)?;
            return value.serialize(ExtSer {
                st: self.st,
                out: self.out,
                class,
            });
        }
        if name == MAGIC_DATE {
            let millis = capture_millis(value)?;
            self.out.put(&[0x08, 0x01])?;
            return self.out.put(&millis.to_be_bytes());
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
        element(self.st, self.out, value)?;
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

    fn serialize_map(self, _: Option<usize>) -> Result<MapSer<'a>> {
        self.st.enter()?;
        self.st.open_dynamic(self.out)?;
        Ok(MapSer {
            st: self.st,
            out: self.out,
        })
    }

    fn serialize_struct(self, name: &'static str, _: usize) -> Result<StructSer<'a>> {
        let class = if self.st.options.struct_class_names {
            name
        } else {
            ""
        };
        StructSer::open(self, name, class, false)
    }

    fn serialize_struct_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<StructSer<'a>> {
        let pending = self.st.pending.take();
        self.open_variant(variant)?;
        self.st.pending = pending;
        StructSer::open(self, variant, "", true)
    }
}

/// A sequence: a dense array (AMF 3 §3.11); buffered when its length is
/// not known up front (only the count prefix waits; table entries keep
/// their order).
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
            write_array_header(ser.out, n)?;
        }
        let buf = if len.is_none() {
            Some(Buffered::new(ser.st.budget.clone()))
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
        match &mut self.buf {
            Some(buf) => element(self.st, buf, value),
            None => element(self.st, self.out, value),
        }
    }

    fn finish(self) -> Result<()> {
        if let Some(buf) = self.buf {
            write_array_header(self.out, self.count)?;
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

fn write_array_header(out: &mut dyn Out, n: usize) -> Result<()> {
    let n = len28(n, "array longer than 2^28 - 1")?;
    out.byte(0x09)?;
    out.u29((n << 1) | 1)?;
    out.byte(0x01)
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

/// A map: an anonymous dynamic object; keys are strings or integers
/// (written in decimal).
pub struct MapSer<'a> {
    st: &'a mut State,
    out: &'a mut dyn Out,
}

impl ser::SerializeMap for MapSer<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        let (st, out) = (&mut *self.st, &mut *self.out);
        // Written straight to the output, not copied.
        key.serialize(KeySer(|key: &str| {
            if key.is_empty() {
                return Err(Error::unencodable(
                    "empty map key (an empty name ends an AMF 3 object's dynamic members)",
                ));
            }
            st.write_string(out, key)
        }))
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        element(self.st, self.out, value)
    }

    fn end(self) -> Result<()> {
        self.st.leave();
        self.out.byte(0x01)
    }
}

enum Mode {
    /// Fields in the probed order.
    Sealed { names: Names, next: usize },
    /// Names not probed: fields are buffered with deferred table entries,
    /// then the traits are written.
    Buffered {
        class: &'static str,
        names: Names,
        buf: Buffered,
        saved: Option<Vec<Entry>>,
    },
    /// [`Externalized`](super::Externalized): class name, then the body
    /// (the payload's shape was checked before anything was written).
    External { stage: u8, class: ClassName },
}

/// A struct: an object with sealed traits (AMF 3 §3.12).
pub struct StructSer<'a> {
    st: &'a mut State,
    out: &'a mut dyn Out,
    mode: Mode,
    close: bool,
}

impl<'a> StructSer<'a> {
    fn open(ser: Ser<'a>, name: &'static str, class: &'static str, close: bool) -> Result<Self> {
        ser.st.enter()?;
        let probed = ser.st.pending.take().filter(|p| same_name(p.name, name));
        let mode = match probed {
            Some(p) => {
                ser.st.open_sealed(ser.out, class, &p.fields.list)?;
                Mode::Sealed {
                    names: p.fields,
                    next: 0,
                }
            }
            None => Mode::Buffered {
                class,
                names: Names::new(ser.st.budget.clone()),
                buf: Buffered::new(ser.st.budget.clone()),
                saved: ser.st.journal.replace(Vec::new()),
            },
        };
        Ok(StructSer {
            st: ser.st,
            out: ser.out,
            mode,
            close,
        })
    }

    fn field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<()> {
        match &mut self.mode {
            Mode::Sealed { names, next } => {
                if !names.list.get(*next).is_some_and(|n| same_name(n, key)) {
                    return Err(Error::message(
                        "a struct serialised different fields on two calls of its Serialize",
                    ));
                }
                *next += 1;
                element(self.st, self.out, value)
            }
            Mode::Buffered { names, buf, .. } => {
                names.push(key)?;
                element(self.st, buf, value)
            }
            Mode::External { stage, class } => match (key, *stage) {
                ("class_name", 0) => {
                    // The same name as when the shape was checked (else
                    // nothing of this object is written).
                    let mut same = false;
                    value.serialize(KeySer(|name: &str| {
                        same = name == class.as_str();
                        Ok(())
                    }))?;
                    if !same {
                        return Err(Error::message(
                            "Externalized serialised different fields on two calls of its Serialize",
                        ));
                    }
                    let (st, out, name) = (&mut *self.st, &mut *self.out, class.as_str());
                    out.byte(0x0A)?;
                    let key = if name.len() <= MAX_INTERNED {
                        TraitsKey::External(name.into())
                    } else {
                        TraitsKey::Unique(st.traits_count)
                    };
                    st.write_traits(out, key, |st, out| {
                        out.byte(0x07)?;
                        st.write_string(out, name)
                    })?;
                    *stage = 1;
                    Ok(())
                }
                ("body", 1) => {
                    self.st.enter()?;
                    let r = element(self.st, self.out, value);
                    self.st.leave();
                    *stage = 2;
                    r
                }
                _ => Err(Error::message(
                    "Externalized needs `class_name`, then `body`",
                )),
            },
        }
    }

    fn finish(self) -> Result<()> {
        let StructSer {
            st,
            out,
            mode,
            close,
        } = self;
        match mode {
            Mode::Sealed { names, next } => {
                if next != names.list.len() {
                    return Err(Error::message(
                        "a struct serialised different fields on two calls of its Serialize",
                    ));
                }
            }
            Mode::Buffered {
                class,
                names,
                buf,
                saved,
            } => {
                let entries = core::mem::replace(&mut st.journal, saved).unwrap_or_default();
                st.open_sealed(out, class, &names.list)?;
                out.put(&buf.finish())?;
                st.apply(entries);
            }
            Mode::External { stage, .. } => {
                if stage != 2 {
                    return Err(Error::message(
                        "Externalized needs `class_name`, then `body`",
                    ));
                }
                // Depth was only held around the body.
                return Ok(());
            }
        }
        st.leave();
        if close {
            close_variant(st, out)?;
        }
        Ok(())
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

/// A serde serialiser writing AMF 3 to a [`std::io::Write`]: use it as
/// `value.serialize(&mut serializer)`. The reference tables last for the
/// serialiser's lifetime (one AMF 3 message); [`to_writer`] makes one per
/// value.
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

    /// Serialises one value (probing it for struct names first).
    pub fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.state.begin();
        element(&mut self.state, &mut self.out, value)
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

/// The payload of `$utilify_amf::Externalized`: exactly a two-field struct
/// (`class_name`, then `body`); anything else is rejected before anything
/// is written.
pub(crate) struct ExtSer<'a> {
    pub(crate) st: &'a mut State,
    pub(crate) out: &'a mut dyn Out,
    /// From [`check_externalized`].
    pub(crate) class: ClassName,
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

impl<'a> ser::Serializer for ExtSer<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = ser::Impossible<(), Error>;
    type SerializeTuple = ser::Impossible<(), Error>;
    type SerializeTupleStruct = ser::Impossible<(), Error>;
    type SerializeTupleVariant = ser::Impossible<(), Error>;
    type SerializeMap = ser::Impossible<(), Error>;
    type SerializeStruct = StructSer<'a>;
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

    fn serialize_struct(self, _: &'static str, len: usize) -> Result<StructSer<'a>> {
        if len != 2 {
            return Err(bad_ext());
        }
        Ok(StructSer {
            st: self.st,
            out: self.out,
            mode: Mode::External {
                stage: 0,
                class: self.class,
            },
            close: false,
        })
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
