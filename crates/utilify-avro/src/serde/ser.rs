//! A serde `Serializer` that builds a [`Datum`] of a schema type from a
//! Rust value, choosing union branches by the kind of value serialized.

use ::serde::ser::{self, Serialize};

use crate::datum::Datum;
use crate::error::Error;
use crate::prelude::*;
use crate::schema::{Schema, Type, TypeId};

/// Serializes Rust values into [`Datum`]s of a schema type (see
/// [`to_datum`](crate::serde::to_datum) for the mapping).
///
/// `Serialize` implementations recurse on the call stack once per nesting
/// level, so the serializer refuses values nested deeper than its limit
/// ([`SERDE_MAX_DEPTH`](crate::serde::SERDE_MAX_DEPTH) by default) with
/// [`Error::DepthLimitExceeded`], before entering the level.
#[derive(Clone, Copy)]
pub struct Serializer<'s> {
    schema: &'s Schema,
    ty: TypeId,
    depth: usize,
    max_depth: usize,
}

impl<'s> Serializer<'s> {
    /// A serializer for values of type `ty`, nesting at most
    /// [`SERDE_MAX_DEPTH`](crate::serde::SERDE_MAX_DEPTH) levels.
    ///
    /// Cost: O(1).
    pub fn new(schema: &'s Schema, ty: TypeId) -> Self {
        Serializer {
            schema,
            ty,
            depth: 0,
            max_depth: crate::serde::SERDE_MAX_DEPTH,
        }
    }

    /// Limit on nesting (records, arrays, maps, union values as enum
    /// variants): each level is one `Serialize` call deeper on the stack.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Enters one nesting level.
    fn enter(&self) -> Result<(), Error> {
        if self.depth >= self.max_depth {
            return Err(Error::DepthLimitExceeded {
                offset: 0,
                block: None,
            });
        }
        Ok(())
    }

    fn t(&self) -> &'s Type {
        self.schema.get(self.ty)
    }

    /// A serializer one level down.
    fn at(&self, ty: TypeId) -> Serializer<'s> {
        Serializer {
            schema: self.schema,
            ty,
            depth: self.depth + 1,
            max_depth: self.max_depth,
        }
    }

    fn mismatch(&self, what: &str) -> Error {
        let t = self.t();
        let name = match t.name() {
            Some(n) => format!("{} {}", t.type_name(), n.excerpt()),
            None => t.type_name().to_owned(),
        };
        Error::mismatch("/", format!("cannot serialize {what} as {name}"))
    }

    /// For a union: the first branch accepting `ok`, wrapped. For other
    /// types: `self` if it accepts.
    fn pick(&self, ok: impl Fn(&Type, TypeId) -> bool) -> Option<(Option<u32>, TypeId)> {
        match self.t() {
            Type::Union(branches) => branches
                .iter()
                .position(|&b| ok(self.schema.get(b), b))
                .map(|i| (Some(i as u32), branches[i])),
            t => ok(t, self.ty).then_some((None, self.ty)),
        }
    }

    /// The same depth, another type (the parts of a compound).
    fn with_ty(&self, ty: TypeId) -> Serializer<'s> {
        Serializer { ty, ..*self }
    }

    /// Wraps a scalar in its union branch: the union is a nesting level,
    /// counted as the decoder counts it.
    fn wrapped(&self, branch: Option<u32>, d: Datum) -> Result<Datum, Error> {
        if branch.is_some() {
            self.enter()?;
        }
        Ok(Self::wrap(branch, d))
    }

    /// A compound chosen as `branch` (if a union) at this serializer's
    /// depth: checks its level (the union's, then its own) and returns the
    /// serializer base for its parts, one level below it.
    fn compound(&self, branch: Option<u32>) -> Result<Serializer<'s>, Error> {
        let level = self.depth + usize::from(branch.is_some());
        if level >= self.max_depth {
            return Err(Error::DepthLimitExceeded {
                offset: 0,
                block: None,
            });
        }
        Ok(Serializer {
            depth: level + 1,
            ..*self
        })
    }

    fn wrap(branch: Option<u32>, d: Datum) -> Datum {
        match branch {
            Some(i) => Datum::Union(i, Box::new(d)),
            None => d,
        }
    }

    fn integer(self, n: i128) -> Result<Datum, Error> {
        let fits32 = i32::try_from(n).is_ok();
        let fits64 = i64::try_from(n).is_ok();
        let picked = self
            .pick(|t, _| matches!(t, Type::Int) && fits32)
            .or_else(|| self.pick(|t, _| matches!(t, Type::Long) && fits64))
            .or_else(|| self.pick(|t, _| matches!(t, Type::Double | Type::Float)));
        let Some((b, ty)) = picked else {
            return Err(self.mismatch(&format!("the integer {n}")));
        };
        let d = match self.schema.get(ty) {
            Type::Int => Datum::Int(n as i32),
            Type::Long => Datum::Long(n as i64),
            Type::Float => Datum::Float(n as f32),
            _ => Datum::Double(n as f64),
        };
        self.wrapped(b, d)
    }

    fn float(self, f: f64, single: bool) -> Result<Datum, Error> {
        let first = |t: &Type| {
            if single {
                matches!(t, Type::Float)
            } else {
                matches!(t, Type::Double)
            }
        };
        let picked = self
            .pick(|t, _| first(t))
            .or_else(|| self.pick(|t, _| matches!(t, Type::Float | Type::Double)));
        let Some((b, ty)) = picked else {
            return Err(self.mismatch("a floating-point number"));
        };
        let d = match self.schema.get(ty) {
            Type::Float => Datum::Float(f as f32),
            _ => Datum::Double(f),
        };
        self.wrapped(b, d)
    }

    /// A union branch named like a Rust enum variant (fullname, unqualified
    /// name or type name; exactly, then ignoring ASCII case), or by index.
    fn variant_branch(&self, variant: &str, index: u32) -> Option<(u32, TypeId)> {
        let Type::Union(branches) = self.t() else {
            return None;
        };
        let name_of = |b: TypeId| {
            let t = self.schema.get(b);
            match t.name() {
                Some(n) => (n.fullname(), n.name().to_owned()),
                None => (t.type_name().to_owned(), t.type_name().to_owned()),
            }
        };
        let exact = branches.iter().position(|&b| {
            let (f, n) = name_of(b);
            f == variant || n == variant
        });
        let loose = || {
            branches.iter().position(|&b| {
                let (f, n) = name_of(b);
                f.eq_ignore_ascii_case(variant) || n.eq_ignore_ascii_case(variant)
            })
        };
        let i = exact
            .or_else(loose)
            .or_else(|| ((index as usize) < branches.len()).then_some(index as usize))?;
        Some((i as u32, branches[i]))
    }
}

/// A sequence being serialized: an array, a record (positionally), or the
/// bytes of a `fixed` / `bytes`.
pub struct SeqSer<'s> {
    s: Serializer<'s>,
    branch: Option<u32>,
    ty: TypeId,
    items: Vec<Datum>,
}

/// A map or struct being serialized: a map, or a record by field name.
pub struct MapSer<'s> {
    s: Serializer<'s>,
    branch: Option<u32>,
    ty: TypeId,
    entries: Vec<(String, Datum)>,
    fields: Vec<Option<Datum>>,
    key: Option<String>,
}

/// A tuple or struct variant: its content, wrapped in a union branch.
pub struct VariantSer<'s> {
    inner: Compound<'s>,
    branch: Option<u32>,
}

enum Compound<'s> {
    Seq(SeqSer<'s>),
    Map(MapSer<'s>),
}

impl<'s> Serializer<'s> {
    fn seq(self) -> Result<SeqSer<'s>, Error> {
        let (branch, ty) = self
            .pick(|t, _| matches!(t, Type::Array(_)))
            .or_else(|| {
                self.pick(|t, _| matches!(t, Type::Record(_) | Type::Fixed(_) | Type::Bytes))
            })
            .ok_or_else(|| self.mismatch("a sequence"))?;
        // A `fixed` or `bytes` written as a sequence of bytes is not a
        // nesting level (only its union is).
        let base = match self.schema.get(ty) {
            Type::Fixed(_) | Type::Bytes => {
                if branch.is_some() {
                    self.enter()?;
                }
                self.with_ty(ty)
            }
            _ => self.compound(branch)?,
        };
        Ok(SeqSer {
            s: base,
            branch,
            ty,
            items: Vec::new(),
        })
    }

    fn map(self, name: Option<&str>) -> Result<MapSer<'s>, Error> {
        let named = |t: &Type| match (name, t) {
            (Some(n), Type::Record(r)) => r.name.name() == n,
            _ => false,
        };
        let (branch, ty) = self
            .pick(|t, _| named(t))
            .or_else(|| {
                if name.is_some() {
                    self.pick(|t, _| matches!(t, Type::Record(_)))
                        .or_else(|| self.pick(|t, _| matches!(t, Type::Map(_))))
                } else {
                    self.pick(|t, _| matches!(t, Type::Map(_)))
                        .or_else(|| self.pick(|t, _| matches!(t, Type::Record(_))))
                }
            })
            .ok_or_else(|| self.mismatch(if name.is_some() { "a struct" } else { "a map" }))?;
        let fields = match self.schema.get(ty) {
            Type::Record(r) => {
                let mut v = Vec::new();
                v.resize_with(r.fields.len(), || None);
                v
            }
            _ => Vec::new(),
        };
        Ok(MapSer {
            s: self.compound(branch)?,
            branch,
            ty,
            entries: Vec::new(),
            fields,
            key: None,
        })
    }
}

impl<'s> ser::Serializer for Serializer<'s> {
    type Ok = Datum;
    type Error = Error;
    type SerializeSeq = SeqSer<'s>;
    type SerializeTuple = SeqSer<'s>;
    type SerializeTupleStruct = SeqSer<'s>;
    type SerializeTupleVariant = VariantSer<'s>;
    type SerializeMap = MapSer<'s>;
    type SerializeStruct = MapSer<'s>;
    type SerializeStructVariant = VariantSer<'s>;

    fn serialize_bool(self, v: bool) -> Result<Datum, Error> {
        let (b, _) = self
            .pick(|t, _| matches!(t, Type::Boolean))
            .ok_or_else(|| self.mismatch("a boolean"))?;
        self.wrapped(b, Datum::Boolean(v))
    }
    fn serialize_i8(self, v: i8) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_i16(self, v: i16) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_i32(self, v: i32) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_i64(self, v: i64) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_i128(self, v: i128) -> Result<Datum, Error> {
        self.integer(v)
    }
    fn serialize_u8(self, v: u8) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_u16(self, v: u16) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_u32(self, v: u32) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_u64(self, v: u64) -> Result<Datum, Error> {
        self.integer(v.into())
    }
    fn serialize_u128(self, v: u128) -> Result<Datum, Error> {
        match i128::try_from(v) {
            Ok(v) => self.integer(v),
            Err(_) => Err(self.mismatch("a 128-bit integer")),
        }
    }
    fn serialize_f32(self, v: f32) -> Result<Datum, Error> {
        self.float(v.into(), true)
    }
    fn serialize_f64(self, v: f64) -> Result<Datum, Error> {
        self.float(v, false)
    }
    fn serialize_char(self, v: char) -> Result<Datum, Error> {
        self.serialize_str(v.encode_utf8(&mut [0u8; 4]))
    }
    fn serialize_str(self, v: &str) -> Result<Datum, Error> {
        let schema = self.schema;
        let picked = self
            .pick(|t, _| matches!(t, Type::String))
            .or_else(|| {
                self.pick(|t, id| {
                    matches!(t, Type::Enum(_)) && schema.enum_symbol_index(id, v).is_some()
                })
            })
            .or_else(|| self.pick(|t, _| matches!(t, Type::Bytes)));
        let Some((b, ty)) = picked else {
            return Err(self.mismatch("a string"));
        };
        let d = match schema.get(ty) {
            Type::Enum(_) => match schema.enum_symbol_index(ty, v) {
                Some(i) => Datum::Enum(i),
                None => {
                    return Err(Error::mismatch(
                        "/",
                        format!("{} is not a symbol of the enum", crate::error::excerpt(v)),
                    ));
                }
            },
            Type::Bytes => Datum::Bytes(v.as_bytes().to_vec()),
            _ => Datum::String(v.to_owned()),
        };
        self.wrapped(b, d)
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Datum, Error> {
        let picked = self
            .pick(|t, _| matches!(t, Type::Bytes))
            .or_else(|| self.pick(|t, _| matches!(t, Type::Fixed(f) if f.size == v.len())));
        let Some((b, ty)) = picked else {
            return Err(self.mismatch(&format!("{} bytes", v.len())));
        };
        let d = match self.schema.get(ty) {
            Type::Fixed(_) => Datum::Fixed(v.to_vec()),
            _ => Datum::Bytes(v.to_vec()),
        };
        self.wrapped(b, d)
    }
    fn serialize_none(self) -> Result<Datum, Error> {
        self.serialize_unit()
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Datum, Error> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<Datum, Error> {
        let (b, _) = self
            .pick(|t, _| matches!(t, Type::Null))
            .ok_or_else(|| self.mismatch("null (a unit or None)"))?;
        self.wrapped(b, Datum::Null)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<Datum, Error> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<Datum, Error> {
        // An enum symbol, possibly inside a union; else a union branch
        // named by the variant (a null branch).
        let schema = self.schema;
        if let Some((b, ty)) = self.pick(|t, id| {
            matches!(t, Type::Enum(_)) && schema.enum_symbol_index(id, variant).is_some()
        }) {
            let i = schema.enum_symbol_index(ty, variant).unwrap_or(0);
            return self.wrapped(b, Datum::Enum(i));
        }
        if let Some((i, ty)) = self.variant_branch(variant, index) {
            self.enter()?;
            return Ok(Datum::Union(i, Box::new(self.at(ty).serialize_unit()?)));
        }
        if let Type::Enum(e) = self.t() {
            if (index as usize) < e.symbols.len()
                && schema.enum_symbol_index(self.ty, variant).is_none()
            {
                return Err(Error::mismatch(
                    "/",
                    format!(
                        "{} is not a symbol of the enum",
                        crate::error::excerpt(variant)
                    ),
                ));
            }
        }
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Datum, Error> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Datum, Error> {
        self.enter()?;
        match self.variant_branch(variant, index) {
            Some((i, ty)) => Ok(Datum::Union(i, Box::new(value.serialize(self.at(ty))?))),
            None => Err(self.mismatch(&format!("the enum variant {variant}"))),
        }
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<SeqSer<'s>, Error> {
        self.seq()
    }
    fn serialize_tuple(self, _len: usize) -> Result<SeqSer<'s>, Error> {
        self.seq()
    }
    fn serialize_tuple_struct(self, _name: &'static str, _len: usize) -> Result<SeqSer<'s>, Error> {
        self.seq()
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<VariantSer<'s>, Error> {
        let (i, ty) = self
            .variant_branch(variant, index)
            .ok_or_else(|| self.mismatch(&format!("the enum variant {variant}")))?;
        // The union is a level before its branch's own.
        self.enter()?;
        Ok(VariantSer {
            inner: Compound::Seq(self.at(ty).seq()?),
            branch: Some(i),
        })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<MapSer<'s>, Error> {
        self.map(None)
    }
    fn serialize_struct(self, name: &'static str, _len: usize) -> Result<MapSer<'s>, Error> {
        self.map(Some(name))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<VariantSer<'s>, Error> {
        let (i, ty) = self
            .variant_branch(variant, index)
            .ok_or_else(|| self.mismatch(&format!("the enum variant {variant}")))?;
        // The union is a level before its branch's own.
        self.enter()?;
        Ok(VariantSer {
            inner: Compound::Map(self.at(ty).map(Some(variant))?),
            branch: Some(i),
        })
    }
    fn is_human_readable(&self) -> bool {
        false
    }
}

impl SeqSer<'_> {
    fn element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        let s = self.s;
        let ty = match s.schema.get(self.ty) {
            Type::Array(items) => *items,
            Type::Record(r) => match r.fields.get(self.items.len()) {
                Some(f) => f.ty,
                None => {
                    return Err(Error::mismatch(
                        "/",
                        "more values than the record has fields",
                    ));
                }
            },
            // Bytes of a fixed / bytes: u8 values.
            _ => {
                let d = value.serialize(ByteSer)?;
                self.items.push(d);
                return Ok(());
            }
        };
        self.items.push(value.serialize(s.with_ty(ty))?);
        Ok(())
    }

    fn done(self) -> Result<Datum, Error> {
        let d = match self.s.schema.get(self.ty) {
            Type::Array(_) => Datum::Array(self.items),
            Type::Record(r) => {
                if self.items.len() != r.fields.len() {
                    return Err(Error::mismatch(
                        "/",
                        format!(
                            "{} values for a record of {} fields",
                            self.items.len(),
                            r.fields.len()
                        ),
                    ));
                }
                Datum::Record(self.items)
            }
            t => {
                let bytes: Vec<u8> = self
                    .items
                    .iter()
                    .map(|d| match d {
                        Datum::Int(b) => *b as u8,
                        _ => 0,
                    })
                    .collect();
                match t {
                    Type::Fixed(f) if f.size != bytes.len() => {
                        return Err(Error::mismatch(
                            "/",
                            format!("{} bytes for a fixed of {}", bytes.len(), f.size),
                        ));
                    }
                    Type::Fixed(_) => Datum::Fixed(bytes),
                    _ => Datum::Bytes(bytes),
                }
            }
        };
        Ok(Serializer::wrap(self.branch, d))
    }
}

/// Serializes one `u8` (an element of a byte sequence).
struct ByteSer;

impl ser::Serializer for ByteSer {
    type Ok = Datum;
    type Error = Error;
    type SerializeSeq = ser::Impossible<Datum, Error>;
    type SerializeTuple = ser::Impossible<Datum, Error>;
    type SerializeTupleStruct = ser::Impossible<Datum, Error>;
    type SerializeTupleVariant = ser::Impossible<Datum, Error>;
    type SerializeMap = ser::Impossible<Datum, Error>;
    type SerializeStruct = ser::Impossible<Datum, Error>;
    type SerializeStructVariant = ser::Impossible<Datum, Error>;

    fn serialize_u8(self, v: u8) -> Result<Datum, Error> {
        Ok(Datum::Int(v.into()))
    }
    fn serialize_bool(self, _: bool) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_i8(self, v: i8) -> Result<Datum, Error> {
        Ok(Datum::Int(i32::from(v as u8)))
    }
    fn serialize_i16(self, v: i16) -> Result<Datum, Error> {
        u8::try_from(v)
            .map(|b| Datum::Int(b.into()))
            .map_err(|_| byte_only())
    }
    fn serialize_i32(self, v: i32) -> Result<Datum, Error> {
        u8::try_from(v)
            .map(|b| Datum::Int(b.into()))
            .map_err(|_| byte_only())
    }
    fn serialize_i64(self, v: i64) -> Result<Datum, Error> {
        u8::try_from(v)
            .map(|b| Datum::Int(b.into()))
            .map_err(|_| byte_only())
    }
    fn serialize_u16(self, v: u16) -> Result<Datum, Error> {
        u8::try_from(v)
            .map(|b| Datum::Int(b.into()))
            .map_err(|_| byte_only())
    }
    fn serialize_u32(self, v: u32) -> Result<Datum, Error> {
        u8::try_from(v)
            .map(|b| Datum::Int(b.into()))
            .map_err(|_| byte_only())
    }
    fn serialize_u64(self, v: u64) -> Result<Datum, Error> {
        u8::try_from(v)
            .map(|b| Datum::Int(b.into()))
            .map_err(|_| byte_only())
    }
    fn serialize_f32(self, _: f32) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_f64(self, _: f64) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_char(self, _: char) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_str(self, _: &str) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_none(self) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_unit(self) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        v: &T,
    ) -> Result<Datum, Error> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Datum, Error> {
        Err(byte_only())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Error> {
        Err(byte_only())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Error> {
        Err(byte_only())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(byte_only())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(byte_only())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Err(byte_only())
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Error> {
        Err(byte_only())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(byte_only())
    }
}

fn byte_only() -> Error {
    Error::mismatch(
        "/",
        "the elements of fixed and bytes values are bytes (0 to 255)",
    )
}

impl ser::SerializeSeq for SeqSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}

impl ser::SerializeTuple for SeqSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}

impl ser::SerializeTupleStruct for SeqSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}

/// Serializes a map key, which must be a string.
struct KeySer;

impl ser::Serializer for KeySer {
    type Ok = String;
    type Error = Error;
    type SerializeSeq = ser::Impossible<String, Error>;
    type SerializeTuple = ser::Impossible<String, Error>;
    type SerializeTupleStruct = ser::Impossible<String, Error>;
    type SerializeTupleVariant = ser::Impossible<String, Error>;
    type SerializeMap = ser::Impossible<String, Error>;
    type SerializeStruct = ser::Impossible<String, Error>;
    type SerializeStructVariant = ser::Impossible<String, Error>;

    fn serialize_str(self, v: &str) -> Result<String, Error> {
        Ok(v.to_owned())
    }
    fn serialize_char(self, v: char) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        v: &'static str,
    ) -> Result<String, Error> {
        Ok(v.to_owned())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        v: &T,
    ) -> Result<String, Error> {
        v.serialize(self)
    }
    fn serialize_bool(self, _: bool) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_i8(self, v: i8) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_i16(self, v: i16) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_i32(self, v: i32) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_i64(self, v: i64) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_u8(self, v: u8) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_u16(self, v: u16) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_u32(self, v: u32) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_u64(self, v: u64) -> Result<String, Error> {
        Ok(v.to_string())
    }
    fn serialize_f32(self, _: f32) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_f64(self, _: f64) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_none(self) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_unit(self) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<String, Error> {
        Err(key_only())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Error> {
        Err(key_only())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Error> {
        Err(key_only())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(key_only())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(key_only())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Err(key_only())
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Error> {
        Err(key_only())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(key_only())
    }
}

fn key_only() -> Error {
    Error::mismatch("/", "map keys and field names must be strings")
}

impl MapSer<'_> {
    fn entry<T: ?Sized + Serialize>(&mut self, key: String, value: &T) -> Result<(), Error> {
        let s = self.s;
        match s.schema.get(self.ty) {
            Type::Map(values) => {
                let d = value
                    .serialize(s.with_ty(*values))
                    .map_err(|e| prefix(e, &key))?;
                self.entries.push((key, d));
            }
            Type::Record(r) => {
                let Some(i) = s.schema.field_index(self.ty, &key) else {
                    return Err(Error::mismatch(
                        "/",
                        format!(
                            "{} is not a field of the record",
                            crate::error::excerpt(&key)
                        ),
                    ));
                };
                let d = value
                    .serialize(s.with_ty(r.fields[i].ty))
                    .map_err(|e| prefix(e, &key))?;
                self.fields[i] = Some(d);
            }
            _ => return Err(s.mismatch("a map")),
        }
        Ok(())
    }

    fn done(self) -> Result<Datum, Error> {
        let schema = self.s.schema;
        let d = match schema.get(self.ty) {
            Type::Record(r) => {
                let mut out = Vec::with_capacity(self.fields.len());
                for (i, f) in self.fields.into_iter().enumerate() {
                    match f {
                        Some(d) => out.push(d),
                        // A field not serialized (`skip_serializing_if`):
                        // its default.
                        // Its nesting counts from the field's level.
                        None => match schema.field_default_bounded(
                            self.ty,
                            i,
                            u64::MAX,
                            self.s.max_depth.saturating_sub(self.s.depth),
                        ) {
                            Some(Ok((d, _))) => out.push(d),
                            Some(Err(crate::schema::DefaultError::Schema(e))) => {
                                return Err(Error::Schema(e));
                            }
                            Some(Err(_)) => {
                                return Err(Error::DepthLimitExceeded {
                                    offset: 0,
                                    block: None,
                                });
                            }
                            None => {
                                return Err(Error::mismatch(
                                    "/",
                                    format!(
                                        "the record's field {} is missing and has no default",
                                        crate::error::excerpt(&r.fields[i].name)
                                    ),
                                ));
                            }
                        },
                    }
                }
                Datum::Record(out)
            }
            _ => Datum::Map(self.entries),
        };
        Ok(Serializer::wrap(self.branch, d))
    }
}

/// Prefixes a mismatch's path with a field or key name.
fn prefix(e: Error, name: &str) -> Error {
    match e {
        Error::Mismatch { path, message } => Error::Mismatch {
            path: if path == "/" {
                format!("/{}", crate::error::truncated(name.chars()))
            } else {
                format!("/{}{path}", crate::error::truncated(name.chars()))
            },
            message,
        },
        other => other,
    }
}

impl ser::SerializeMap for MapSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Error> {
        self.key = Some(key.serialize(KeySer)?);
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        let key = self
            .key
            .take()
            .ok_or_else(|| Error::Custom("value without a key".into()))?;
        self.entry(key, value)
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}

impl ser::SerializeStruct for MapSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.entry(key.to_owned(), value)
    }
    fn skip_field(&mut self, _key: &'static str) -> Result<(), Error> {
        Ok(())
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}

impl VariantSer<'_> {
    fn done(self) -> Result<Datum, Error> {
        let d = match self.inner {
            Compound::Seq(s) => s.done()?,
            Compound::Map(m) => m.done()?,
        };
        Ok(Serializer::wrap(self.branch, d))
    }
}

impl ser::SerializeTupleVariant for VariantSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        match &mut self.inner {
            Compound::Seq(s) => s.element(value),
            Compound::Map(_) => Err(Error::Custom("internal serializer error".into())),
        }
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}

impl ser::SerializeStructVariant for VariantSer<'_> {
    type Ok = Datum;
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        match &mut self.inner {
            Compound::Map(m) => m.entry(key.to_owned(), value),
            Compound::Seq(_) => Err(Error::Custom("internal serializer error".into())),
        }
    }
    fn end(self) -> Result<Datum, Error> {
        self.done()
    }
}
