//! A serde `Deserializer` for the binary encoding, driven by the schema:
//! values are decoded straight into the visitor's type (no `Datum` in
//! between), and strings and bytes are borrowed from the input.

use ::serde::de::{
    self, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};

use crate::decode::{DecodeOptions, Decoder, Reader, map_entry_min};
use crate::error::Error;
use crate::prelude::*;
use crate::schema::{Schema, Type, TypeId};

/// The default nesting limit of the serde entry points: serde
/// deserialisation recurses on the call stack (once per nesting level, in
/// the visitor's code), so it is lower than the decoder's
/// [`DEFAULT_MAX_DEPTH`](crate::DEFAULT_MAX_DEPTH).
pub const SERDE_MAX_DEPTH: usize = 128;

/// Decoding state shared by every value of one input.
pub struct Deserializer<'de, 's> {
    r: Reader<'de>,
    schema: &'s Schema,
    opts: DecodeOptions,
    zero_size_items: u64,
    depth: usize,
}

impl<'de, 's> Deserializer<'de, 's> {
    /// A deserializer of values of `schema` from `input`. The nesting limit
    /// is `options.max_depth` (the [`from_slice`](crate::serde::from_slice)
    /// helpers use [`SERDE_MAX_DEPTH`]).
    ///
    /// Cost: O(1).
    pub fn new(input: &'de [u8], schema: &'s Schema, options: &DecodeOptions) -> Self {
        Deserializer {
            r: Reader::new(input, 0, None),
            schema,
            opts: *options,
            zero_size_items: 0,
            depth: 0,
        }
    }

    /// Bytes consumed so far. O(1).
    pub fn position(&self) -> usize {
        self.r.pos
    }

    /// Fails with [`Error::TrailingData`] unless all input was used.
    ///
    /// Cost: O(1).
    pub fn end(&self) -> Result<(), Error> {
        if self.r.remaining() != 0 {
            return Err(Error::TrailingData {
                offset: self.r.pos,
                block: None,
            });
        }
        Ok(())
    }

    /// A deserializer for one value of the schema's root type.
    ///
    /// Cost: O(1).
    pub fn value<'a>(&'a mut self) -> ValueDeserializer<'a, 'de, 's> {
        let root = self.schema.root();
        ValueDeserializer {
            de: self,
            ty: root,
            field: false,
        }
    }

    fn decoder(&self) -> Decoder<'s, '_> {
        let mut d = Decoder::new(self.schema, &self.opts);
        d.zero_size_items = self.zero_size_items;
        d
    }

    fn block_header(&mut self, min: u64) -> Result<(u64, Option<usize>), Error> {
        let mut d = Decoder::new(self.schema, &self.opts);
        d.zero_size_items = self.zero_size_items;
        let r = d.block_header(&mut self.r, min)?;
        self.zero_size_items = d.zero_size_items;
        Ok(r)
    }

    fn enter(&mut self) -> Result<(), Error> {
        if self.depth >= self.opts.max_depth {
            return Err(Error::DepthLimitExceeded {
                offset: self.r.offset(),
                block: None,
            });
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn string(&mut self) -> Result<Str<'de>, Error> {
        let n = self.r.length()?;
        let start = self.r.offset();
        let b = self.r.bytes(n)?;
        match core::str::from_utf8(b) {
            Ok(s) => Ok(Str::Borrowed(s)),
            Err(_) if self.opts.lossy_utf8 => {
                Ok(Str::Owned(String::from_utf8_lossy(b).into_owned()))
            }
            Err(e) => Err(self
                .r
                .invalid_at(start + e.valid_up_to(), "invalid UTF-8 in string")),
        }
    }

    fn index(&mut self, len: usize, what: &str) -> Result<u32, Error> {
        let at = self.r.offset();
        let i = self.r.long()?;
        if i < 0 || i as u64 >= len as u64 {
            return Err(self
                .r
                .invalid_at(at, format!("{what} index {i} out of range")));
        }
        Ok(i as u32)
    }
}

enum Str<'de> {
    Borrowed(&'de str),
    Owned(String),
}

/// A deserializer for one value of a given type (see
/// [`Deserializer::value`]).
pub struct ValueDeserializer<'a, 'de, 's> {
    de: &'a mut Deserializer<'de, 's>,
    ty: TypeId,
    /// A record field (its zero-size parts were charged by the record).
    field: bool,
}

impl<'a, 'de, 's> ValueDeserializer<'a, 'de, 's> {
    fn at(&mut self, ty: TypeId, field: bool) -> ValueDeserializer<'_, 'de, 's> {
        ValueDeserializer {
            de: self.de,
            ty,
            field,
        }
    }

    fn t(&self) -> &'s Type {
        self.de.schema.get(self.ty)
    }

    /// Charges a record's zero-size parts, as the decoder does.
    fn charge_record(&mut self) -> Result<(), Error> {
        let schema = self.de.schema;
        let prepaid = schema.min_size(self.ty) == 0 && self.field;
        if !prepaid {
            let n = schema.zero_size_part(self.ty);
            if n > 0 {
                let mut d = self.de.decoder();
                let at = self.de.r.offset();
                d.charge_zero_size(&self.de.r, n, at)?;
                self.de.zero_size_items = d.zero_size_items;
            }
        }
        Ok(())
    }

    fn bytes_like<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.t() {
            Type::Bytes => {
                let n = self.de.r.length()?;
                v.visit_borrowed_bytes(self.de.r.bytes(n)?)
            }
            Type::Fixed(f) => v.visit_borrowed_bytes(self.de.r.bytes(f.size)?),
            Type::String => match self.de.string()? {
                Str::Borrowed(s) => v.visit_borrowed_bytes(s.as_bytes()),
                Str::Owned(s) => v.visit_byte_buf(s.into_bytes()),
            },
            _ => self.deserialize_any_inner(v),
        }
    }

    // The dispatch is split into one small function per kind: serde
    // recursion passes through these frames once per nesting level, and an
    // unoptimised build gives a function one frame for all its arms.
    fn deserialize_any_inner<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.t() {
            Type::Array(items) => {
                let items = *items;
                self.array(items, v)
            }
            Type::Map(values) => {
                let values = *values;
                self.map(values, v)
            }
            Type::Record(_) => self.record(v),
            Type::Union(_) => self.union(v),
            _ => self.scalar(v),
        }
    }

    #[inline(never)]
    fn scalar<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.t() {
            Type::Boolean => {
                let at = self.de.r.offset();
                match self.de.r.bytes(1)?[0] {
                    0 => v.visit_bool(false),
                    1 => v.visit_bool(true),
                    b => Err(self
                        .de
                        .r
                        .invalid_at(at, format!("invalid boolean byte {b:#04x}"))),
                }
            }
            Type::Int => v.visit_i32(self.de.r.int()?),
            Type::Long => v.visit_i64(self.de.r.long()?),
            Type::Float => {
                let b = self.de.r.bytes(4)?;
                v.visit_f32(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            Type::Double => {
                let b = self.de.r.bytes(8)?;
                let mut a = [0u8; 8];
                a.copy_from_slice(b);
                v.visit_f64(f64::from_le_bytes(a))
            }
            Type::Bytes | Type::Fixed(_) => self.bytes_like(v),
            Type::String => match self.de.string()? {
                Str::Borrowed(s) => v.visit_borrowed_str(s),
                Str::Owned(s) => v.visit_string(s),
            },
            Type::Enum(e) => {
                let i = self.de.index(e.symbols.len(), "enum")?;
                v.visit_str(&e.symbols[i as usize])
            }
            _ => v.visit_unit(),
        }
    }

    #[inline(never)]
    fn array<V: Visitor<'de>>(self, items: TypeId, v: V) -> Result<V::Value, Error> {
        // The block count first, then the level (where the decoder checks).
        let (left, end) = self.de.block_header(self.de.schema.min_size(items))?;
        self.de.enter()?;
        let mut st = Progress {
            left,
            end,
            done: left == 0,
            value_pending: false,
        };
        let r = v.visit_seq(Seq {
            de: self.de,
            items,
            st: &mut st,
        })?;
        Seq {
            de: self.de,
            items,
            st: &mut st,
        }
        .finish()?;
        self.de.leave();
        Ok(r)
    }

    #[inline(never)]
    fn map<V: Visitor<'de>>(self, values: TypeId, v: V) -> Result<V::Value, Error> {
        let min = map_entry_min(self.de.schema, values);
        let (left, end) = self.de.block_header(min)?;
        self.de.enter()?;
        let mut st = Progress {
            left,
            end,
            done: left == 0,
            value_pending: false,
        };
        let r = v.visit_map(MapEntries {
            de: self.de,
            values,
            st: &mut st,
        })?;
        MapEntries {
            de: self.de,
            values,
            st: &mut st,
        }
        .finish()?;
        self.de.leave();
        Ok(r)
    }

    #[inline(never)]
    fn record<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value, Error> {
        self.de.enter()?;
        self.charge_record()?;
        let mut next = 0;
        let r = v.visit_map(Fields {
            de: self.de,
            record: self.ty,
            next: &mut next,
        })?;
        all_fields_read(self.de.schema, self.ty, next)?;
        self.de.leave();
        Ok(r)
    }

    #[inline(never)]
    fn union<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value, Error> {
        let Type::Union(branches) = self.t() else {
            return Err(Error::Custom("not a union".into()));
        };
        let i = self.de.index(branches.len(), "union")?;
        self.de.enter()?;
        let r = self
            .at(branches[i as usize], false)
            .deserialize_any_inner(v);
        self.de.leave();
        r
    }
}

/// Where a collection's reading stands (kept outside the access value,
/// which the visitor consumes, so it can be checked afterwards).
struct Progress {
    left: u64,
    end: Option<usize>,
    done: bool,
    /// A map key was read and its value not yet.
    value_pending: bool,
}

struct Seq<'a, 'de, 's> {
    de: &'a mut Deserializer<'de, 's>,
    items: TypeId,
    st: &'a mut Progress,
}

impl<'de> SeqAccess<'de> for Seq<'_, 'de, '_> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        if self.st.done {
            return Ok(None);
        }
        if self.st.left == 0 {
            Decoder::check_block_end(&self.de.r, self.st.end)?;
            let min = self.de.schema.min_size(self.items);
            let (left, end) = self.de.block_header(min)?;
            if left == 0 {
                self.st.done = true;
                return Ok(None);
            }
            self.st.left = left;
            self.st.end = end;
        }
        self.st.left -= 1;
        seed.deserialize(ValueDeserializer {
            de: self.de,
            ty: self.items,
            field: false,
        })
        .map(Some)
    }
}

struct MapEntries<'a, 'de, 's> {
    de: &'a mut Deserializer<'de, 's>,
    values: TypeId,
    st: &'a mut Progress,
}

impl<'de> MapAccess<'de> for MapEntries<'_, 'de, '_> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        if self.st.done {
            return Ok(None);
        }
        if self.st.value_pending {
            return Err(de::Error::custom("a map key was read without its value"));
        }
        if self.st.left == 0 {
            Decoder::check_block_end(&self.de.r, self.st.end)?;
            let min = map_entry_min(self.de.schema, self.values);
            let (left, end) = self.de.block_header(min)?;
            if left == 0 {
                self.st.done = true;
                return Ok(None);
            }
            self.st.left = left;
            self.st.end = end;
        }
        // The entry counts as read once its value is.
        self.st.value_pending = true;
        match self.de.string()? {
            Str::Borrowed(s) => seed.deserialize(BorrowedStr(s)).map(Some),
            Str::Owned(s) => seed.deserialize(s.into_deserializer()).map(Some),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        if !self.st.value_pending {
            return Err(de::Error::custom(
                "a map value was asked for before its key",
            ));
        }
        let v = seed.deserialize(ValueDeserializer {
            de: self.de,
            ty: self.values,
            field: false,
        })?;
        self.st.value_pending = false;
        self.st.left -= 1;
        Ok(v)
    }
}

struct Fields<'a, 'de, 's> {
    de: &'a mut Deserializer<'de, 's>,
    record: TypeId,
    next: &'a mut usize,
}

impl<'de> MapAccess<'de> for Fields<'_, 'de, '_> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let schema = self.de.schema;
        let Type::Record(r) = schema.get(self.record) else {
            return Ok(None);
        };
        match r.fields.get(*self.next) {
            Some(f) => seed
                .deserialize(f.name.as_str().into_deserializer())
                .map(Some),
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let schema = self.de.schema;
        let Type::Record(r) = schema.get(self.record) else {
            return Err(Error::Custom("not a record".into()));
        };
        let f = r
            .fields
            .get(*self.next)
            .ok_or_else(|| Error::Custom("no more fields".into()))?;
        *self.next += 1;
        seed.deserialize(ValueDeserializer {
            de: self.de,
            ty: f.ty,
            field: true,
        })
    }
}

/// Fields as a sequence (records read as tuples).
struct FieldSeq<'a, 'de, 's> {
    de: &'a mut Deserializer<'de, 's>,
    record: TypeId,
    next: &'a mut usize,
}

impl<'de> SeqAccess<'de> for FieldSeq<'_, 'de, '_> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        let schema = self.de.schema;
        let Type::Record(r) = schema.get(self.record) else {
            return Ok(None);
        };
        let Some(f) = r.fields.get(*self.next) else {
            return Ok(None);
        };
        *self.next += 1;
        seed.deserialize(ValueDeserializer {
            de: self.de,
            ty: f.ty,
            field: true,
        })
        .map(Some)
    }
}

/// The bytes of a `fixed` or `bytes` value as a sequence of `u8`s (for
/// arrays such as `[u8; 16]`).
struct ByteSeq<'de>(core::slice::Iter<'de, u8>);

impl<'de> SeqAccess<'de> for ByteSeq<'de> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        match self.0.next() {
            Some(&b) => seed.deserialize(b.into_deserializer()).map(Some),
            None => Ok(None),
        }
    }
}

/// A borrowed string as a deserializer.
struct BorrowedStr<'de>(&'de str);

impl<'de> de::Deserializer<'de> for BorrowedStr<'de> {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_borrowed_str(self.0)
    }
    ::serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// The names a union branch answers to, as a Rust enum variant: the
/// fullname, the unqualified name, or the type name (`"null"`, `"long"`,
/// `"array"`, …); compared exactly, then ignoring ASCII case.
fn branch_variant(t: &Type, variants: &[&'static str]) -> Option<&'static str> {
    let full;
    let names: [&str; 2] = match t.name() {
        Some(n) => {
            full = n.fullname();
            [full.as_str(), n.name()]
        }
        None => [t.type_name(), t.type_name()],
    };
    for n in names {
        if let Some(v) = variants.iter().find(|v| **v == n) {
            return Some(v);
        }
    }
    for n in names {
        if let Some(v) = variants.iter().find(|v| v.eq_ignore_ascii_case(n)) {
            return Some(v);
        }
    }
    None
}

impl<'de> de::Deserializer<'de> for ValueDeserializer<'_, 'de, '_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        self.deserialize_any_inner(v)
    }

    fn deserialize_option<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value, Error> {
        let schema = self.de.schema;
        if let Type::Union(branches) = schema.get(self.ty) {
            if branches
                .iter()
                .any(|&b| matches!(schema.get(b), Type::Null))
            {
                let i = self.de.index(branches.len(), "union")?;
                let b = branches[i as usize];
                // A union is a nesting level, as in the binary decoder.
                self.de.enter()?;
                let r = if matches!(schema.get(b), Type::Null) {
                    v.visit_none()
                } else {
                    v.visit_some(self.at(b, false))
                };
                self.de.leave();
                return r;
            }
        }
        if matches!(schema.get(self.ty), Type::Null) {
            return v.visit_none();
        }
        v.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        self.deserialize_any_inner(v)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        v: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_any_inner(v)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        v: V,
    ) -> Result<V::Value, Error> {
        v.visit_newtype_struct(self)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        self.bytes_like(v)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        self.bytes_like(v)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.t() {
            Type::Record(_) => {
                self.de.enter()?;
                let mut s = self;
                s.charge_record()?;
                let mut next = 0;
                let r = v.visit_seq(FieldSeq {
                    de: s.de,
                    record: s.ty,
                    next: &mut next,
                })?;
                all_fields_read(s.de.schema, s.ty, next)?;
                s.de.leave();
                Ok(r)
            }
            Type::Fixed(f) => {
                let b = self.de.r.bytes(f.size)?;
                byte_seq(b, v)
            }
            Type::Bytes => {
                let n = self.de.r.length()?;
                let b = self.de.r.bytes(n)?;
                byte_seq(b, v)
            }
            _ => self.deserialize_any_inner(v),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, v: V) -> Result<V::Value, Error> {
        self.deserialize_seq(v)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        v: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(v)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        mut self,
        _name: &'static str,
        variants: &'static [&'static str],
        v: V,
    ) -> Result<V::Value, Error> {
        let schema = self.de.schema;
        match schema.get(self.ty) {
            Type::Enum(e) => {
                let i = self.de.index(e.symbols.len(), "enum")?;
                let sym = e.symbols[i as usize].as_str();
                v.visit_enum(Variant {
                    name: Some(sym),
                    index: i,
                    value: None,
                })
            }
            Type::Union(branches) => {
                let i = self.de.index(branches.len(), "union")?;
                let b = branches[i as usize];
                let name = branch_variant(schema.get(b), variants);
                self.de.enter()?;
                let r = v.visit_enum(Variant {
                    name,
                    index: i,
                    value: Some(self.at(b, false)),
                });
                self.de.leave();
                r
            }
            // A string read as a unit variant.
            Type::String => match self.de.string()? {
                Str::Borrowed(s) => v.visit_enum(s.into_deserializer()),
                Str::Owned(s) => v.visit_enum(s.into_deserializer()),
            },
            _ => self.deserialize_any_inner(v),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        // The value is decoded (and dropped by the visitor): its bytes must
        // be consumed.
        self.deserialize_any_inner(v)
    }

    ::serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        map struct identifier
    }
}

/// An enum or union value as a Rust enum.
struct Variant<'a, 'de, 's> {
    name: Option<&'a str>,
    index: u32,
    value: Option<ValueDeserializer<'a, 'de, 's>>,
}

impl<'a, 'de, 's> EnumAccess<'de> for Variant<'a, 'de, 's> {
    type Error = Error;
    type Variant = VariantValue<'a, 'de, 's>;
    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Error> {
        let v = match self.name {
            Some(n) => seed.deserialize(IntoDeserializer::<Error>::into_deserializer(n))?,
            None => seed.deserialize(IntoDeserializer::<Error>::into_deserializer(self.index))?,
        };
        Ok((v, VariantValue(self.value)))
    }
}

struct VariantValue<'a, 'de, 's>(Option<ValueDeserializer<'a, 'de, 's>>);

impl<'de> VariantAccess<'de> for VariantValue<'_, 'de, '_> {
    type Error = Error;
    fn unit_variant(self) -> Result<(), Error> {
        match self.0 {
            None => Ok(()),
            Some(v) => ::serde::de::IgnoredAny::deserialize(v).map(|_| ()),
        }
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        match self.0 {
            Some(v) => seed.deserialize(v),
            None => Err(de::Error::invalid_type(
                de::Unexpected::UnitVariant,
                &"a newtype variant",
            )),
        }
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Some(v) => de::Deserializer::deserialize_seq(v, visitor),
            None => Err(de::Error::invalid_type(
                de::Unexpected::UnitVariant,
                &"a tuple variant",
            )),
        }
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Some(v) => de::Deserializer::deserialize_map(v, visitor),
            None => Err(de::Error::invalid_type(
                de::Unexpected::UnitVariant,
                &"a struct variant",
            )),
        }
    }
}

use ::serde::Deserialize as _;

impl Seq<'_, '_, '_> {
    /// After the visitor: the array must have been read to its end (all
    /// items, and the terminating block count), as the decoder requires.
    fn finish(&mut self) -> Result<(), Error> {
        if self.st.done {
            return Ok(());
        }
        if self.st.left > 0 {
            return Err(de::Error::custom(
                "the visitor stopped before the end of the array",
            ));
        }
        Decoder::check_block_end(&self.de.r, self.st.end)?;
        let min = self.de.schema.min_size(self.items);
        let (left, _) = self.de.block_header(min)?;
        if left != 0 {
            return Err(de::Error::custom(
                "the visitor stopped before the end of the array",
            ));
        }
        self.st.done = true;
        Ok(())
    }
}

impl MapEntries<'_, '_, '_> {
    /// After the visitor: the map must have been read to its end.
    fn finish(&mut self) -> Result<(), Error> {
        if self.st.done {
            return Ok(());
        }
        if self.st.left > 0 || self.st.value_pending {
            return Err(de::Error::custom(
                "the visitor stopped before the end of the map",
            ));
        }
        Decoder::check_block_end(&self.de.r, self.st.end)?;
        let min = map_entry_min(self.de.schema, self.values);
        let (left, _) = self.de.block_header(min)?;
        if left != 0 {
            return Err(de::Error::custom(
                "the visitor stopped before the end of the map",
            ));
        }
        self.st.done = true;
        Ok(())
    }
}

/// After the visitor: every field of the record must have been read.
fn all_fields_read(schema: &Schema, record: TypeId, next: usize) -> Result<(), Error> {
    match schema.get(record) {
        Type::Record(r) if next < r.fields.len() => Err(de::Error::custom(
            "the visitor stopped before the last field of the record",
        )),
        _ => Ok(()),
    }
}

/// The bytes of a `fixed` or `bytes` value as a sequence; the visitor
/// must take all of them (a `[u8; 1]` cannot hold a 2-byte `fixed`).
fn byte_seq<'de, V: Visitor<'de>>(b: &'de [u8], v: V) -> Result<V::Value, Error> {
    let mut seq = ByteSeq(b.iter());
    let r = v.visit_seq(&mut seq)?;
    if seq.0.len() != 0 {
        return Err(de::Error::invalid_length(
            b.len(),
            &"a sequence of every byte",
        ));
    }
    Ok(r)
}
