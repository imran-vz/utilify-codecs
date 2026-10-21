//! serde deserialiser for AMF 0 (zero-copy over slices).

use alloc::borrow::Cow;

use serde::de::{self, DeserializeOwned, DeserializeSeed, Visitor};

use super::Value;
use crate::amf3::de::De3;

use crate::serde_common::{Core, KeyDe, MAGIC_EXT, UnitVariant, unread, visit_number};
use crate::{DecodeOptions, Error, ErrorKind, Result, TableKind};

/// Deserialises a `T` from AMF 0 that spans all of `input`, with
/// [`DecodeOptions::STRICT`].
///
/// Strings are borrowed from `input` where `T` allows it. AVM+ values
/// (AMF 0 §3.1) switch to AMF 3 transparently, and object references
/// (§2.9) read the referenced value again (within
/// [`DecodeOptions::max_expanded_values`] and
/// [`DecodeOptions::max_expanded_bytes`]).
///
/// ```
/// use serde::Deserialize;
/// use utilify_amf::amf0;
///
/// #[derive(Deserialize, Debug, PartialEq)]
/// struct Hello<'a> { name: &'a str, version: u8 }
///
/// let bytes = b"\x03\x00\x04name\x02\x00\x03AMF\x00\x07version\x00\x40\x08\0\0\0\0\0\0\x00\x00\x09";
/// assert_eq!(amf0::from_slice::<Hello>(bytes)?, Hello { name: "AMF", version: 3 });
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn from_slice<'de, T: de::Deserialize<'de>>(input: &'de [u8]) -> Result<T> {
    from_slice_with(input, &DecodeOptions::STRICT)
}

/// Deserialises a `T` from AMF 0 that spans all of `input`.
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

/// Deserialises a `T` from one AMF 0 value read from `reader` (exactly its
/// bytes, as [`read_value`](super::read_value) reads them).
#[cfg(feature = "std")]
pub fn from_reader<R: std::io::Read, T: DeserializeOwned>(reader: R) -> Result<T> {
    from_reader_with(reader, &DecodeOptions::STRICT)
}

/// Deserialises a `T` from one AMF 0 value read from `reader`.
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

/// A serde deserialiser reading AMF 0 from a slice: use it as
/// `T::deserialize(&mut deserializer)`, then [`end`](Self::end). The
/// reference tables last for the deserialiser's lifetime.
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

    fn locate(&self, e: Error) -> Error {
        if e.offset().is_some() {
            e
        } else {
            e.with_offset(self.core.pos as u64)
        }
    }
}

fn visit_cow<'de, V: Visitor<'de>>(s: Cow<'de, str>, v: V) -> Result<V::Value> {
    match s {
        Cow::Borrowed(s) => v.visit_borrowed_str(s),
        Cow::Owned(s) => v.visit_string(s),
    }
}

/// The deserialiser over the shared core.
pub(crate) struct De0<'a, 'de> {
    core: &'a mut Core<'de>,
}

impl<'de> De0<'_, 'de> {
    fn re(&mut self) -> De0<'_, 'de> {
        De0 {
            core: &mut *self.core,
        }
    }

    fn amf3(&mut self) -> De3<'_, 'de> {
        De3 {
            core: &mut *self.core,
        }
    }

    /// Consumes an AVM+ marker if one is next.
    fn avm_plus(&mut self) -> Result<bool> {
        if self.core.peek()? == 0x11 {
            self.core.pos += 1;
            return Ok(true);
        }
        Ok(false)
    }

    /// Registers a complex object (AMF 0 §2.9) read at `at`.
    fn register(&mut self, at: usize) -> Option<usize> {
        if self.core.replay > 0 {
            return None;
        }
        self.core.a0_objects.push(at);
        self.core.a0_active.push(false);
        Some(self.core.a0_objects.len() - 1)
    }

    /// A reference (after its marker at `at`): its index.
    fn reference(&mut self, at: usize) -> Result<u16> {
        let index = self.core.u16()?;
        if usize::from(index) >= self.core.a0_objects.len() {
            return Err(self.core.error(
                ErrorKind::InvalidReference {
                    table: TableKind::Amf0Object,
                    index: index.into(),
                },
                at + 1,
            ));
        }
        if self.core.a0_active[usize::from(index)] {
            return Err(Error::new(ErrorKind::CyclicReference {
                table: TableKind::Amf0Object,
                index: index.into(),
            }));
        }
        Ok(index)
    }

    fn at_target<T>(&mut self, index: u16, f: impl FnOnce(De0<'_, 'de>) -> Result<T>) -> Result<T> {
        let saved = self.core.pos;
        self.core.pos = self.core.a0_objects[usize::from(index)];
        self.core.replay += 1;
        let r = f(self.re());
        self.core.replay -= 1;
        self.core.pos = saved;
        r
    }

    fn container<T>(
        &mut self,
        at: usize,
        index: Option<usize>,
        f: impl FnOnce(De0<'_, 'de>) -> Result<T>,
    ) -> Result<T> {
        self.core.enter(at)?;
        self.core.charge(0, 0)?;
        if let Some(i) = index {
            self.core.a0_active[i] = true;
        }
        let r = f(self.re());
        if let Some(i) = index {
            self.core.a0_active[i] = false;
        }
        self.core.leave();
        r
    }

    fn short_string(&mut self) -> Result<Cow<'de, str>> {
        let len = self.core.u16()?;
        self.core.utf8(len.into())
    }

    fn props<V: Visitor<'de>>(
        &mut self,
        at: usize,
        index: Option<usize>,
        v: V,
    ) -> Result<V::Value> {
        self.container(at, index, |d| {
            let mut map = Props { de: d, done: false };
            let value = v.visit_map(&mut map)?;
            if !map.done {
                return Err(unread(0));
            }
            Ok(value)
        })
    }

    fn any<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value> {
        let at = self.core.pos;
        let marker = self.core.u8()?;
        match marker {
            0x00 => {
                self.core.charge(0, 0)?;
                v.visit_f64(self.core.f64()?)
            }
            0x01 => {
                self.core.charge(0, 0)?;
                v.visit_bool(self.core.u8()? != 0)
            }
            0x02 => {
                let s = self.short_string()?;
                self.core.charge(s.len(), 0)?;
                visit_cow(s, v)
            }
            0x03 | 0x10 => {
                if marker == 0x10 {
                    let _class_name = self.short_string()?;
                }
                let index = self.register(at);
                self.props(at, index, v)
            }
            0x05 | 0x06 | 0x0D => {
                self.core.charge(0, 0)?;
                v.visit_unit()
            }
            0x07 => {
                let index = self.reference(at)?;
                self.at_target(index, |d| d.any(v))
            }
            0x08 => {
                let _count = self.core.u32()?;
                let index = self.register(at);
                self.props(at, index, v)
            }
            0x0A => {
                let count = self.core.u32()? as usize;
                let index = self.register(at);
                self.container(at, index, |d| {
                    let mut seq = Items { de: d, left: count };
                    let value = v.visit_seq(&mut seq)?;
                    if seq.left != 0 {
                        return Err(unread(count));
                    }
                    Ok(value)
                })
            }
            0x0B => {
                self.core.charge(0, 0)?;
                let millis = self.core.f64()?;
                let _time_zone = self.core.u16()?;
                v.visit_f64(millis)
            }
            0x0C | 0x0F => {
                let len = self.core.u32()? as usize;
                let s = self.core.utf8(len)?;
                self.core.charge(len, 0)?;
                visit_cow(s, v)
            }
            0x11 => self.amf3().any(v),
            0x04 | 0x09 | 0x0E => Err(self.core.error(ErrorKind::UnsupportedMarker { marker }, at)),
            _ => Err(self.core.error(ErrorKind::UnknownMarker { marker }, at)),
        }
    }

    fn integer<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value> {
        match self.core.peek()? {
            0x00 => {
                self.core.pos += 1;
                self.core.charge(0, 0)?;
                let d = self.core.f64()?;
                visit_number(d, v)
            }
            0x11 => {
                self.core.pos += 1;
                self.amf3().integer(v)
            }
            _ => self.any(v),
        }
    }

    fn enumeration<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value> {
        let at = self.core.pos;
        match self.core.peek()? {
            0x02 | 0x0C => {
                let s = String0::read(&mut self)?;
                v.visit_enum(UnitVariant(s))
            }
            0x03 | 0x07 => {
                self.core.pos += 1;
                if self.core.input[at] == 0x07 {
                    let index = self.reference(at)?;
                    return self.at_target(index, |d| d.enumeration(v));
                }
                let index = self.register(at);
                self.container(at, index, |mut d| {
                    let key = d.short_string()?;
                    if key.is_empty() {
                        return Err(de::Error::custom(
                            "expected an enum: a string or an object with one member",
                        ));
                    }
                    let value = v.visit_enum(Variant { de: d.re(), key })?;
                    let end = d.short_string()?;
                    if !end.is_empty() || d.core.u8()? != 0x09 {
                        return Err(de::Error::custom(
                            "expected an enum: an object with one member",
                        ));
                    }
                    Ok(value)
                })
            }
            0x11 => {
                self.core.pos += 1;
                self.amf3().enumeration(v)
            }
            _ => self.any(v),
        }
    }
}

/// Reads a string or long string value (marker included).
struct String0;

impl String0 {
    fn read<'de>(d: &mut De0<'_, 'de>) -> Result<Cow<'de, str>> {
        let len = match d.core.u8()? {
            0x02 => usize::from(d.core.u16()?),
            _ => d.core.u32()? as usize,
        };
        let s = d.core.utf8(len)?;
        d.core.charge(len, 0)?;
        Ok(s)
    }
}

macro_rules! integers {
    ($($f:ident)*) => {
        $(fn $f<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
            self.integer(v)
        })*
    };
}

impl<'de> de::Deserializer<'de> for De0<'_, 'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
        self.any(v)
    }

    integers!(deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128);

    fn deserialize_option<V: Visitor<'de>>(mut self, v: V) -> Result<V::Value> {
        match self.core.peek()? {
            0x05 | 0x06 => {
                self.core.pos += 1;
                self.core.charge(0, 0)?;
                v.visit_none()
            }
            0x11 => {
                self.core.pos += 1;
                de::Deserializer::deserialize_option(self.amf3(), v)
            }
            _ => v.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        if name == MAGIC_EXT && self.avm_plus()? {
            return v.visit_newtype_struct(crate::amf3::de::ExtDe(self.amf3()));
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

macro_rules! forward_mut {
    ($($f:ident)*) => {
        $(fn $f<V: Visitor<'de>>(self, v: V) -> Result<V::Value> {
            de::Deserializer::$f(De0 { core: &mut self.core }, v)
        })*
    };
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = Error;

    forward_mut!(deserialize_any deserialize_option deserialize_i8 deserialize_i16
        deserialize_i32 deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16
        deserialize_u32 deserialize_u64 deserialize_u128);

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        v: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_newtype_struct(
            De0 {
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
            De0 {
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
            De0 {
                core: &mut self.core,
            },
            name,
            fields,
            v,
        )
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool f32 f64 char str string bytes byte_buf unit unit_struct seq tuple
        tuple_struct map identifier ignored_any
    }
}

/// The elements of a strict array.
struct Items<'a, 'de> {
    de: De0<'a, 'de>,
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

/// The properties of an object or ECMA array, up to the object end.
struct Props<'a, 'de> {
    de: De0<'a, 'de>,
    done: bool,
}

impl<'de> de::MapAccess<'de> for Props<'_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.done {
            return Ok(None);
        }
        let key = self.de.short_string()?;
        let marker_at = self.de.core.pos;
        if self.de.core.peek()? == 0x09 {
            if !key.is_empty() {
                return Err(self
                    .de
                    .core
                    .error(ErrorKind::UnsupportedMarker { marker: 0x09 }, marker_at));
            }
            self.de.core.pos += 1;
            self.done = true;
            return Ok(None);
        }
        seed.deserialize(KeyDe(key)).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value> {
        seed.deserialize(self.de.re())
    }
}

/// The variant of an enum written as a one-property object.
struct Variant<'a, 'de> {
    de: De0<'a, 'de>,
    key: Cow<'de, str>,
}

impl<'a, 'de> de::EnumAccess<'de> for Variant<'a, 'de> {
    type Error = Error;
    type Variant = De0<'a, 'de>;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, De0<'a, 'de>)> {
        Ok((seed.deserialize(KeyDe(self.key))?, self.de))
    }
}

impl<'de> de::VariantAccess<'de> for De0<'_, 'de> {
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
