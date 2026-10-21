//! serde deserialisation: a borrowing [`Deserializer`] over Rison text, and
//! [`from_value`] over a [`Value`].
//!
//! Ids, and quoted strings without escapes, are handed to visitors as
//! borrowed `&'de str`, so `&str` and `Cow<str>` fields need no copy.
//! Integers are visited as `u64` / `i64` (or `i128` / `u128` when asked),
//! other numbers as `f64`. Enums are a variant name (unit variants) or a
//! one-member object `(Variant:content)`. Map keys are strings; integer
//! and float key types are parsed from them.

use alloc::borrow::Cow;
use alloc::string::String;
use core::str::FromStr;

#[cfg(feature = "std")]
use serde::de::DeserializeOwned;
use serde::de::{
    self, DeserializeSeed, IntoDeserializer, Unexpected, Visitor, value::BorrowedStrDeserializer,
};

use crate::read::Scanner;
use crate::{DecodeOptions, Error, ErrorKind, Expected, Form, Result, Value};

// ---------------------------------------------------------------------------
// Entry points.

/// Deserialises a `T` from Rison text, strictly, borrowing strings from
/// `input` where it can. Nesting limit
/// [`DEFAULT_RECURSION_LIMIT`](crate::DEFAULT_RECURSION_LIMIT).
///
/// ```
/// #[derive(serde::Deserialize, Debug, PartialEq)]
/// struct Query<'a> { q: &'a str, start: u32, tags: Vec<String> }
///
/// let q: Query = utilify_rison::from_str("(q:abc,start:10,tags:!(x,'-1'))")?;
/// assert_eq!(q, Query { q: "abc", start: 10, tags: vec!["x".into(), "-1".into()] });
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn from_str<'de, T: de::Deserialize<'de>>(input: &'de str) -> Result<T> {
    from_str_with(input, &DecodeOptions::SPEC)
}

/// [`from_str`] with options (form, limits).
pub fn from_str_with<'de, T: de::Deserialize<'de>>(
    input: &'de str,
    opts: &DecodeOptions,
) -> Result<T> {
    let mut de = Deserializer::with_options(input, opts);
    let r = T::deserialize(&mut de).and_then(|v| de.end().map(|()| v));
    r.map_err(|e| e.or_at(de.sc.pos).locate(input))
}

/// Deserialises a `T` from O-Rison (object members without the outer
/// `()`), such as a URI query value.
///
/// ```
/// #[derive(serde::Deserialize)]
/// struct Page { q: String, start: u32 }
///
/// let p: Page = utilify_rison::from_str_object("q:'*',start:10")?;
/// assert_eq!((p.q.as_str(), p.start), ("*", 10));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn from_str_object<'de, T: de::Deserialize<'de>>(input: &'de str) -> Result<T> {
    from_str_with(input, &DecodeOptions::SPEC.form(Form::ORison))
}

/// Deserialises a `T` from A-Rison (array elements without the outer
/// `!()`).
///
/// ```
/// let v: Vec<String> = utilify_rison::from_str_array("item1,item2,'item 3'")?;
/// assert_eq!(v, ["item1", "item2", "item 3"]);
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn from_str_array<'de, T: de::Deserialize<'de>>(input: &'de str) -> Result<T> {
    from_str_with(input, &DecodeOptions::SPEC.form(Form::ARison))
}

/// Deserialises a `T` from UTF-8 bytes.
pub fn from_slice<'de, T: de::Deserialize<'de>>(input: &'de [u8]) -> Result<T> {
    from_slice_with(input, &DecodeOptions::SPEC)
}

/// [`from_slice`] with options.
pub fn from_slice_with<'de, T: de::Deserialize<'de>>(
    input: &'de [u8],
    opts: &DecodeOptions,
) -> Result<T> {
    from_str_with(crate::utf8(input)?, opts)
}

/// Reads all of `reader` (at most
/// [`DEFAULT_MAX_INPUT_LEN`](crate::DEFAULT_MAX_INPUT_LEN) bytes) and
/// deserialises a `T` from it.
///
/// ```
/// let v: (bool, Option<u8>) = utilify_rison::from_reader(&b"!(!t,!n)"[..])?;
/// assert_eq!(v, (true, None));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "std")]
pub fn from_reader<R: std::io::Read, T: DeserializeOwned>(reader: R) -> Result<T> {
    from_reader_with(reader, &DecodeOptions::SPEC)
}

/// [`from_reader`] with options (including
/// [`max_input_len`](DecodeOptions::max_input_len)).
#[cfg(feature = "std")]
pub fn from_reader_with<R: std::io::Read, T: DeserializeOwned>(
    reader: R,
    opts: &DecodeOptions,
) -> Result<T> {
    let buf = crate::read_limited(reader, opts.max_input_len)?;
    from_slice_with(&buf, opts)
}

/// Deserialises a `T` from a [`Value`], borrowing its strings. Nesting
/// limit [`DEFAULT_RECURSION_LIMIT`](crate::DEFAULT_RECURSION_LIMIT).
///
/// ```
/// let v: utilify_rison::Value = "(a:!(1,2),b:x)".parse()?;
/// let (a, b): (Vec<u8>, &str) = {
///     #[derive(serde::Deserialize)]
///     struct S<'a> { a: Vec<u8>, b: &'a str }
///     let s: S = utilify_rison::from_value(&v)?;
///     (s.a, s.b)
/// };
/// assert_eq!((a, b), (vec![1, 2], "x"));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn from_value<'de, T: de::Deserialize<'de>>(value: &'de Value) -> Result<T> {
    T::deserialize(ValueDeserializer {
        value,
        depth_left: crate::DEFAULT_RECURSION_LIMIT,
    })
}

// ---------------------------------------------------------------------------
// The text deserializer.

/// A serde deserializer over Rison text.
///
/// ```
/// use serde::Deserialize;
/// use utilify_rison::{DecodeOptions, Deserializer, Form};
///
/// let opts = DecodeOptions::SPEC.form(Form::ARison);
/// let mut de = Deserializer::with_options("1,2,3", &opts);
/// let v = Vec::<u8>::deserialize(&mut de)?;
/// de.end()?;
/// assert_eq!(v, [1, 2, 3]);
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub struct Deserializer<'de> {
    sc: Scanner<'de>,
    depth_left: usize,
    limit: usize,
    /// The implied container of O-Rison / A-Rison, until the top-level
    /// value is read.
    implied: Form,
}

impl<'de> Deserializer<'de> {
    /// A deserializer for strict Rison with the default limits.
    pub fn new(input: &'de str) -> Self {
        Self::with_options(input, &DecodeOptions::SPEC)
    }

    /// A deserializer with the given form and limits (serde paths use the
    /// smaller of `max_depth` and `recursion_limit`).
    pub fn with_options(input: &'de str, opts: &DecodeOptions) -> Self {
        let limit = opts.serde_depth();
        Deserializer {
            sc: Scanner::new(input),
            depth_left: limit,
            limit,
            implied: opts.form,
        }
    }

    /// Checks that the whole input was used (call after deserialising).
    /// Errors carry byte offsets; line and column are filled in by the
    /// `from_*` functions.
    pub fn end(&mut self) -> Result<()> {
        if self.sc.at_end() {
            Ok(())
        } else {
            Err(self.sc.err(ErrorKind::TrailingCharacters, self.sc.pos))
        }
    }

    fn enter(&mut self) -> Result<()> {
        if self.depth_left == 0 {
            return Err(self.sc.err(
                ErrorKind::DepthLimitExceeded { limit: self.limit },
                self.sc.pos,
            ));
        }
        self.depth_left -= 1;
        Ok(())
    }

    fn exit(&mut self) {
        self.depth_left += 1;
    }

    fn take_implied(&mut self) -> Form {
        core::mem::take(&mut self.implied)
    }

    /// Opens a container: checks the depth at the bracket (as the `Value`
    /// decoder does), then skips the `open` bracket bytes.
    fn visit_seq_here<V: Visitor<'de>>(
        &mut self,
        visitor: V,
        implied: bool,
        open: usize,
    ) -> Result<V::Value> {
        self.enter()?;
        self.sc.pos += open;
        let mut acc = SeqAcc {
            de: self,
            implied,
            first: true,
            done: false,
        };
        let r = visitor.visit_seq(&mut acc);
        let r = r.and_then(|v| acc.finish().map(|()| v));
        self.exit();
        r
    }

    /// Opens a container: checks the depth at the bracket (as the `Value`
    /// decoder does), then skips the `open` bracket bytes.
    fn visit_map_here<V: Visitor<'de>>(
        &mut self,
        visitor: V,
        implied: bool,
        open: usize,
    ) -> Result<V::Value> {
        self.enter()?;
        self.sc.pos += open;
        let mut acc = MapAcc {
            de: self,
            implied,
            first: true,
            done: false,
        };
        let r = visitor.visit_map(&mut acc);
        let r = r.and_then(|v| acc.finish().map(|()| v));
        self.exit();
        r
    }

    fn string_here(&mut self) -> Result<Option<Cow<'de, str>>> {
        match self.sc.peek() {
            Some(b'\'') => self.sc.string().map(Some),
            Some(_) if self.sc.idstart_here() => Ok(Some(Cow::Borrowed(self.sc.id()))),
            _ => Ok(None),
        }
    }

    fn visit_cow<V: Visitor<'de>>(s: Cow<'de, str>, visitor: V) -> Result<V::Value> {
        match s {
            Cow::Borrowed(b) => visitor.visit_borrowed_str(b),
            Cow::Owned(o) => visitor.visit_string(o),
        }
    }

    /// Integer token text, for the 128-bit methods.
    fn int_text(&mut self) -> Result<Option<&'de str>> {
        if !matches!(self.sc.peek(), Some(b'-' | b'0'..=b'9')) {
            return Ok(None);
        }
        let save = self.sc.pos;
        let tok = self.sc.number_token()?;
        if tok.integer && tok.text != "-0" {
            Ok(Some(tok.text))
        } else {
            self.sc.pos = save;
            Ok(None)
        }
    }
}

macro_rules! forward_any {
    ($($m:ident)*) => {$(
        fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            self.deserialize_any(visitor)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.take_implied() {
            Form::ORison => return self.visit_map_here(visitor, true, 0),
            Form::ARison => return self.visit_seq_here(visitor, true, 0),
            Form::Rison => {}
        }
        let start = self.sc.pos;
        let Some(b) = self.sc.peek() else {
            return Err(self.sc.end(Expected::Value));
        };
        match b {
            b'(' => self.visit_map_here(visitor, false, 1),
            b'!' => match self.sc.peek_at(1) {
                Some(b'(') => self.visit_seq_here(visitor, false, 2),
                Some(b't') => {
                    self.sc.pos += 2;
                    visitor.visit_bool(true)
                }
                Some(b'f') => {
                    self.sc.pos += 2;
                    visitor.visit_bool(false)
                }
                Some(b'n') => {
                    self.sc.pos += 2;
                    visitor.visit_unit()
                }
                None => {
                    self.sc.pos += 1;
                    Err(self.sc.end(Expected::Literal))
                }
                Some(_) => Err(self.sc.err(
                    ErrorKind::UnknownLiteral {
                        found: self.sc.char_at(start + 1),
                    },
                    start,
                )),
            },
            b'-' | b'0'..=b'9' => {
                let n = self.sc.number()?;
                // A visitor's type error points at the number.
                n.visit(visitor).map_err(|e: Error| e.or_at(start))
            }
            _ => match self.string_here()? {
                Some(s) => Deserializer::visit_cow(s, visitor),
                None => Err(self.sc.unexpected(Expected::Value)),
            },
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.implied == Form::Rison
            && self.sc.peek() == Some(b'!')
            && self.sc.peek_at(1) == Some(b'n')
        {
            self.sc.pos += 2;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self.implied {
            Form::ORison => {
                self.implied = Form::Rison;
                self.enter()?;
                let r = visitor.visit_enum(VariantAcc { de: &mut *self });
                let r = r.and_then(|v| {
                    if self.sc.at_end() {
                        Ok(v)
                    } else {
                        Err(one_member(self))
                    }
                });
                self.exit();
                return r;
            }
            Form::ARison => return self.deserialize_any(visitor),
            Form::Rison => {}
        }
        if self.sc.peek() == Some(b'(') {
            self.enter()?;
            self.sc.pos += 1;
            let r = visitor.visit_enum(VariantAcc { de: &mut *self });
            let r = r.and_then(|v| {
                if self.sc.eat(b')') {
                    Ok(v)
                } else {
                    Err(one_member(self))
                }
            });
            self.exit();
            return r;
        }
        match self.string_here()? {
            Some(Cow::Borrowed(s)) => visitor.visit_enum(BorrowedStrDeserializer::new(s)),
            Some(Cow::Owned(s)) => visitor.visit_enum(s.into_deserializer()),
            None => {
                if self.sc.at_end() {
                    Err(self.sc.end(Expected::Value))
                } else {
                    Err(
                        Error::message("expected an enum: a variant name or a one-member object")
                            .or_at(self.sc.pos),
                    )
                }
            }
        }
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.implied == Form::Rison {
            if let Some(s) = self.string_here()? {
                return match s {
                    Cow::Borrowed(b) => visitor.visit_borrowed_bytes(b.as_bytes()),
                    Cow::Owned(o) => visitor.visit_byte_buf(o.into_bytes()),
                };
            }
        }
        self.deserialize_any(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    /// Any number converts to the float (Rison has one number type:
    /// `1e20` is written `100000000000000000000`).
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.implied == Form::Rison && matches!(self.sc.peek(), Some(b'-' | b'0'..=b'9')) {
            let start = self.sc.pos;
            let n = self.sc.number()?;
            return visitor
                .visit_f64(n.as_f64())
                .map_err(|e: Error| e.or_at(start));
        }
        self.deserialize_any(visitor)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_f64(visitor)
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.implied == Form::Rison {
            let start = self.sc.pos;
            if let Some(text) = self.int_text()? {
                return match text.parse::<i128>() {
                    Ok(i) => visitor.visit_i128(i),
                    Err(_) => Err(self.sc.err(ErrorKind::NumberOutOfRange, start)),
                };
            }
        }
        self.deserialize_any(visitor)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.implied == Form::Rison {
            let start = self.sc.pos;
            if let Some(text) = self.int_text()? {
                return match text.parse::<u128>() {
                    Ok(u) => visitor.visit_u128(u),
                    Err(_) if text.starts_with('-') => match text.parse::<i128>() {
                        Ok(i) => visitor.visit_i128(i),
                        Err(_) => Err(self.sc.err(ErrorKind::NumberOutOfRange, start)),
                    },
                    Err(_) => Err(self.sc.err(ErrorKind::NumberOutOfRange, start)),
                };
            }
        }
        self.deserialize_any(visitor)
    }

    forward_any! {
        deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
        deserialize_char deserialize_str deserialize_string
        deserialize_unit deserialize_seq deserialize_map deserialize_identifier
        deserialize_ignored_any
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }
}

fn one_member(de: &Deserializer<'_>) -> Error {
    Error::message("an enum object must have exactly one member").or_at(de.sc.pos)
}

/// Elements of `!(…)` or of the implied A-Rison array.
struct SeqAcc<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    implied: bool,
    first: bool,
    done: bool,
}

impl SeqAcc<'_, '_> {
    fn closes(&self) -> bool {
        if self.implied {
            self.de.sc.at_end()
        } else {
            self.de.sc.peek() == Some(b')')
        }
    }

    fn close(&mut self) {
        if !self.implied {
            self.de.sc.pos += 1;
        }
        self.done = true;
    }

    /// Moves to the next element; `false` at the end of the array.
    fn advance(&mut self) -> Result<bool> {
        if self.done {
            return Ok(false);
        }
        if self.closes() {
            self.close();
            return Ok(false);
        }
        if !core::mem::take(&mut self.first) && !self.de.sc.eat(b',') {
            return Err(self.de.sc.unexpected(Expected::CommaOrArrayEnd));
        }
        Ok(true)
    }

    /// After the visitor: the array must end here.
    fn finish(&mut self) -> Result<()> {
        if self.done {
            return Ok(());
        }
        if self.closes() {
            self.close();
            return Ok(());
        }
        if self.de.sc.peek() == Some(b',') {
            return Err(
                Error::message("the array has more elements than expected").or_at(self.de.sc.pos)
            );
        }
        Err(self.de.sc.unexpected(Expected::CommaOrArrayEnd))
    }
}

impl<'de> de::SeqAccess<'de> for SeqAcc<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if !self.advance()? {
            return Ok(None);
        }
        seed.deserialize(&mut *self.de).map(Some)
    }
}

/// Members of `(…)` or of the implied O-Rison object.
struct MapAcc<'a, 'de> {
    de: &'a mut Deserializer<'de>,
    implied: bool,
    first: bool,
    done: bool,
}

impl MapAcc<'_, '_> {
    fn closes(&self) -> bool {
        if self.implied {
            self.de.sc.at_end()
        } else {
            self.de.sc.peek() == Some(b')')
        }
    }

    fn close(&mut self) {
        if !self.implied {
            self.de.sc.pos += 1;
        }
        self.done = true;
    }

    fn finish(&mut self) -> Result<()> {
        if self.done {
            return Ok(());
        }
        if self.closes() {
            self.close();
            return Ok(());
        }
        if self.de.sc.peek() == Some(b',') {
            return Err(
                Error::message("the object has more members than expected").or_at(self.de.sc.pos)
            );
        }
        Err(self.de.sc.unexpected(Expected::CommaOrObjectEnd))
    }
}

impl<'de> de::MapAccess<'de> for MapAcc<'_, 'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.done {
            return Ok(None);
        }
        if self.closes() {
            self.close();
            return Ok(None);
        }
        if !core::mem::take(&mut self.first) && !self.de.sc.eat(b',') {
            return Err(self.de.sc.unexpected(Expected::CommaOrObjectEnd));
        }
        let key = seed.deserialize(KeyDeserializer { de: &mut *self.de })?;
        if !self.de.sc.eat(b':') {
            return Err(self.de.sc.unexpected(Expected::Colon));
        }
        Ok(Some(key))
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        seed.deserialize(&mut *self.de)
    }
}

/// `(Variant:content)`, positioned after `(`.
struct VariantAcc<'a, 'de> {
    de: &'a mut Deserializer<'de>,
}

impl<'a, 'de> de::EnumAccess<'de> for VariantAcc<'a, 'de> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self)> {
        let v = seed.deserialize(KeyDeserializer { de: &mut *self.de })?;
        if !self.de.sc.eat(b':') {
            return Err(self.de.sc.unexpected(Expected::Colon));
        }
        Ok((v, self))
    }
}

impl<'de> de::VariantAccess<'de> for VariantAcc<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        de::Deserialize::deserialize(&mut *self.de)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(&mut *self.de)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        de::Deserializer::deserialize_seq(&mut *self.de, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_map(&mut *self.de, visitor)
    }
}

/// An object key (`key = id | string`); number types parse it.
struct KeyDeserializer<'a, 'de> {
    de: &'a mut Deserializer<'de>,
}

impl<'de> KeyDeserializer<'_, 'de> {
    fn key(&mut self) -> Result<Cow<'de, str>> {
        self.de.sc.key()
    }

    fn parse<T: FromStr, V: Visitor<'de>>(
        mut self,
        visitor: V,
        visit: impl FnOnce(V, T) -> Result<V::Value>,
    ) -> Result<V::Value> {
        let start = self.de.sc.pos;
        let k = self.key()?;
        match k.parse::<T>() {
            Ok(n) => visit(visitor, n),
            Err(_) => {
                Err(<Error as de::Error>::invalid_type(Unexpected::Str(&k), &visitor).or_at(start))
            }
        }
    }
}

macro_rules! key_number {
    ($($m:ident: $t:ty => $visit:ident),*) => {$(
        fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            self.parse::<$t, V>(visitor, |v, n| v.$visit(n))
        }
    )*};
}

impl<'de> de::Deserializer<'de> for KeyDeserializer<'_, 'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value> {
        let k = self.key()?;
        Deserializer::visit_cow(k, visitor)
    }

    key_number! {
        deserialize_i8: i8 => visit_i8, deserialize_i16: i16 => visit_i16,
        deserialize_i32: i32 => visit_i32, deserialize_i64: i64 => visit_i64,
        deserialize_i128: i128 => visit_i128, deserialize_u8: u8 => visit_u8,
        deserialize_u16: u16 => visit_u16, deserialize_u32: u32 => visit_u32,
        deserialize_u64: u64 => visit_u64, deserialize_u128: u128 => visit_u128,
        deserialize_f32: f32 => visit_f32, deserialize_f64: f64 => visit_f64
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        mut self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self.key()? {
            Cow::Borrowed(s) => visitor.visit_enum(BorrowedStrDeserializer::new(s)),
            Cow::Owned(s) => visitor.visit_enum(s.into_deserializer()),
        }
    }

    serde::forward_to_deserialize_any! {
        bool char str string bytes byte_buf unit unit_struct seq tuple
        tuple_struct map struct identifier ignored_any
    }
}

// ---------------------------------------------------------------------------
// Deserialising from a Value.

struct ValueDeserializer<'de> {
    value: &'de Value,
    depth_left: usize,
}

impl<'de> ValueDeserializer<'de> {
    fn child(&self, value: &'de Value) -> ValueDeserializer<'de> {
        ValueDeserializer {
            value,
            depth_left: self.depth_left - 1,
        }
    }

    fn enter(&self) -> Result<()> {
        if self.depth_left == 0 {
            Err(Error::new(ErrorKind::DepthLimitExceeded {
                limit: crate::DEFAULT_RECURSION_LIMIT,
            }))
        } else {
            Ok(())
        }
    }
}

impl<'de> de::Deserializer<'de> for ValueDeserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.value {
            Value::Null => visitor.visit_unit(),
            Value::Bool(b) => visitor.visit_bool(*b),
            Value::Number(n) => n.visit(visitor),
            Value::String(s) => visitor.visit_borrowed_str(s),
            Value::Array(a) => {
                self.enter()?;
                let mut it = a.iter();
                let mut acc = ValueSeq {
                    it: &mut it,
                    depth_left: self.depth_left - 1,
                };
                let v = visitor.visit_seq(&mut acc)?;
                if acc.it.len() == 0 {
                    Ok(v)
                } else {
                    Err(<Error as de::Error>::invalid_length(
                        a.len(),
                        &"fewer elements",
                    ))
                }
            }
            Value::Object(m) => {
                self.enter()?;
                let mut acc = ValueMap {
                    it: m.iter(),
                    pending: None,
                    depth_left: self.depth_left - 1,
                };
                visitor.visit_map(&mut acc)
            }
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.value.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self.value {
            Value::String(s) => visitor.visit_enum(BorrowedStrDeserializer::new(s)),
            Value::Object(m) if m.len() == 1 => {
                self.enter()?;
                match m.iter().next() {
                    Some((k, v)) => visitor.visit_enum(ValueVariant {
                        name: k,
                        content: self.child(v),
                    }),
                    None => Err(Error::message("empty enum object")),
                }
            }
            _ => Err(Error::message(
                "expected an enum: a variant name or a one-member object",
            )),
        }
    }

    /// Any number converts to the float.
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.value {
            Value::Number(n) => visitor.visit_f64(n.as_f64()),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_f64(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.value {
            Value::String(s) => visitor.visit_borrowed_bytes(s.as_bytes()),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 char str string
        unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

struct ValueSeq<'a, 'de> {
    it: &'a mut core::slice::Iter<'de, Value>,
    depth_left: usize,
}

impl<'de> de::SeqAccess<'de> for ValueSeq<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        match self.it.next() {
            Some(v) => seed
                .deserialize(ValueDeserializer {
                    value: v,
                    depth_left: self.depth_left,
                })
                .map(Some),
            None => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.it.len())
    }
}

struct ValueMap<'de> {
    it: alloc::collections::btree_map::Iter<'de, String, Value>,
    pending: Option<&'de Value>,
    depth_left: usize,
}

impl<'de> de::MapAccess<'de> for ValueMap<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        match self.it.next() {
            Some((k, v)) => {
                self.pending = Some(v);
                seed.deserialize(ValueKey(k)).map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let value = self
            .pending
            .take()
            .ok_or_else(|| Error::message("value requested before its key"))?;
        seed.deserialize(ValueDeserializer {
            value,
            depth_left: self.depth_left,
        })
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.it.len())
    }
}

/// A key of a `Value` object; number types parse it.
struct ValueKey<'de>(&'de str);

macro_rules! value_key_number {
    ($($m:ident: $t:ty => $visit:ident),*) => {$(
        fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            match self.0.parse::<$t>() {
                Ok(n) => visitor.$visit(n),
                Err(_) => Err(<Error as de::Error>::invalid_type(Unexpected::Str(self.0), &visitor)),
            }
        }
    )*};
}

impl<'de> de::Deserializer<'de> for ValueKey<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_str(self.0)
    }

    value_key_number! {
        deserialize_i8: i8 => visit_i8, deserialize_i16: i16 => visit_i16,
        deserialize_i32: i32 => visit_i32, deserialize_i64: i64 => visit_i64,
        deserialize_i128: i128 => visit_i128, deserialize_u8: u8 => visit_u8,
        deserialize_u16: u16 => visit_u16, deserialize_u32: u32 => visit_u32,
        deserialize_u64: u64 => visit_u64, deserialize_u128: u128 => visit_u128,
        deserialize_f32: f32 => visit_f32, deserialize_f64: f64 => visit_f64
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_enum(BorrowedStrDeserializer::new(self.0))
    }

    serde::forward_to_deserialize_any! {
        bool char str string bytes byte_buf unit unit_struct seq tuple
        tuple_struct map struct identifier ignored_any
    }
}

struct ValueVariant<'de> {
    name: &'de str,
    content: ValueDeserializer<'de>,
}

impl<'de> de::EnumAccess<'de> for ValueVariant<'de> {
    type Error = Error;
    type Variant = ValueDeserializer<'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant)> {
        let v = seed.deserialize(BorrowedStrDeserializer::<Error>::new(self.name))?;
        Ok((v, self.content))
    }
}

impl<'de> de::VariantAccess<'de> for ValueDeserializer<'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        de::Deserialize::deserialize(self)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        de::Deserializer::deserialize_seq(self, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_map(self, visitor)
    }
}
