//! serde support shared by the AMF 0 and AMF 3 serialisers and
//! deserialisers.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, Deserialize, Visitor};
use serde::ser::{self, Impossible, Serialize};

use crate::collections::Map;
use crate::externalizable::Handler;
use crate::write::Budget;
use crate::{Date, DecodeOptions, Error, ErrorKind, PartKind, Result, TableKind};

/// serde name of [`Date`]: the serialisers write a date marker for it.
pub(crate) const MAGIC_DATE: &str = "$utilify_amf::Date";

/// serde name of [`amf3::Externalized`](crate::amf3::Externalized).
pub(crate) const MAGIC_EXT: &str = "$utilify_amf::Externalized";

/// Field names of [`amf3::Externalized`](crate::amf3::Externalized).
pub(crate) const EXT_FIELDS: &[&str] = &["class_name", "body"];

// ---------------------------------------------------------------------------
// Numbers.

/// The double for an integer, if it is exactly representable.
pub(crate) fn exact_f64_i128(v: i128) -> Result<f64> {
    let f = v as f64;
    // `as` saturates back, so 2^127 (rounded up from i128::MAX) must be
    // excluded explicitly.
    if f != 170_141_183_460_469_231_731_687_303_715_884_105_728.0 && f as i128 == v {
        Ok(f)
    } else {
        Err(Error::unencodable(
            "integer not exactly representable as a double",
        ))
    }
}

/// The double for an unsigned integer, if it is exactly representable.
pub(crate) fn exact_f64_u128(v: u128) -> Result<f64> {
    let f = v as f64;
    if f != 340_282_366_920_938_463_463_374_607_431_768_211_456.0 && f as u128 == v {
        Ok(f)
    } else {
        Err(Error::unencodable(
            "integer not exactly representable as a double",
        ))
    }
}

/// Visits a double as the integer it is (for integer targets), or as a
/// double (which integer visitors reject).
pub(crate) fn visit_number<'de, V: Visitor<'de>>(d: f64, v: V) -> Result<V::Value> {
    // 2^64 and 2^127 bound the u64 and i128 ranges; `as` casts are exact
    // for integral doubles inside them.
    const TWO_64: f64 = 18_446_744_073_709_551_616.0;
    const TWO_127: f64 = 170_141_183_460_469_231_731_687_303_715_884_105_728.0;
    if d.fract_free() != 0.0 || !d.is_finite() {
        return v.visit_f64(d);
    }
    if (0.0..TWO_64).contains(&d) {
        v.visit_u64(d as u64)
    } else if (-9_223_372_036_854_775_808.0..0.0).contains(&d) {
        v.visit_i64(d as i64)
    } else if (TWO_64..TWO_127 * 2.0).contains(&d) {
        v.visit_u128(d as u128)
    } else if (-TWO_127..0.0).contains(&d) {
        v.visit_i128(d as i128)
    } else {
        v.visit_f64(d)
    }
}

/// `f64::fract` without `std`: zero for integral doubles (all doubles of
/// magnitude 2^52 and more are integral).
trait FractFree {
    fn fract_free(self) -> f64;
}

impl FractFree for f64 {
    fn fract_free(self) -> f64 {
        if !(-4_503_599_627_370_496.0..=4_503_599_627_370_496.0).contains(&self) {
            return 0.0;
        }
        self - (self as i64) as f64
    }
}

// ---------------------------------------------------------------------------
// The deserialiser core: input, depth, budgets and the AMF 3 tables (AMF 0
// keeps its own table here too, since an AMF 0 value can hold AVM+ values).

/// AMF 3 traits as read by the deserialiser.
pub(crate) struct DeTraits<'de> {
    pub(crate) class_name: Cow<'de, str>,
    pub(crate) names: Vec<Cow<'de, str>>,
    pub(crate) dynamic: bool,
    pub(crate) external: Option<Handler>,
    /// Total bytes of the sealed names (charged per traits reference).
    pub(crate) name_bytes: usize,
}

pub(crate) struct Core<'de> {
    pub(crate) input: &'de [u8],
    pub(crate) pos: usize,
    pub(crate) options: DecodeOptions,
    depth: usize,
    /// While above zero, a referenced value is being read again: nothing is
    /// registered (the tables are complete for it) and everything counts
    /// against the expansion budgets.
    pub(crate) replay: u32,
    values: usize,
    bytes: usize,
    /// AMF 0 complex objects: offset of each marker; and whether each is
    /// being read.
    pub(crate) a0_objects: Vec<usize>,
    pub(crate) a0_active: Vec<bool>,
    /// AMF 3 tables (AMF 3 §2.2).
    pub(crate) strings: Vec<Cow<'de, str>>,
    pub(crate) traits: Vec<Arc<DeTraits<'de>>>,
    /// AMF 3 objects: marker and offset of each.
    pub(crate) objects: Vec<(u8, usize)>,
    pub(crate) active: Vec<bool>,
    /// Handlers by class-name address and length.
    classes: Map<(usize, usize), Handler>,
    /// Externalizable decisions recorded while framing, one list per
    /// object in the order they start, and the next one to use.
    framed: Option<Vec<Vec<PartKind>>>,
    framed_next: usize,
    /// Decisions made on the first reading of each externalizable object
    /// (by offset), for re-reading it through a reference.
    pub(crate) ext_log: Map<usize, Vec<PartKind>>,
    /// Bookkeeping steps and bytes (externalizable parts and decisions),
    /// within `max_value_nodes` and `max_value_bytes`.
    quota: crate::read::Quota,
}

impl<'de> Core<'de> {
    pub(crate) fn new(input: &'de [u8], options: &DecodeOptions) -> Self {
        Core {
            input,
            pos: 0,
            options: options.clone(),
            depth: 0,
            replay: 0,
            values: 0,
            bytes: 0,
            a0_objects: Vec::new(),
            a0_active: Vec::new(),
            strings: Vec::new(),
            traits: Vec::new(),
            objects: Vec::new(),
            active: Vec::new(),
            classes: Map::new(),
            framed: None,
            framed_next: 0,
            ext_log: Map::new(),
            quota: crate::read::Quota::new(options),
        }
    }

    /// Charges one bookkeeping step of `bytes` (an externalizable part and
    /// its decision) before it is recorded: empty parts consume no input,
    /// so only these limits bound them.
    pub(crate) fn bookkeep(&mut self, bytes: usize) -> Result<()> {
        let at = self.pos as u64;
        self.quota
            .node(at)
            .and_then(|()| self.quota.bytes(bytes, at))
            .map_err(crate::read::Short::into_error)
    }

    /// Uses decisions recorded while framing.
    pub(crate) fn set_framed(&mut self, decisions: Vec<Vec<PartKind>>) {
        self.framed = Some(decisions);
        self.framed_next = 0;
    }

    /// The decisions already made for the externalizable object at `at`,
    /// if any (and moves on to the next framed object when reading it the
    /// first time).
    pub(crate) fn ext_decisions(&mut self, at: usize) -> Option<Vec<PartKind>> {
        if self.replay > 0 {
            return self.ext_log.get(&at).cloned();
        }
        let framed = self.framed.as_mut()?;
        let d = framed.get_mut(self.framed_next).map(core::mem::take);
        self.framed_next += 1;
        if let Some(d) = &d {
            self.ext_log.insert(at, d.clone());
        }
        d
    }

    pub(crate) fn error(&self, kind: ErrorKind, at: usize) -> Error {
        Error::at(kind, at as u64)
    }

    pub(crate) fn eof(&self) -> Error {
        self.error(ErrorKind::UnexpectedEof, self.pos)
    }

    pub(crate) fn peek(&self) -> Result<u8> {
        self.input.get(self.pos).copied().ok_or_else(|| self.eof())
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'de [u8]> {
        let input = self.input;
        if n > input.len() - self.pos {
            return Err(self.eof());
        }
        let s = &input[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.bytes(N)?);
        Ok(out)
    }

    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub(crate) fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    /// AMF 3 §1.3.1.
    pub(crate) fn u29(&mut self) -> Result<u32> {
        let mut value = 0u32;
        for _ in 0..3 {
            let b = self.u8()?;
            value = (value << 7) | u32::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        let b = self.u8()?;
        Ok((value << 8) | u32::from(b))
    }

    pub(crate) fn utf8(&mut self, len: usize) -> Result<Cow<'de, str>> {
        let start = self.pos;
        let bytes = self.bytes(len)?;
        match core::str::from_utf8(bytes) {
            Ok(s) => Ok(Cow::Borrowed(s)),
            Err(_) if self.options.lossy_utf8 => {
                Ok(Cow::Owned(String::from_utf8_lossy(bytes).into_owned()))
            }
            Err(e) => Err(self.error(ErrorKind::InvalidUtf8, start + e.valid_up_to())),
        }
    }

    /// Enters a container.
    pub(crate) fn enter(&mut self, at: usize) -> Result<()> {
        if self.depth >= self.options.serde_max_depth {
            return Err(self.error(
                ErrorKind::DepthLimitExceeded {
                    limit: self.options.serde_max_depth,
                },
                at,
            ));
        }
        self.depth += 1;
        Ok(())
    }

    pub(crate) fn leave(&mut self) {
        self.depth -= 1;
    }

    /// Charges a value and `bytes` bytes when they come from re-reading a
    /// referenced value, and the `ref_bytes` delivered through a string or
    /// traits reference always.
    pub(crate) fn charge(&mut self, bytes: usize, ref_bytes: usize) -> Result<()> {
        self.charge_values(1)?;
        self.charge_bytes(bytes, ref_bytes)
    }

    /// Charges bytes only (names and keys are not values).
    pub(crate) fn charge_bytes(&mut self, bytes: usize, ref_bytes: usize) -> Result<()> {
        let bytes = if self.replay > 0 {
            bytes.saturating_add(ref_bytes)
        } else {
            ref_bytes
        };
        if bytes > 0 {
            self.bytes = self.bytes.saturating_add(bytes);
            if self.bytes > self.options.max_expanded_bytes {
                return Err(Error::new(ErrorKind::StringExpansionLimitExceeded {
                    limit: self.options.max_expanded_bytes,
                }));
            }
        }
        Ok(())
    }

    /// Charges `n` more values (vector elements) while re-reading.
    pub(crate) fn charge_values(&mut self, n: usize) -> Result<()> {
        if self.replay > 0 {
            self.values = self.values.saturating_add(n);
            if self.values > self.options.max_expanded_values {
                return Err(Error::new(ErrorKind::ExpansionLimitExceeded {
                    limit: self.options.max_expanded_values,
                }));
            }
        }
        Ok(())
    }

    /// `UTF-8-vr` (AMF 3 §1.3.2): the string, charged when it comes
    /// through a reference.
    pub(crate) fn read_string(&mut self) -> Result<Cow<'de, str>> {
        let at = self.pos;
        let h = self.u29()?;
        if h & 1 == 0 {
            let index = h >> 1;
            let Some(s) = self.strings.get(index as usize).cloned() else {
                return Err(self.error(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3String,
                        index,
                    },
                    at,
                ));
            };
            self.charge_bytes(0, s.len())?;
            return Ok(s);
        }
        let len = (h >> 1) as usize;
        if len == 0 {
            return Ok(Cow::Borrowed(""));
        }
        let s = self.utf8(len)?;
        self.charge_bytes(s.len(), 0)?;
        if self.replay == 0 {
            self.strings.push(s.clone());
        }
        Ok(s)
    }

    /// The handler of an externalizable class, looked up once per
    /// class-name string.
    pub(crate) fn handler(&mut self, class_name: &str) -> Option<Handler> {
        let key = (class_name.as_ptr() as usize, class_name.len());
        if let Some(h) = self.classes.get(&key) {
            return Some(h.clone());
        }
        let h = self.options.externalizable.handler(class_name)?;
        // Borrowed names live in the input; owned (lossy) names in the
        // tables, which outlive the cache.
        self.classes.insert(key, h.clone());
        Some(h)
    }
}

/// Integer keys: ActionScript names numeric properties by their decimal
/// text, so a key that is an integer in decimal is that integer.
macro_rules! integer_keys {
    ($($f:ident)*) => {
        $(fn $f<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            if let Ok(i) = self.0.parse::<i128>() {
                if let Ok(u) = u64::try_from(i) {
                    return visitor.visit_u64(u);
                }
                if let Ok(n) = i64::try_from(i) {
                    return visitor.visit_i64(n);
                }
                return visitor.visit_i128(i);
            }
            self.deserialize_any(visitor)
        })*
    };
}

/// A key or name, borrowed from the input when possible.
pub(crate) struct KeyDe<'de>(pub(crate) Cow<'de, str>);

impl<'de> de::Deserializer<'de> for KeyDe<'de> {
    type Error = Error;

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.0 {
            Cow::Borrowed(s) => visitor.visit_borrowed_str(s),
            Cow::Owned(s) => visitor.visit_string(s),
        }
    }

    integer_keys! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_enum(UnitVariant(self.0))
    }

    serde::forward_to_deserialize_any! {
        bool f32 f64 char str string bytes byte_buf unit unit_struct
        seq tuple tuple_struct map struct identifier ignored_any
    }
}

/// The unit variant `name` (an AMF string standing for an enum).
pub(crate) struct UnitVariant<'de>(pub(crate) Cow<'de, str>);

impl<'de> de::EnumAccess<'de> for UnitVariant<'de> {
    type Error = Error;
    type Variant = UnitOnly;

    fn variant_seed<S: de::DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, UnitOnly)> {
        Ok((seed.deserialize(KeyDe(self.0))?, UnitOnly))
    }
}

pub(crate) struct UnitOnly;

impl<'de> de::VariantAccess<'de> for UnitOnly {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        Ok(())
    }

    fn newtype_variant_seed<S: de::DeserializeSeed<'de>>(self, _: S) -> Result<S::Value> {
        Err(de::Error::invalid_type(
            de::Unexpected::UnitVariant,
            &"newtype variant",
        ))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value> {
        Err(de::Error::invalid_type(
            de::Unexpected::UnitVariant,
            &"tuple variant",
        ))
    }

    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], _: V) -> Result<V::Value> {
        Err(de::Error::invalid_type(
            de::Unexpected::UnitVariant,
            &"struct variant",
        ))
    }
}

/// Fails a sequence or map that the visitor did not read to the end.
pub(crate) fn unread(expected: usize) -> Error {
    de::Error::invalid_length(expected, &"all elements to be read")
}

// ---------------------------------------------------------------------------
// Serialisers.

/// Field names held during serialisation, charged to the buffer budget
/// as the list grows (by capacity) and returned when it is dropped.
pub(crate) struct Names {
    pub(crate) list: Vec<&'static str>,
    budget: Budget,
}

impl Names {
    pub(crate) fn new(budget: Budget) -> Self {
        Names {
            list: Vec::new(),
            budget,
        }
    }

    pub(crate) fn push(&mut self, name: &'static str) -> Result<()> {
        let cap = self.list.capacity();
        if self.list.len() == cap {
            let grow = cap.max(4);
            crate::write::take(&self.budget, grow * core::mem::size_of::<&str>())?;
            self.list.reserve_exact(grow);
        }
        self.list.push(name);
        Ok(())
    }
}

impl Drop for Names {
    fn drop(&mut self) {
        crate::write::refund(
            &self.budget,
            self.list.capacity() * core::mem::size_of::<&str>(),
        );
    }
}

/// What [`probe`] learnt about a value about to be serialised: the names
/// of the struct it serialises as.
pub(crate) struct Probed {
    pub(crate) name: &'static str,
    pub(crate) fields: Names,
}

#[derive(Debug)]
pub(crate) enum ProbeStop {
    /// Not a struct (or not worth looking further).
    Stop,
    /// The names would exceed the buffer budget.
    Budget(Error),
}

impl fmt::Display for ProbeStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("probe stopped")
    }
}

impl core::error::Error for ProbeStop {}

impl ser::Error for ProbeStop {
    fn custom<T: fmt::Display>(_: T) -> Self {
        ProbeStop::Stop
    }
}

/// Runs `value`'s `Serialize` without visiting field values, to learn the
/// field names of the struct (or struct variant) it serialises as, through
/// `Option` and newtype wrappers up to `depth` deep. Costs O(fields) time;
/// the names are charged to `budget`.
pub(crate) fn probe<T: Serialize + ?Sized>(
    value: &T,
    depth: usize,
    budget: &Budget,
) -> Result<Option<Probed>> {
    match value.serialize(Probe {
        depth,
        budget: budget.clone(),
    }) {
        Ok(p) => Ok(p),
        Err(ProbeStop::Stop) => Ok(None),
        Err(ProbeStop::Budget(e)) => Err(e),
    }
}

struct Probe {
    depth: usize,
    budget: Budget,
}

pub(crate) struct ProbeStruct {
    name: &'static str,
    fields: Names,
}

impl ser::SerializeStruct for ProbeStruct {
    type Ok = Option<Probed>;
    type Error = ProbeStop;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        _: &T,
    ) -> core::result::Result<(), ProbeStop> {
        self.fields.push(key).map_err(ProbeStop::Budget)
    }

    fn end(self) -> core::result::Result<Option<Probed>, ProbeStop> {
        Ok(Some(Probed {
            name: self.name,
            fields: self.fields,
        }))
    }
}

impl ser::SerializeStructVariant for ProbeStruct {
    type Ok = Option<Probed>;
    type Error = ProbeStop;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        _: &T,
    ) -> core::result::Result<(), ProbeStop> {
        self.fields.push(key).map_err(ProbeStop::Budget)
    }

    fn end(self) -> core::result::Result<Option<Probed>, ProbeStop> {
        ser::SerializeStruct::end(self)
    }
}

macro_rules! probe_none {
    ($($f:ident($($t:ty),*);)*) => {
        $(fn $f(self, $(_: $t),*) -> core::result::Result<Option<Probed>, ProbeStop> {
            Ok(None)
        })*
    };
}

impl ser::Serializer for Probe {
    type Ok = Option<Probed>;
    type Error = ProbeStop;
    type SerializeSeq = Impossible<Option<Probed>, ProbeStop>;
    type SerializeTuple = Impossible<Option<Probed>, ProbeStop>;
    type SerializeTupleStruct = Impossible<Option<Probed>, ProbeStop>;
    type SerializeTupleVariant = Impossible<Option<Probed>, ProbeStop>;
    type SerializeMap = Impossible<Option<Probed>, ProbeStop>;
    type SerializeStruct = ProbeStruct;
    type SerializeStructVariant = ProbeStruct;

    fn is_human_readable(&self) -> bool {
        false
    }

    probe_none! {
        serialize_bool(bool); serialize_i8(i8); serialize_i16(i16); serialize_i32(i32);
        serialize_i64(i64); serialize_i128(i128); serialize_u8(u8); serialize_u16(u16);
        serialize_u32(u32); serialize_u64(u64); serialize_u128(u128); serialize_f32(f32);
        serialize_f64(f64); serialize_char(char); serialize_str(&str); serialize_bytes(&[u8]);
        serialize_none(); serialize_unit(); serialize_unit_struct(&'static str);
        serialize_unit_variant(&'static str, u32, &'static str);
    }

    fn serialize_some<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> core::result::Result<Option<Probed>, ProbeStop> {
        if self.depth == 0 {
            return Err(ProbeStop::Stop);
        }
        value.serialize(Probe {
            depth: self.depth - 1,
            budget: self.budget,
        })
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> core::result::Result<Option<Probed>, ProbeStop> {
        if name == MAGIC_DATE || name == MAGIC_EXT {
            return Ok(None);
        }
        self.serialize_some(value)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> core::result::Result<Option<Probed>, ProbeStop> {
        Ok(None)
    }

    fn serialize_seq(
        self,
        _: Option<usize>,
    ) -> core::result::Result<Self::SerializeSeq, ProbeStop> {
        Err(ProbeStop::Stop)
    }

    fn serialize_tuple(self, _: usize) -> core::result::Result<Self::SerializeTuple, ProbeStop> {
        Err(ProbeStop::Stop)
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> core::result::Result<Self::SerializeTupleStruct, ProbeStop> {
        Err(ProbeStop::Stop)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> core::result::Result<Self::SerializeTupleVariant, ProbeStop> {
        Err(ProbeStop::Stop)
    }

    fn serialize_map(
        self,
        _: Option<usize>,
    ) -> core::result::Result<Self::SerializeMap, ProbeStop> {
        Err(ProbeStop::Stop)
    }

    fn serialize_struct(
        self,
        name: &'static str,
        _: usize,
    ) -> core::result::Result<ProbeStruct, ProbeStop> {
        Ok(ProbeStruct {
            name,
            fields: Names::new(self.budget),
        })
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> core::result::Result<ProbeStruct, ProbeStop> {
        self.serialize_struct(variant, len)
    }
}

/// Whether two field names are the same (by address first).
pub(crate) fn same_name(a: &'static str, b: &'static str) -> bool {
    core::ptr::eq(a, b) || a == b
}

/// Writes a map key (or a class name) straight to its destination through
/// `emit`, without copying it: strings and characters as they are,
/// integers in decimal (how ActionScript names numeric properties).
pub(crate) struct KeySer<F>(pub(crate) F);

fn bad_key() -> Error {
    Error::unencodable("map key must be a string, a character or an integer")
}

/// Decimal text of an integer in a small stack buffer.
struct Decimal {
    buf: [u8; 40],
    len: usize,
}

impl fmt::Write for Decimal {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        if end > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn decimal(v: impl fmt::Display) -> Decimal {
    let mut d = Decimal {
        buf: [0; 40],
        len: 0,
    };
    let _ = fmt::Write::write_fmt(&mut d, format_args!("{v}"));
    d
}

impl Decimal {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

macro_rules! key_int {
    ($($f:ident($t:ty);)*) => {
        $(fn $f(mut self, v: $t) -> Result<()> {
            (self.0)(decimal(v).as_str())
        })*
    };
}

macro_rules! key_bad {
    ($($f:ident($($t:ty),*);)*) => {
        $(fn $f(self, $(_: $t),*) -> Result<()> {
            Err(bad_key())
        })*
    };
}

impl<F: FnMut(&str) -> Result<()>> ser::Serializer for KeySer<F> {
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

    key_int! {
        serialize_i8(i8); serialize_i16(i16); serialize_i32(i32); serialize_i64(i64);
        serialize_i128(i128); serialize_u8(u8); serialize_u16(u16); serialize_u32(u32);
        serialize_u64(u64); serialize_u128(u128);
    }

    key_bad! {
        serialize_bool(bool); serialize_f32(f32); serialize_f64(f64); serialize_bytes(&[u8]);
        serialize_none(); serialize_unit(); serialize_unit_struct(&'static str);
    }

    fn serialize_char(mut self, v: char) -> Result<()> {
        (self.0)(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(mut self, v: &str) -> Result<()> {
        (self.0)(v)
    }

    fn serialize_unit_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<()> {
        (self.0)(variant)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<()> {
        Err(bad_key())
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
        Err(bad_key())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(bad_key())
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple> {
        Err(bad_key())
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(bad_key())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(bad_key())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap> {
        Err(bad_key())
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct> {
        Err(bad_key())
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(bad_key())
    }
}

/// Captures a value serialised as one `f64` (the payload of [`Date`]).
pub(crate) enum Captured {
    Number(f64),
}

pub(crate) struct Capture;

fn bad_capture() -> Error {
    Error::unencodable("expected a number or a string")
}

macro_rules! capture_bad {
    ($($f:ident($($t:ty),*);)*) => {
        $(fn $f(self, $(_: $t),*) -> Result<Captured> {
            Err(bad_capture())
        })*
    };
}

impl ser::Serializer for Capture {
    type Ok = Captured;
    type Error = Error;
    type SerializeSeq = Impossible<Captured, Error>;
    type SerializeTuple = Impossible<Captured, Error>;
    type SerializeTupleStruct = Impossible<Captured, Error>;
    type SerializeTupleVariant = Impossible<Captured, Error>;
    type SerializeMap = Impossible<Captured, Error>;
    type SerializeStruct = Impossible<Captured, Error>;
    type SerializeStructVariant = Impossible<Captured, Error>;

    fn is_human_readable(&self) -> bool {
        false
    }

    capture_bad! {
        serialize_bool(bool); serialize_i8(i8); serialize_i16(i16); serialize_i32(i32);
        serialize_i64(i64); serialize_i128(i128); serialize_u8(u8); serialize_u16(u16);
        serialize_u32(u32); serialize_u64(u64); serialize_u128(u128); serialize_char(char);
        serialize_bytes(&[u8]); serialize_none(); serialize_unit();
        serialize_unit_struct(&'static str); serialize_unit_variant(&'static str, u32, &'static str);
    }

    fn serialize_f32(self, v: f32) -> Result<Captured> {
        Ok(Captured::Number(v.into()))
    }

    fn serialize_f64(self, v: f64) -> Result<Captured> {
        Ok(Captured::Number(v))
    }

    fn serialize_str(self, _: &str) -> Result<Captured> {
        Err(bad_capture())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<Captured> {
        Err(bad_capture())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<Captured> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Captured> {
        Err(bad_capture())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(bad_capture())
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple> {
        Err(bad_capture())
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(bad_capture())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(bad_capture())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap> {
        Err(bad_capture())
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct> {
        Err(bad_capture())
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(bad_capture())
    }
}

/// The milliseconds of a [`Date`] payload.
pub(crate) fn capture_millis<T: Serialize + ?Sized>(value: &T) -> Result<f64> {
    match value.serialize(Capture)? {
        Captured::Number(n) => Ok(n),
    }
}

// ---------------------------------------------------------------------------
// Externalized payloads.

/// The class name of an `Externalized` payload whose shape was checked,
/// charged to the serialiser's budget while held.
pub(crate) struct ClassName {
    name: alloc::boxed::Box<str>,
    budget: Budget,
}

impl ClassName {
    pub(crate) fn as_str(&self) -> &str {
        &self.name
    }
}

impl Drop for ClassName {
    fn drop(&mut self) {
        crate::write::refund(&self.budget, self.name.len());
    }
}

pub(crate) fn bad_ext() -> Error {
    Error::message("the `$utilify_amf::Externalized` payload must be a struct {class_name, body}")
}

/// Checks that an `Externalized` payload is exactly a struct of
/// `class_name` (a string, character or integer) then `body`, without
/// serialising the body, so that a malformed payload is rejected before
/// any byte is written or any table entry is made. Returns the class name.
pub(crate) fn check_externalized<T: Serialize + ?Sized>(
    value: &T,
    budget: &Budget,
) -> Result<ClassName> {
    value.serialize(ExtShape(budget))
}

struct ExtShape<'a>(&'a Budget);

struct ExtShapeStruct<'a> {
    budget: &'a Budget,
    class: Option<ClassName>,
    body: bool,
}

macro_rules! shape_bad {
    ($($f:ident($($t:ty),*);)*) => {
        $(fn $f(self, $(_: $t),*) -> Result<ClassName> {
            Err(bad_ext())
        })*
    };
}

impl<'a> ser::Serializer for ExtShape<'a> {
    type Ok = ClassName;
    type Error = Error;
    type SerializeSeq = Impossible<ClassName, Error>;
    type SerializeTuple = Impossible<ClassName, Error>;
    type SerializeTupleStruct = Impossible<ClassName, Error>;
    type SerializeTupleVariant = Impossible<ClassName, Error>;
    type SerializeMap = Impossible<ClassName, Error>;
    type SerializeStruct = ExtShapeStruct<'a>;
    type SerializeStructVariant = Impossible<ClassName, Error>;

    fn is_human_readable(&self) -> bool {
        false
    }

    shape_bad! {
        serialize_bool(bool); serialize_i8(i8); serialize_i16(i16); serialize_i32(i32);
        serialize_i64(i64); serialize_i128(i128); serialize_u8(u8); serialize_u16(u16);
        serialize_u32(u32); serialize_u64(u64); serialize_u128(u128); serialize_f32(f32);
        serialize_f64(f64); serialize_char(char); serialize_str(&str); serialize_bytes(&[u8]);
        serialize_none(); serialize_unit(); serialize_unit_struct(&'static str);
        serialize_unit_variant(&'static str, u32, &'static str);
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<ClassName> {
        Err(bad_ext())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<ClassName> {
        Err(bad_ext())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<ClassName> {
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

    fn serialize_struct(self, _: &'static str, len: usize) -> Result<ExtShapeStruct<'a>> {
        if len != EXT_FIELDS.len() {
            return Err(bad_ext());
        }
        Ok(ExtShapeStruct {
            budget: self.0,
            class: None,
            body: false,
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

impl ser::SerializeStruct for ExtShapeStruct<'_> {
    type Ok = ClassName;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        match (key, self.class.is_some(), self.body) {
            ("class_name", false, false) => {
                let budget = self.budget;
                let mut class = None;
                value.serialize(KeySer(|name: &str| {
                    crate::write::take(budget, name.len())?;
                    class = Some(ClassName {
                        name: name.into(),
                        budget: budget.clone(),
                    });
                    Ok(())
                }))?;
                self.class = class;
                if self.class.is_none() {
                    return Err(bad_ext());
                }
                Ok(())
            }
            // The body is serialised for real later; its own errors are
            // its own.
            ("body", true, false) => {
                self.body = true;
                Ok(())
            }
            _ => Err(bad_ext()),
        }
    }

    fn end(self) -> Result<ClassName> {
        match self.class {
            Some(class) if self.body => Ok(class),
            _ => Err(bad_ext()),
        }
    }
}

// ---------------------------------------------------------------------------
// Date.

impl Serialize for Date {
    fn serialize<S: ser::Serializer>(
        &self,
        serializer: S,
    ) -> core::result::Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(MAGIC_DATE, &self.millis)
    }
}

impl<'de> de::Deserialize<'de> for Date {
    fn deserialize<D: de::Deserializer<'de>>(
        deserializer: D,
    ) -> core::result::Result<Date, D::Error> {
        struct DateVisitor;

        impl<'de> Visitor<'de> for DateVisitor {
            type Value = Date;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a date (milliseconds since the epoch)")
            }

            fn visit_newtype_struct<D: de::Deserializer<'de>>(
                self,
                d: D,
            ) -> core::result::Result<Date, D::Error> {
                f64::deserialize(d).map(Date::from_millis)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> core::result::Result<Date, E> {
                Ok(Date::from_millis(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> core::result::Result<Date, E> {
                Ok(Date::from_millis(v as f64))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> core::result::Result<Date, E> {
                Ok(Date::from_millis(v as f64))
            }
        }

        deserializer.deserialize_newtype_struct(MAGIC_DATE, DateVisitor)
    }
}
