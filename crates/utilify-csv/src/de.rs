//! Deserializing records with serde.

use core::cell::Cell;
use core::marker::PhantomData;

use serde::de::{
    self, DeserializeSeed, EnumAccess, Error as _, IntoDeserializer, MapAccess, SeqAccess,
    Unexpected, VariantAccess, Visitor,
};

use crate::error::{Error, ErrorKind, Position, Result};
use crate::read::ReadOptions;
use crate::record::{ByteRecord, StringRecord};
use crate::slice::SliceReader;

/// Where a record's fields come from.
#[derive(Clone, Copy)]
enum Src<'de, 'r> {
    /// The whole buffer lives for `'de`.
    All(&'de [u8]),
    /// A record buffer, some of whose fields are contiguous runs of the
    /// `'de` input (at the given offsets).
    Spans(&'r [u8], &'r [Option<u64>], &'de [u8]),
    /// A transient buffer.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    None(&'r [u8]),
}

/// The fields of one record, for deserializing.
#[derive(Clone, Copy)]
pub(crate) struct Fields<'de, 'r> {
    src: Src<'de, 'r>,
    ends: &'r [usize],
}

/// One field's bytes: borrowed for `'de`, or only for the call.
#[derive(Clone, Copy)]
enum Bytes<'de, 'r> {
    Borrowed(&'de [u8]),
    Transient(&'r [u8]),
}

impl<'de, 'r> Fields<'de, 'r> {
    pub(crate) fn bytes(r: &'de ByteRecord) -> Fields<'de, 'de> {
        Fields {
            src: Src::All(&r.data),
            ends: &r.ends,
        }
    }

    pub(crate) fn strs(r: &'de StringRecord) -> Fields<'de, 'de> {
        Fields {
            src: Src::All(r.as_str().as_bytes()),
            ends: r.ends(),
        }
    }

    /// A record read from `input`, borrowing the fields that are contiguous
    /// in it.
    pub(crate) fn slice(
        r: &'r ByteRecord,
        spans: &'r [Option<u64>],
        input: &'de [u8],
    ) -> Fields<'de, 'r> {
        Fields {
            src: Src::Spans(&r.data, spans, input),
            ends: &r.ends,
        }
    }

    pub(crate) fn slice_text(
        r: &'r StringRecord,
        spans: &'r [Option<u64>],
        input: &'de [u8],
    ) -> Fields<'de, 'r> {
        Fields {
            src: Src::Spans(r.as_str().as_bytes(), spans, input),
            ends: r.ends(),
        }
    }

    /// A transient record (nothing borrowed for `'de`).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn transient(r: &'r ByteRecord) -> Fields<'de, 'r> {
        Fields {
            src: Src::None(&r.data),
            ends: &r.ends,
        }
    }

    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn transient_strs(r: &'r StringRecord) -> Fields<'de, 'r> {
        Fields {
            src: Src::None(r.as_str().as_bytes()),
            ends: r.ends(),
        }
    }

    fn len(&self) -> usize {
        self.ends.len()
    }

    fn get(&self, i: usize) -> Bytes<'de, 'r> {
        let end = self.ends[i];
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        match self.src {
            Src::All(d) => Bytes::Borrowed(&d[start..end]),
            Src::None(d) => Bytes::Transient(&d[start..end]),
            Src::Spans(d, spans, input) => {
                let len = end - start;
                match spans.get(i).copied().flatten() {
                    Some(at) => {
                        let at = usize::try_from(at).unwrap_or(usize::MAX);
                        match input.get(at..at.saturating_add(len)) {
                            Some(b) => Bytes::Borrowed(b),
                            None => Bytes::Transient(&d[start..end]),
                        }
                    }
                    None => Bytes::Transient(&d[start..end]),
                }
            }
        }
    }
}

/// Deserializes one record. Errors without a position get the record's,
/// with the index of the field being deserialized.
pub(crate) fn deserialize_record<'de, T: de::Deserialize<'de>>(
    fields: Fields<'de, '_>,
    headers: Option<Fields<'de, '_>>,
    position: Option<Position>,
) -> Result<T> {
    deserialize_record_seed(PhantomData::<T>, fields, headers, position)
}

/// [`deserialize_record`] with a seed.
pub(crate) fn deserialize_record_seed<'de, S: DeserializeSeed<'de>>(
    seed: S,
    fields: Fields<'de, '_>,
    headers: Option<Fields<'de, '_>>,
    position: Option<Position>,
) -> Result<S::Value> {
    let current = Cell::new(0usize);
    let pos = position.unwrap_or_default();
    let names = headers.map(|h| Names { fields: h });
    let mut d = RecordDe {
        fields,
        names,
        pos,
        current: &current,
    };
    seed.deserialize(&mut d).map_err(|e| {
        if e.position().is_some() {
            return e;
        }
        let mut at = pos;
        at.field = current.get() as u64;
        e.with_position(at)
    })
}

/// Header names (borrowed for `'de` where the source allows).
#[derive(Clone, Copy)]
struct Names<'de, 'hr> {
    fields: Fields<'de, 'hr>,
}

struct RecordDe<'de, 'r, 'hr, 'c> {
    fields: Fields<'de, 'r>,
    names: Option<Names<'de, 'hr>>,
    pos: Position,
    current: &'c Cell<usize>,
}

impl<'de> RecordDe<'de, '_, '_, '_> {
    /// Deserializes by position a target that takes a fixed number of
    /// fields (tuple, tuple struct, struct without a header): fields left
    /// over are an error, not silently dropped.
    fn exact<V: Visitor<'de>>(&self, visitor: V) -> Result<V::Value> {
        let mut seq = Positional { de: self, next: 0 };
        let v = visitor.visit_seq(&mut seq)?;
        if seq.next < self.fields.len() {
            self.current.set(seq.next);
            return Err(Error::custom(alloc::format!(
                "the record has {} fields, the target takes {}",
                self.fields.len(),
                seq.next
            )));
        }
        Ok(v)
    }

    fn field(&self, i: usize) -> FieldDe<'de, '_> {
        self.current.set(i);
        let mut pos = self.pos;
        pos.field = i as u64;
        FieldDe {
            bytes: self.fields.get(i),
            pos,
        }
    }

    fn single(&self) -> Result<FieldDe<'de, '_>> {
        if self.fields.len() != 1 {
            return Err(Error::custom(alloc::format!(
                "expected a record of one field, found {} fields",
                self.fields.len()
            )));
        }
        Ok(self.field(0))
    }
}

macro_rules! single_field {
    ($($m:ident)*) => {
        $(
            fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
                self.single()?.$m(visitor)
            }
        )*
    };
}

impl<'de> de::Deserializer<'de> for &mut RecordDe<'de, '_, '_, '_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.names.is_some() {
            self.deserialize_map(visitor)
        } else {
            self.deserialize_seq(visitor)
        }
    }

    single_field! {
        deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
        deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char deserialize_str
        deserialize_string deserialize_bytes deserialize_byte_buf deserialize_identifier
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    /// A unit record is one empty field (fields are never silently
    /// dropped).
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.single()?.deserialize_unit(visitor)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        self.single()?.deserialize_unit_struct(name, visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_seq(Positional { de: self, next: 0 })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value> {
        self.exact(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.exact(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.names.is_none() {
            return Err(Error::custom(
                "a map needs a header record (ReadOptions::has_headers)",
            ));
        }
        visitor.visit_map(Named { de: self, next: 0 })
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        if self.names.is_some() {
            visitor.visit_map(Named { de: self, next: 0 })
        } else {
            self.exact(visitor)
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.single()?.deserialize_enum(name, variants, visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }
}

/// The fields by position.
struct Positional<'a, 'de, 'r, 'hr, 'c> {
    de: &'a RecordDe<'de, 'r, 'hr, 'c>,
    next: usize,
}

impl<'de> SeqAccess<'de> for Positional<'_, 'de, '_, '_, '_> {
    type Error = Error;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.next >= self.de.fields.len() {
            return Ok(None);
        }
        let i = self.next;
        self.next += 1;
        seed.deserialize(self.de.field(i)).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.de.fields.len() - self.next)
    }
}

/// The fields by header name (as far as both the header and the record go).
struct Named<'a, 'de, 'r, 'hr, 'c> {
    de: &'a RecordDe<'de, 'r, 'hr, 'c>,
    next: usize,
}

impl Named<'_, '_, '_, '_, '_> {
    fn len(&self) -> usize {
        let names = self.de.names.map_or(0, |n| n.fields.len());
        names.min(self.de.fields.len())
    }
}

impl<'de> MapAccess<'de> for Named<'_, 'de, '_, '_, '_> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.next >= self.len() {
            return Ok(None);
        }
        let Some(names) = self.de.names else {
            return Ok(None);
        };
        let i = self.next;
        self.de.current.set(i);
        let mut pos = self.de.pos;
        pos.field = i as u64;
        let key = FieldDe {
            bytes: names.fields.get(i),
            pos,
        };
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let i = self.next;
        self.next += 1;
        seed.deserialize(self.de.field(i))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.len() - self.next)
    }
}

/// One field.
struct FieldDe<'de, 'r> {
    bytes: Bytes<'de, 'r>,
    pos: Position,
}

enum Str<'de, 'r> {
    Borrowed(&'de str),
    Transient(&'r str),
}

impl<'de, 'r> FieldDe<'de, 'r> {
    fn utf8_error(&self) -> Error {
        Error::at(ErrorKind::InvalidUtf8, self.pos)
    }

    fn str(&self) -> Result<Str<'de, 'r>> {
        // Checked here, once per field use: O(field).
        match self.bytes {
            Bytes::Borrowed(b) => core::str::from_utf8(b)
                .map(Str::Borrowed)
                .map_err(|_| self.utf8_error()),
            Bytes::Transient(b) => core::str::from_utf8(b)
                .map(Str::Transient)
                .map_err(|_| self.utf8_error()),
        }
    }

    fn text(&self) -> Result<&str> {
        Ok(match self.str()? {
            Str::Borrowed(s) => s,
            Str::Transient(s) => s,
        })
    }

    fn is_empty(&self) -> bool {
        match self.bytes {
            Bytes::Borrowed(b) => b.is_empty(),
            Bytes::Transient(b) => b.is_empty(),
        }
    }

    fn parse<T: core::str::FromStr, V: Visitor<'de>>(&self, visitor: &V) -> Result<T> {
        let s = self.text()?;
        s.parse()
            .map_err(|_| Error::invalid_value(Unexpected::Str(s), visitor))
    }
}

macro_rules! parse_number {
    ($($m:ident $t:ty => $visit:ident)*) => {
        $(
            fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
                let n: $t = self.parse(&visitor)?;
                visitor.$visit(n)
            }
        )*
    };
}

impl<'de> de::Deserializer<'de> for FieldDe<'de, '_> {
    type Error = Error;

    /// CSV has no types: any field is its text (or its bytes, when it is
    /// not UTF-8).
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.str() {
            Ok(Str::Borrowed(s)) => visitor.visit_borrowed_str(s),
            Ok(Str::Transient(s)) => visitor.visit_str(s),
            Err(_) => match self.bytes {
                Bytes::Borrowed(b) => visitor.visit_borrowed_bytes(b),
                Bytes::Transient(b) => visitor.visit_bytes(b),
            },
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.text()? {
            "true" => visitor.visit_bool(true),
            "false" => visitor.visit_bool(false),
            s => Err(Error::invalid_value(Unexpected::Str(s), &visitor)),
        }
    }

    parse_number! {
        deserialize_i8 i8 => visit_i8
        deserialize_i16 i16 => visit_i16
        deserialize_i32 i32 => visit_i32
        deserialize_i64 i64 => visit_i64
        deserialize_i128 i128 => visit_i128
        deserialize_u8 u8 => visit_u8
        deserialize_u16 u16 => visit_u16
        deserialize_u32 u32 => visit_u32
        deserialize_u64 u64 => visit_u64
        deserialize_u128 u128 => visit_u128
        deserialize_f32 f32 => visit_f32
        deserialize_f64 f64 => visit_f64
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let s = self.text()?;
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => visitor.visit_char(c),
            _ => Err(Error::invalid_value(Unexpected::Str(s), &visitor)),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.str()? {
            Str::Borrowed(s) => visitor.visit_borrowed_str(s),
            Str::Transient(s) => visitor.visit_str(s),
        }
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.bytes {
            Bytes::Borrowed(b) => visitor.visit_borrowed_bytes(b),
            Bytes::Transient(b) => visitor.visit_bytes(b),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    /// An empty field is `None`.
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.is_empty() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.is_empty() {
            visitor.visit_unit()
        } else {
            let s = self.text()?;
            Err(Error::invalid_value(Unexpected::Str(s), &visitor))
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, _: V) -> Result<V::Value> {
        Err(Error::custom("a field cannot hold a sequence"))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value> {
        Err(Error::custom("a field cannot hold a tuple"))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: usize,
        _: V,
    ) -> Result<V::Value> {
        Err(Error::custom("a field cannot hold a tuple struct"))
    }

    fn deserialize_map<V: Visitor<'de>>(self, _: V) -> Result<V::Value> {
        Err(Error::custom("a field cannot hold a map"))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        _: V,
    ) -> Result<V::Value> {
        Err(Error::custom(
            "a field cannot hold a struct (use #[serde(flatten)] to spread one over fields)",
        ))
    }

    /// Unit variants, by name.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_enum(Variant { field: self })
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_str(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }
}

struct Variant<'de, 'r> {
    field: FieldDe<'de, 'r>,
}

impl<'de, 'r> EnumAccess<'de> for Variant<'de, 'r> {
    type Error = Error;
    type Variant = UnitOnly;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, UnitOnly)> {
        let v = seed.deserialize(self.field)?;
        Ok((v, UnitOnly))
    }
}

struct UnitOnly;

impl<'de> VariantAccess<'de> for UnitOnly {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _: T) -> Result<T::Value> {
        Err(Error::custom("a field can only hold a unit variant"))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value> {
        Err(Error::custom("a field can only hold a unit variant"))
    }

    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], _: V) -> Result<V::Value> {
        Err(Error::custom("a field can only hold a unit variant"))
    }
}

impl<'de> IntoDeserializer<'de, Error> for FieldDe<'de, '_> {
    type Deserializer = Self;
    fn into_deserializer(self) -> Self {
        self
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A source of records for [`Deserializer`]: a [`SliceReader`] (fields may
/// borrow from the input) or a `Reader`. Sealed.
pub trait RecordSource<'de>: sealed::Sealed {
    /// Reads the next record and deserializes it with `seed`; `Ok(None)` at
    /// the end.
    #[doc(hidden)]
    fn next_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>>;
}

impl sealed::Sealed for SliceReader<'_> {}

impl<'de> RecordSource<'de> for SliceReader<'de> {
    fn next_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        self.deserialize_seed(seed)
    }
}

#[cfg(feature = "std")]
impl<R: std::io::Read> sealed::Sealed for crate::Reader<R> {}

#[cfg(feature = "std")]
impl<'de, R: std::io::Read> RecordSource<'de> for crate::Reader<R> {
    fn next_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        self.deserialize_seed(seed)
    }
}

/// A serde deserializer for a whole CSV document: a sequence of records
/// (`Vec<Row>`, or any sequence type), each deserialized as
/// [`StringRecord::deserialize`] describes (by header name with
/// [`has_headers`](ReadOptions::has_headers), else by position).
///
/// Over a slice ([`from_slice`](Deserializer::from_slice),
/// [`from_str`](Deserializer::from_str)) string and bytes fields may borrow
/// from the input; over a `Reader`
/// (`from_reader`) the target must own its
/// data. Memory: one record at a time, besides what the target builds.
///
/// ```
/// use serde::Deserialize;
/// use utilify_csv::{Deserializer, ReadOptions};
///
/// #[derive(Deserialize, Debug, PartialEq)]
/// struct Row<'a> {
///     name: &'a str,
///     qty: u32,
/// }
/// let text = "name,qty\r\nWidget,3\r\n";
/// let mut de = Deserializer::from_str(text, &ReadOptions::RFC4180)?;
/// let rows = Vec::<Row>::deserialize(&mut de)?;
/// de.end()?;
/// assert_eq!(rows, [Row { name: "Widget", qty: 3 }]);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug)]
pub struct Deserializer<S> {
    source: S,
}

impl<'de> Deserializer<SliceReader<'de>> {
    /// A deserializer over bytes.
    pub fn from_slice(input: &'de [u8], opts: &ReadOptions) -> Result<Self> {
        Ok(Deserializer {
            source: SliceReader::new(input, opts)?,
        })
    }

    /// A deserializer over text.
    #[allow(clippy::should_implement_trait)] // takes options; not `FromStr`
    pub fn from_str(input: &'de str, opts: &ReadOptions) -> Result<Self> {
        Deserializer::from_slice(input.as_bytes(), opts)
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl<R: std::io::Read> Deserializer<crate::Reader<R>> {
    /// A deserializer over a reader.
    pub fn from_reader(reader: R, opts: &ReadOptions) -> Result<Self> {
        Ok(Deserializer {
            source: crate::Reader::new(reader, opts)?,
        })
    }
}

impl<S> Deserializer<S> {
    /// A deserializer over a record source.
    pub fn new(source: S) -> Self {
        Deserializer { source }
    }

    /// The record source.
    pub fn into_inner(self) -> S {
        self.source
    }
}

impl<'de, S: RecordSource<'de>> Deserializer<S> {
    /// Checks that no record is left (for targets that take a fixed number
    /// of records, such as tuples).
    pub fn end(&mut self) -> Result<()> {
        match self.source.next_seed(PhantomData::<de::IgnoredAny>)? {
            None => Ok(()),
            Some(_) => Err(Error::custom("more records than the target holds")),
        }
    }
}

struct Records<'a, S> {
    source: &'a mut S,
}

impl<'de, S: RecordSource<'de>> SeqAccess<'de> for Records<'_, S> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        self.source.next_seed(seed)
    }
}

macro_rules! not_a_document {
    ($($m:ident)*) => {
        $(
            fn $m<V: Visitor<'de>>(self, _: V) -> Result<V::Value> {
                Err(Error::custom("a CSV document deserializes into a sequence of records"))
            }
        )*
    };
}

impl<'de, S: RecordSource<'de>> de::Deserializer<'de> for &mut Deserializer<S> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_seq(Records {
            source: &mut self.source,
        })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    not_a_document! {
        deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_f32
        deserialize_f64 deserialize_char deserialize_str deserialize_string
        deserialize_bytes deserialize_byte_buf deserialize_option deserialize_unit
        deserialize_map deserialize_identifier
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, _: V) -> Result<V::Value> {
        Err(Error::custom(
            "a CSV document deserializes into a sequence of records",
        ))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        _: V,
    ) -> Result<V::Value> {
        Err(Error::custom(
            "a CSV document deserializes into a sequence of records (deserialize Vec<T>)",
        ))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        _: V,
    ) -> Result<V::Value> {
        Err(Error::custom(
            "a CSV document deserializes into a sequence of records",
        ))
    }
}

/// Deserializes CSV text (strict RFC 4180 with a header,
/// [`ReadOptions::RFC4180`]) into a sequence of records; string fields may
/// borrow from `text`. Time O(n) plus what `T` builds.
///
/// ```
/// #[derive(serde::Deserialize)]
/// struct Row {
///     city: String,
///     pop: u64,
/// }
/// let rows: Vec<Row> = utilify_csv::from_str("city,pop\r\nOslo,709037\r\n")?;
/// assert_eq!(rows[0].pop, 709_037);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn from_str<'de, T: de::Deserialize<'de>>(text: &'de str) -> Result<T> {
    from_slice(text.as_bytes())
}

/// Deserializes CSV bytes (see [`from_str`]). String fields that are not
/// UTF-8 are [`ErrorKind::InvalidUtf8`]; bytes fields take any bytes.
pub fn from_slice<'de, T: de::Deserialize<'de>>(input: &'de [u8]) -> Result<T> {
    let mut de = Deserializer::from_slice(input, &ReadOptions::RFC4180)?;
    let v = T::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}

/// Deserializes CSV from a reader (see [`from_str`]), one record at a time.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn from_reader<R: std::io::Read, T: de::DeserializeOwned>(reader: R) -> Result<T> {
    let mut de = Deserializer::from_reader(reader, &ReadOptions::RFC4180)?;
    let v = T::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}
