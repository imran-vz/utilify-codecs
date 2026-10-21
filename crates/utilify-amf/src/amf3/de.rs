//! serde deserialiser for AMF 3 (zero-copy over slices).

use alloc::borrow::Cow;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

use serde::de::{self, DeserializeOwned, DeserializeSeed, Visitor};

use super::Value;
use crate::externalizable::{Handler, Parts};
use crate::read::initial_capacity;
use crate::serde_common::{
    Core, DeTraits, EXT_FIELDS, KeyDe, MAGIC_EXT, UnitVariant, unread, visit_number,
};
use crate::{DecodeOptions, Error, ErrorKind, PartKind, Result, TableKind};

/// Deserialises a `T` from AMF 3 that spans all of `input`, with
/// [`DecodeOptions::STRICT`].
///
/// Strings and byte arrays are borrowed from `input` where `T` allows it
/// (`&str`, `&[u8]`, `Cow`), also through string references. Object
/// references are transparent: the referenced value is read again (within
/// [`DecodeOptions::max_expanded_values`] and
/// [`DecodeOptions::max_expanded_bytes`]); a reference to a value that
/// contains it is [`ErrorKind::CyclicReference`].
///
/// ```
/// use serde::Deserialize;
/// use utilify_amf::amf3;
///
/// #[derive(Deserialize, Debug, PartialEq)]
/// struct Point<'a> { name: &'a str, x: i32 }
///
/// // Two objects; the second uses traits and string references.
/// let bytes = b"\x09\x05\x01\x0A\x23\x01\x09name\x03x\x06\x03p\x04\x01\x0A\x01\x06\x04\x04\x02";
/// let points: Vec<Point> = amf3::from_slice(bytes)?;
/// assert_eq!(points, [Point { name: "p", x: 1 }, Point { name: "p", x: 2 }]);
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn from_slice<'de, T: de::Deserialize<'de>>(input: &'de [u8]) -> Result<T> {
    from_slice_with(input, &DecodeOptions::STRICT)
}

/// Deserialises a `T` from AMF 3 that spans all of `input`.
pub fn from_slice_with<'de, T: de::Deserialize<'de>>(
    input: &'de [u8],
    options: &DecodeOptions,
) -> Result<T> {
    let mut d = Deserializer::from_slice(input, options);
    let value = T::deserialize(&mut d).map_err(|e| d.locate(e))?;
    d.end()?;
    Ok(value)
}

/// Deserialises framed bytes, reusing the externalizable decisions made
/// while framing them.
#[cfg_attr(not(feature = "std"), allow(dead_code))]
pub(crate) fn from_framed<T: DeserializeOwned>(
    bytes: &[u8],
    options: &DecodeOptions,
    decisions: alloc::vec::Vec<alloc::vec::Vec<crate::PartKind>>,
) -> Result<T> {
    let mut d = Deserializer::from_slice(bytes, options);
    d.core.set_framed(decisions);
    let value = T::deserialize(&mut d).map_err(|e| d.locate(e))?;
    d.end()?;
    Ok(value)
}

/// Deserialises a `T` from one AMF 3 value read from `reader` (exactly its
/// bytes, as [`read_value`](super::read_value) reads them).
#[cfg(feature = "std")]
pub fn from_reader<R: std::io::Read, T: DeserializeOwned>(reader: R) -> Result<T> {
    from_reader_with(reader, &DecodeOptions::STRICT)
}

/// Deserialises a `T` from one AMF 3 value read from `reader`.
#[cfg(feature = "std")]
pub fn from_reader_with<R: std::io::Read, T: DeserializeOwned>(
    mut reader: R,
    options: &DecodeOptions,
) -> Result<T> {
    match super::io::read_value_bytes(&mut reader, options)? {
        Some((bytes, decisions)) => from_framed(&bytes, options, decisions),
        None => Err(Error::at(ErrorKind::UnexpectedEof, 0)),
    }
}

/// Deserialises a `T` from a [`Value`] (by encoding it).
pub fn from_value<T: DeserializeOwned>(value: &Value) -> Result<T> {
    from_value_with(value, &DecodeOptions::FLEX)
}

/// Deserialises a `T` from a [`Value`] (by encoding it).
pub fn from_value_with<T: DeserializeOwned>(value: &Value, options: &DecodeOptions) -> Result<T> {
    from_slice_with(&super::encode(value)?, options)
}

/// A serde deserialiser reading AMF 3 from a slice: use it as
/// `T::deserialize(&mut deserializer)`, then [`end`](Self::end). The
/// reference tables last for the deserialiser's lifetime (one message).
pub struct Deserializer<'de> {
    core: Core<'de>,
}

impl<'de> Deserializer<'de> {
    /// A deserialiser over `input`.
    #[must_use]
    pub fn from_slice(input: &'de [u8], options: &DecodeOptions) -> Self {
        Deserializer {
            core: Core::new(input, options),
        }
    }

    /// Fails if bytes follow the values read so far.
    pub fn end(&self) -> Result<()> {
        if self.core.pos == self.core.input.len() {
            Ok(())
        } else {
            Err(Error::at(ErrorKind::TrailingBytes, self.core.pos as u64))
        }
    }

    /// The number of bytes read so far.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.core.pos
    }

    pub(crate) fn locate(&self, e: Error) -> Error {
        if e.offset().is_some() {
            e
        } else {
            e.with_offset(self.core.pos as u64)
        }
    }
}

/// A U29 object header: a reference or an inline value.
enum Header {
    Ref(u32),
    /// The remaining bits, and the new object-table index (when not
    /// re-reading).
    Inline(usize, Option<usize>),
}

/// An object's traits and new table index, or a reference.
type ObjectStart<'de> = core::result::Result<(Arc<DeTraits<'de>>, Option<usize>), u32>;

/// The deserialiser over the shared core.
pub(crate) struct De3<'a, 'de> {
    pub(crate) core: &'a mut Core<'de>,
}

fn visit_cow<'de, V: Visitor<'de>>(s: Cow<'de, str>, v: V) -> Result<V::Value> {
    match s {
        Cow::Borrowed(s) => v.visit_borrowed_str(s),
        Cow::Owned(s) => v.visit_string(s),
    }
}

impl<'a, 'de> De3<'a, 'de> {
    fn re(&mut self) -> De3<'_, 'de> {
        De3 {
            core: &mut *self.core,
        }
    }

    fn header(&mut self, marker: u8, at: usize) -> Result<Header> {
        let h_at = self.core.pos;
        let h = self.core.u29()?;
        if h & 1 == 0 {
            let index = h >> 1;
            return match self.core.objects.get(index as usize) {
                Some(&(target, _)) if target == marker => Ok(Header::Ref(index)),
                Some(&(target, _)) => Err(self.core.error(
                    ErrorKind::ReferenceTypeMismatch {
                        marker,
                        target_marker: target,
                        index,
                    },
                    h_at,
                )),
                None => Err(self.core.error(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3Object,
                        index,
                    },
                    h_at,
                )),
            };
        }
        let index = if self.core.replay == 0 {
            self.core.objects.push((marker, at));
            self.core.active.push(false);
            Some(self.core.objects.len() - 1)
        } else {
            None
        };
        Ok(Header::Inline((h >> 1) as usize, index))
    }

    /// Runs `f` at the referenced value (read again, registering nothing).
    fn at_target<T>(&mut self, index: u32, f: impl FnOnce(De3<'_, 'de>) -> Result<T>) -> Result<T> {
        let i = index as usize;
        if self.core.active.get(i).copied().unwrap_or(false) {
            return Err(Error::new(ErrorKind::CyclicReference {
                table: TableKind::Amf3Object,
                index,
            }));
        }
        let offset = self.core.objects[i].1;
        let saved = self.core.pos;
        self.core.pos = offset;
        self.core.replay += 1;
        let r = f(self.re());
        self.core.replay -= 1;
        self.core.pos = saved;
        r
    }

    /// Enters a container: depth, budget, and the object marked as being
    /// read. (On error the deserialiser is not used again, so only success
    /// paths call [`close`](Self::close).)
    fn open(&mut self, at: usize, index: Option<usize>) -> Result<()> {
        self.core.enter(at)?;
        self.core.charge(0, 0)?;
        if let Some(i) = index {
            self.core.active[i] = true;
        }
        Ok(())
    }

    fn close(&mut self, index: Option<usize>) {
        if let Some(i) = index {
            self.core.active[i] = false;
        }
        self.core.leave();
    }

    fn flag(&mut self) -> Result<bool> {
        let at = self.core.pos;
        match self.core.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(self.core.error(ErrorKind::InvalidFlag { value }, at)),
        }
    }

    /// One value. Each marker family has its own (small, not inlined)
    /// function, so a nesting level costs little stack.
    pub(crate) fn any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        let at = self.core.pos;
        let marker = self.core.u8()?;
        match marker {
            0x00..=0x06 => self.scalar(marker, v),
            0x09 => self.array(at, v),
            0x0A => self.object(at, v),
            0x10 => self.object_vector(at, v),
            0x11 => self.dictionary(at, v),
            0x07 | 0x08 | 0x0B..=0x0F => self.leaf_object(marker, at, v),
            _ => Err(self.core.error(ErrorKind::UnknownMarker { marker }, at)),
        }
    }

    #[inline(never)]
    fn scalar<V: Visitor<'de>>(self, marker: u8, v: V) -> Result<V::Value> {
        self.core.charge(0, 0)?;
        match marker {
            0x00 | 0x01 => v.visit_unit(),
            0x02 | 0x03 => v.visit_bool(marker == 0x03),
            0x04 => {
                let i = self.core.u29()? as i32;
                v.visit_i32((i << 3) >> 3)
            }
            0x05 => v.visit_f64(self.core.f64()?),
            _ => {
                let s = self.core.read_string()?;
                visit_cow(s, v)
            }
        }
    }

    /// XML document, date, XML, byte array, numeric vectors.
    #[inline(never)]
    fn leaf_object<V: Visitor<'de>>(mut self, marker: u8, at: usize, v: V) -> Result<V::Value> {
        let (len, index) = match self.header(marker, at)? {
            Header::Ref(i) => return self.at_target(i, |d| d.any(v)),
            Header::Inline(len, index) => (len, index),
        };
        match marker {
            0x07 | 0x0B => {
                let s = self.core.utf8(len)?;
                self.core.charge(len, 0)?;
                visit_cow(s, v)
            }
            0x08 => {
                self.core.charge(0, 0)?;
                v.visit_f64(self.core.f64()?)
            }
            0x0C => {
                let b = self.core.bytes(len)?;
                self.core.charge(len, 0)?;
                v.visit_borrowed_bytes(b)
            }
            _ => {
                let _fixed = self.flag()?;
                let size = if marker == 0x0F { 8 } else { 4 };
                let Some(bytes) = len.checked_mul(size) else {
                    return Err(self.core.eof());
                };
                let data = self.core.bytes(bytes)?;
                self.core.charge_values(len)?;
                self.open(at, index)?;
                let mut seq = Numbers { data, marker };
                let value = v.visit_seq(&mut seq)?;
                if !seq.data.is_empty() {
                    return Err(unread(len));
                }
                self.close(index);
                Ok(value)
            }
        }
    }

    #[inline(never)]
    fn array<V: Visitor<'de>>(mut self, at: usize, v: V) -> Result<V::Value> {
        let (dense, index) = match self.header(0x09, at)? {
            Header::Ref(i) => return self.at_target(i, |d| d.any(v)),
            Header::Inline(dense, index) => (dense, index),
        };
        self.open(at, index)?;
        let first = self.core.read_string()?;
        let value = if first.is_empty() {
            let mut seq = Items {
                de: self.re(),
                left: dense,
            };
            let value = v.visit_seq(&mut seq)?;
            if seq.left != 0 {
                return Err(unread(dense));
            }
            value
        } else {
            let mut map = Mixed {
                de: self.re(),
                key: Some(first),
                assoc_done: false,
                dense,
                next: 0,
            };
            let value = v.visit_map(&mut map)?;
            if map.key.is_some() || !map.assoc_done || map.next != dense {
                return Err(unread(dense));
            }
            value
        };
        self.close(index);
        Ok(value)
    }

    #[inline(never)]
    fn object_vector<V: Visitor<'de>>(mut self, at: usize, v: V) -> Result<V::Value> {
        let (count, index) = match self.header(0x10, at)? {
            Header::Ref(i) => return self.at_target(i, |d| d.any(v)),
            Header::Inline(count, index) => (count, index),
        };
        let _fixed = self.flag()?;
        let _type_name = self.core.read_string()?;
        self.open(at, index)?;
        let mut seq = Items {
            de: self.re(),
            left: count,
        };
        let value = v.visit_seq(&mut seq)?;
        if seq.left != 0 {
            return Err(unread(count));
        }
        self.close(index);
        Ok(value)
    }

    #[inline(never)]
    fn dictionary<V: Visitor<'de>>(mut self, at: usize, v: V) -> Result<V::Value> {
        let (count, index) = match self.header(0x11, at)? {
            Header::Ref(i) => return self.at_target(i, |d| d.any(v)),
            Header::Inline(count, index) => (count, index),
        };
        let _weak = self.flag()?;
        self.open(at, index)?;
        let mut map = Dict {
            de: self.re(),
            left: count,
            key_read: false,
        };
        let value = v.visit_map(&mut map)?;
        if map.left != 0 {
            return Err(unread(count));
        }
        self.close(index);
        Ok(value)
    }

    /// Reads an object's traits (after an inline object header `h`).
    fn traits(&mut self, h: u32, at: usize) -> Result<Arc<DeTraits<'de>>> {
        let h_at = self.core.pos;
        if h & 2 == 0 {
            // U29O-traits-ref
            let index = h >> 2;
            let Some(t) = self.core.traits.get(index as usize).cloned() else {
                return Err(self.core.error(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3Traits,
                        index,
                    },
                    h_at,
                ));
            };
            // The class and member names come again through the
            // reference.
            self.core.charge_bytes(0, t.name_bytes)?;
            return Ok(t);
        }
        let traits = if h & 4 != 0 {
            // U29O-traits-ext
            let class_name = self.core.read_string()?;
            let Some(handler) = self.handler(&class_name) else {
                return Err(self.core.error(
                    ErrorKind::Externalizable {
                        class_name: class_name.to_string(),
                    },
                    at,
                ));
            };
            DeTraits {
                name_bytes: class_name.len(),
                class_name,
                names: Vec::new(),
                dynamic: false,
                external: Some(handler),
            }
        } else {
            let count = (h >> 4) as usize;
            let class_name = self.core.read_string()?;
            let mut names = Vec::with_capacity(initial_capacity(count));
            let mut name_bytes = class_name.len();
            for _ in 0..count {
                let n = self.core.read_string()?;
                name_bytes = name_bytes.saturating_add(n.len());
                names.push(n);
            }
            DeTraits {
                class_name,
                names,
                dynamic: h & 8 != 0,
                external: None,
                name_bytes,
            }
        };
        let traits = Arc::new(traits);
        if self.core.replay == 0 {
            self.core.traits.push(traits.clone());
        }
        Ok(traits)
    }

    #[allow(clippy::ptr_arg, reason = "only borrowed names are cached by address")]
    fn handler(&mut self, class_name: &Cow<'de, str>) -> Option<Handler> {
        match class_name {
            // Borrowed names have stable addresses in the input.
            Cow::Borrowed(s) => self.core.handler(s),
            Cow::Owned(s) => self.core.options.externalizable.handler(s),
        }
    }

    /// The object header and traits of an object whose marker was read at
    /// `at`; `Err` holds a reference.
    fn object_start(&mut self, at: usize) -> Result<ObjectStart<'de>> {
        match self.header(0x0A, at)? {
            Header::Ref(i) => Ok(Err(i)),
            Header::Inline(bits, index) => {
                let h = ((bits as u32) << 1) | 1;
                Ok(Ok((self.traits(h, at)?, index)))
            }
        }
    }

    #[inline(never)]
    fn object<V: Visitor<'de>>(mut self, at: usize, v: V) -> Result<V::Value> {
        let (traits, index) = match self.object_start(at)? {
            Err(i) => return self.at_target(i, |d| d.any(v)),
            Ok(t) => t,
        };
        self.open(at, index)?;
        let value = match traits.external.clone() {
            Some(handler) if handler.single_value() => {
                self.core.ext_decisions(at);
                self.re().any(v)?
            }
            Some(handler) => {
                let fixed = self.core.ext_decisions(at);
                let mut seq = External {
                    de: self.re(),
                    handler,
                    class_name: &traits.class_name,
                    parts: Vec::new(),
                    done: false,
                    at,
                    fixed,
                    log: Vec::new(),
                };
                let value = v.visit_seq(&mut seq)?;
                if !seq.done && seq.next_kind()? != PartKind::End {
                    return Err(unread(seq.parts.len()));
                }
                let (fixed, log) = (seq.fixed.is_some(), seq.log);
                if !fixed {
                    self.core.ext_log.insert(at, log);
                }
                value
            }
            None => {
                let mut map = ObjectMap {
                    de: self.re(),
                    traits: &traits,
                    sealed: 0,
                    dynamic_done: !traits.dynamic,
                };
                let value = v.visit_map(&mut map)?;
                if map.sealed != traits.names.len() || !map.dynamic_done {
                    return Err(unread(traits.names.len()));
                }
                value
            }
        };
        self.close(index);
        Ok(value)
    }

    /// An enum: a string (unit variant) or an object with one member.
    pub(crate) fn enumeration<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value> {
        let at = self.core.pos;
        match self.core.peek()? {
            0x06 => {
                self.core.pos += 1;
                let s = self.core.read_string()?;
                v.visit_enum(UnitVariant(s))
            }
            0x0A => {
                self.core.pos += 1;
                let (traits, index) = match self.object_start(at)? {
                    Err(i) => return self.at_target(i, |d| d.enumeration(v)),
                    Ok(t) => t,
                };
                self.open(at, index)?;
                let key = match (traits.names.as_slice(), traits.dynamic, &traits.external) {
                    ([name], false, None) => name.clone(),
                    ([], true, None) => self.core.read_string()?,
                    _ => {
                        return Err(de::Error::custom(
                            "expected an enum: a string or an object with one member",
                        ));
                    }
                };
                if key.is_empty() {
                    return Err(de::Error::custom(
                        "expected an enum: a string or an object with one member",
                    ));
                }
                let value = v.visit_enum(Variant { de: self.re(), key })?;
                if traits.dynamic && !self.core.read_string()?.is_empty() {
                    return Err(de::Error::custom(
                        "expected an enum: an object with one member",
                    ));
                }
                self.close(index);
                Ok(value)
            }
            _ => self.any(v),
        }
    }

    /// [`Externalized`](super::Externalized): an externalizable object
    /// with a one-value body.
    pub(crate) fn externalized<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value> {
        let at = self.core.pos;
        if self.core.peek()? != 0x0A {
            return self.any(v);
        }
        self.core.pos += 1;
        let (traits, index) = match self.object_start(at)? {
            Err(i) => return self.at_target(i, |d| d.externalized(v)),
            Ok(t) => t,
        };
        if !traits.external.as_ref().is_some_and(|h| h.single_value()) {
            return Err(de::Error::custom(
                "expected an externalizable object whose body is one value",
            ));
        }
        self.core.ext_decisions(at);
        self.open(at, index)?;
        let value = v.visit_map(ExtFields {
            de: self.re(),
            class_name: Some(traits.class_name.clone()),
            field: 0,
        })?;
        self.close(index);
        Ok(value)
    }

    pub(crate) fn integer<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        match self.core.peek()? {
            0x05 => {
                self.core.pos += 1;
                self.core.charge(0, 0)?;
                let d = self.core.f64()?;
                visit_number(d, v)
            }
            _ => self.any(v),
        }
    }
}

macro_rules! integers {
    ($($f:ident)*) => {
        $(fn $f<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
            self.integer(v)
        })*
    };
}

impl<'de> de::Deserializer<'de> for De3<'_, 'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.any(v)
    }

    integers!(deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128);

    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        match self.core.peek()? {
            0x00 | 0x01 => {
                self.core.pos += 1;
                self.core.charge(0, 0)?;
                v.visit_none()
            }
            _ => v.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        if name == MAGIC_EXT {
            return v.visit_newtype_struct(ExtDe(self));
        }
        v.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        self.enumeration(v)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        self.any(v)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool f32 f64 char str string bytes byte_buf unit unit_struct seq tuple
        tuple_struct map identifier ignored_any
    }
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .any(v)
    }

    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        de::Deserializer::deserialize_option(
            De3 {
                core: &mut self.core,
            },
            v,
        )
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_newtype_struct(
            De3 {
                core: &mut self.core,
            },
            name,
            v,
        )
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_enum(
            De3 {
                core: &mut self.core,
            },
            name,
            variants,
            v,
        )
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        v: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_struct(
            De3 {
                core: &mut self.core,
            },
            name,
            fields,
            v,
        )
    }

    fn deserialize_i64<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_i8<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_i128<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        De3 {
            core: &mut self.core,
        }
        .integer(v)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool f32 f64 char str string bytes byte_buf unit unit_struct seq tuple
        tuple_struct map identifier ignored_any
    }
}

/// The elements of a dense array or object vector.
struct Items<'a, 'de> {
    de: De3<'a, 'de>,
    left: usize,
}

impl<'de> de::SeqAccess<'de> for Items<'_, 'de> {
    type Error = Error;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize(self.de.re()).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        None
    }
}

/// The elements of a numeric vector.
struct Numbers<'de> {
    data: &'de [u8],
    marker: u8,
}

impl<'de> de::SeqAccess<'de> for Numbers<'de> {
    type Error = Error;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        let size = if self.marker == 0x0F { 8 } else { 4 };
        if self.data.len() < size {
            return Ok(None);
        }
        let (item, rest) = self.data.split_at(size);
        self.data = rest;
        let value = match self.marker {
            0x0D => seed.deserialize(Num(i32::from_be_bytes([
                item[0], item[1], item[2], item[3],
            ]))),
            0x0E => seed.deserialize(Num(u32::from_be_bytes([
                item[0], item[1], item[2], item[3],
            ]))),
            _ => seed.deserialize(Num(f64::from_be_bytes([
                item[0], item[1], item[2], item[3], item[4], item[5], item[6], item[7],
            ]))),
        };
        value.map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        None
    }
}

/// An externalizable byte part (not human-readable).
struct BytesDe<'de>(&'de [u8]);

impl<'de> de::Deserializer<'de> for BytesDe<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        v.visit_borrowed_bytes(self.0)
    }

    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        v.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        v: V,
    ) -> Result<V::Value> {
        v.visit_newtype_struct(self)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// A vector element (not human-readable, like the rest of the format):
/// options and newtypes are transparent, and doubles convert to integer
/// types when integral and in range, as plain AMF doubles do.
struct Num<T>(T);

macro_rules! num_de {
    ($($t:ty => $visit:ident, $integer:expr),*) => {
        $(impl<'de> de::Deserializer<'de> for Num<$t> {
            type Error = Error;

            fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
                v.$visit(self.0)
            }

            fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
                v.visit_some(self)
            }

            fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value> {
                v.visit_newtype_struct(self)
            }

            integer_hints!($integer);

            fn is_human_readable(&self) -> bool {
                false
            }

            serde::forward_to_deserialize_any! {
                bool f32 f64 char str string bytes byte_buf unit unit_struct seq tuple
                tuple_struct map struct enum identifier ignored_any
            }
        })*
    };
}

/// Integer requests: integers as they are, doubles through the checked
/// conversion.
macro_rules! integer_hints {
    ($integer:expr) => {
        integer_hints!(@ $integer; deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
            deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
            deserialize_u128);
    };
    (@ $integer:expr; $($f:ident)*) => {
        $(fn $f<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
            #[allow(clippy::redundant_closure_call)]
            ($integer)(self.0, v)
        })*
    };
}

fn int_i32<'de, V: Visitor<'de>>(x: i32, v: V) -> Result<V::Value> {
    v.visit_i32(x)
}

fn int_u32<'de, V: Visitor<'de>>(x: u32, v: V) -> Result<V::Value> {
    v.visit_u32(x)
}

fn int_f64<'de, V: Visitor<'de>>(x: f64, v: V) -> Result<V::Value> {
    visit_number(x, v)
}

num_de!(i32 => visit_i32, int_i32, u32 => visit_u32, int_u32, f64 => visit_f64, int_f64);

/// An array with an associative part, as a map: the associative keys,
/// then `"0"`, `"1"`, … for the dense part.
struct Mixed<'a, 'de> {
    de: De3<'a, 'de>,
    key: Option<Cow<'de, str>>,
    assoc_done: bool,
    dense: usize,
    next: usize,
}

impl<'de> de::MapAccess<'de> for Mixed<'_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if !self.assoc_done {
            let key = match self.key.take() {
                Some(k) => k,
                None => self.de.core.read_string()?,
            };
            if !key.is_empty() {
                return seed.deserialize(KeyDe(key)).map(Some);
            }
            self.assoc_done = true;
        }
        if self.next < self.dense {
            let key = self.next.to_string();
            // Made up per reading: charged when the array is read again.
            self.de.core.charge_bytes(key.len(), 0)?;
            return seed.deserialize(KeyDe(Cow::Owned(key))).map(Some);
        }
        Ok(None)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value> {
        if self.assoc_done {
            self.next += 1;
        }
        seed.deserialize(self.de.re())
    }
}

/// An object's members: sealed, then dynamic.
struct ObjectMap<'a, 'b, 'de> {
    de: De3<'a, 'de>,
    traits: &'b DeTraits<'de>,
    sealed: usize,
    dynamic_done: bool,
}

impl<'de> de::MapAccess<'de> for ObjectMap<'_, '_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if let Some(name) = self.traits.names.get(self.sealed) {
            self.sealed += 1;
            return seed.deserialize(KeyDe(name.clone())).map(Some);
        }
        if self.dynamic_done {
            return Ok(None);
        }
        let key = self.de.core.read_string()?;
        if key.is_empty() {
            self.dynamic_done = true;
            return Ok(None);
        }
        seed.deserialize(KeyDe(key)).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value> {
        seed.deserialize(self.de.re())
    }

    fn size_hint(&self) -> Option<usize> {
        None
    }
}

/// A dictionary's entries (keys are values).
struct Dict<'a, 'de> {
    de: De3<'a, 'de>,
    left: usize,
    key_read: bool,
}

impl<'de> de::MapAccess<'de> for Dict<'_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.left == 0 {
            return Ok(None);
        }
        self.key_read = true;
        seed.deserialize(self.de.re()).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value> {
        if !self.key_read {
            return Err(de::Error::custom("dictionary value without a key"));
        }
        self.key_read = false;
        self.left -= 1;
        seed.deserialize(self.de.re())
    }

    fn size_hint(&self) -> Option<usize> {
        None
    }
}

/// The parts of an externalizable body, as a sequence.
struct External<'a, 'b, 'de> {
    de: De3<'a, 'de>,
    handler: Handler,
    class_name: &'b str,
    parts: Vec<Option<&'de [u8]>>,
    done: bool,
    at: usize,
    /// Decisions made before (while framing, or on the first reading of a
    /// referenced object), used instead of asking the handler again.
    fixed: Option<Vec<PartKind>>,
    /// Decisions asked of the handler now.
    log: Vec<PartKind>,
}

impl External<'_, '_, '_> {
    fn next_kind(&mut self) -> Result<PartKind> {
        if let Some(fixed) = &self.fixed {
            return fixed.get(self.parts.len()).copied().ok_or_else(|| {
                Error::at(
                    ErrorKind::Message("externalizable body ended differently".into()),
                    self.at as u64,
                )
            });
        }
        let kind = self
            .handler
            .next_part(self.class_name, &Parts::streamed(&self.parts))
            .map_err(|e| e.with_offset(self.at as u64))?;
        self.log.push(kind);
        Ok(kind)
    }
}

impl<'de> de::SeqAccess<'de> for External<'_, '_, 'de> {
    type Error = Error;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.done {
            return Ok(None);
        }
        // Charged before the part and its decision are recorded.
        self.de
            .core
            .bookkeep(core::mem::size_of::<Option<&[u8]>>() + core::mem::size_of::<PartKind>())?;
        match self.next_kind()? {
            PartKind::Bytes(n) => {
                let b = self.de.core.bytes(n)?;
                self.de.core.charge(n, 0)?;
                self.parts.push(Some(b));
                seed.deserialize(BytesDe(b)).map(Some)
            }
            PartKind::Value => {
                self.parts.push(None);
                seed.deserialize(self.de.re()).map(Some)
            }
            PartKind::End => {
                self.done = true;
                Ok(None)
            }
        }
    }
}

/// The variant of an enum written as a one-member object.
struct Variant<'a, 'de> {
    de: De3<'a, 'de>,
    key: Cow<'de, str>,
}

impl<'a, 'de> de::EnumAccess<'de> for Variant<'a, 'de> {
    type Error = Error;
    type Variant = De3<'a, 'de>;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, De3<'a, 'de>)> {
        Ok((seed.deserialize(KeyDe(self.key))?, self.de))
    }
}

impl<'de> de::VariantAccess<'de> for De3<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        de::Deserialize::deserialize(self)
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, v: V) -> Result<V::Value> {
        self.any(v)
    }

    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], v: V) -> Result<V::Value> {
        self.any(v)
    }
}

/// The fields of `Externalized`: `class_name`, then `body`.
struct ExtFields<'a, 'de> {
    de: De3<'a, 'de>,
    class_name: Option<Cow<'de, str>>,
    field: usize,
}

impl<'de> de::MapAccess<'de> for ExtFields<'_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        match EXT_FIELDS.get(self.field) {
            Some(name) => seed.deserialize(KeyDe(Cow::Borrowed(name))).map(Some),
            None => Ok(None),
        }
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value> {
        self.field += 1;
        match self.class_name.take() {
            Some(name) if self.field == 1 => seed.deserialize(KeyDe(name)),
            _ => seed.deserialize(self.de.re()),
        }
    }
}

/// The payload of `$utilify_amf::Externalized`: an externalizable object
/// with a one-value body, presented as the struct `{class_name, body}`.
pub(crate) struct ExtDe<'a, 'de>(pub(crate) De3<'a, 'de>);

impl<'de> de::Deserializer<'de> for ExtDe<'_, 'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.0.externalized(v)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}
