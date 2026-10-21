//! Wrapper types for tagging, SET OF, raw elements and ENUMERATED, on the
//! private protocol of [`super::proto`].

use alloc::borrow::Cow;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserialize, Deserializer, SeqAccess, Visitor};
use ::serde::ser::{Serialize, Serializer};

use super::impls::{BytesSer, CowBytesVisitor};
use super::proto::names;

/// `CLASS` value for UNIVERSAL tags.
pub const UNIVERSAL: u8 = 0;
/// `CLASS` value for APPLICATION tags.
pub const APPLICATION: u8 = 1;
/// `CLASS` value for context-specific tags (the default).
pub const CONTEXT_SPECIFIC: u8 = 2;
/// `CLASS` value for PRIVATE tags.
pub const PRIVATE: u8 = 3;

/// The probe value this crate's deserializer sends for "the next element
/// is already matched by an enclosing IMPLICIT tag".
pub(crate) const PROBE_MATCHED: u8 = 254;
/// The probe value for "no element here".
pub(crate) const PROBE_ABSENT: u8 = 255;

/// Visits the `(class, number, value)` payload of a tagging wrapper.
///
/// From a foreign format the class and number are the stored ones. This
/// crate's deserializer sends those of the next element instead (or
/// [`PROBE_MATCHED`] / [`PROBE_ABSENT`]); when they differ from the
/// wrapper's, the value is absent and is deserialized from nothing (`None`
/// for an `Option`, an error otherwise).
struct TaggedVisitor<T, const N: u64, const CLASS: u8>(PhantomData<T>);

impl<'de, T: Deserialize<'de>, const N: u64, const CLASS: u8> Visitor<'de>
    for TaggedVisitor<T, N, CLASS>
{
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a tagged value (class, number, value)")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<T, A::Error> {
        let class: u8 = seq
            .next_element()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        let number: u64 = seq
            .next_element()?
            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
        if class == PROBE_MATCHED || (class == CLASS & 3 && number == N) {
            return seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(2, &self));
        }
        // Absent: the value comes from nothing (`None`, or an error).
        seq.next_element_seed(AbsentSeed::<T>(PhantomData))?
            .ok_or_else(|| de::Error::invalid_length(2, &self))
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<T, D::Error> {
        d.deserialize_tuple(3, self)
    }
}

/// Asks for the value of an absent tagged component.
struct AbsentSeed<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> de::DeserializeSeed<'de> for AbsentSeed<T> {
    type Value = T;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<T, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = T;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an absent component")
            }
            fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<T, D::Error> {
                T::deserialize(d)
            }
        }
        d.deserialize_newtype_struct(names::ABSENT, V(PhantomData))
    }
}

macro_rules! tagged {
    ($name:ident, $proto_name:path, $doc:literal) => {
        #[doc = $doc]
        ///
        /// `CLASS` is one of [`UNIVERSAL`], [`APPLICATION`],
        /// [`CONTEXT_SPECIFIC`] (the default) or [`PRIVATE`]. With
        /// `T = Option<U>` the component is OPTIONAL: absent when the next
        /// component does not carry the tag. Human-readable formats see the
        /// inner value only; other formats see `(class, number, value)`.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name<T, const N: u64, const CLASS: u8 = CONTEXT_SPECIFIC>(pub T);

        impl<T, const N: u64, const CLASS: u8> $name<T, N, CLASS> {
            /// The inner value.
            pub fn into_inner(self) -> T {
                self.0
            }
        }

        impl<T, const N: u64, const CLASS: u8> From<T> for $name<T, N, CLASS> {
            fn from(v: T) -> Self {
                $name(v)
            }
        }

        impl<T: Serialize, const N: u64, const CLASS: u8> Serialize for $name<T, N, CLASS> {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                if s.is_human_readable() {
                    return self.0.serialize(s);
                }
                s.serialize_newtype_struct($proto_name, &(CLASS & 3, N, &self.0))
            }
        }

        impl<'de, T: Deserialize<'de>, const N: u64, const CLASS: u8> Deserialize<'de>
            for $name<T, N, CLASS>
        {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                if d.is_human_readable() {
                    return T::deserialize(d).map($name);
                }
                d.deserialize_newtype_struct($proto_name, TaggedVisitor::<T, N, CLASS>(PhantomData))
                    .map($name)
            }
        }
    };
}

tagged!(
    Explicit,
    names::EXPLICIT,
    "`[N] EXPLICIT T` (X.690 8.14): `T` inside a constructed element tagged `[N]`."
);
tagged!(
    Implicit,
    names::IMPLICIT,
    "`[N] IMPLICIT T` (X.690 8.14.3): `T` with its tag replaced by `[N]`. `T` must not be a CHOICE (enum with data)."
);

/// SET OF `T` (X.690 8.12). Serialised sorted by encoding under CER and
/// DER (11.6), so the order of the vector is not kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SetOf<T>(pub Vec<T>);

impl<T> From<Vec<T>> for SetOf<T> {
    fn from(v: Vec<T>) -> SetOf<T> {
        SetOf(v)
    }
}

impl<T> IntoIterator for SetOf<T> {
    type Item = T;
    type IntoIter = alloc::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<T: Serialize> Serialize for SetOf<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return self.0.serialize(s);
        }
        s.serialize_newtype_struct(names::SET_OF, &self.0)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for SetOf<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            return Vec::<T>::deserialize(d).map(SetOf);
        }
        struct V<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = Vec<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a SET OF")
            }
            fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Vec<T>, D::Error> {
                Vec::<T>::deserialize(d)
            }
        }
        d.deserialize_newtype_struct(names::SET_OF, V(PhantomData))
            .map(SetOf)
    }
}

/// Any single element, kept as its complete encoding (for open types such
/// as `ANY DEFINED BY` or extension values). Serialising checks that the
/// bytes are exactly one element valid under the encoder's rules.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RawElement<'a>(pub Cow<'a, [u8]>);

impl RawElement<'_> {
    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> RawElement<'static> {
        RawElement(Cow::Owned(self.0.into_owned()))
    }
}

impl Serialize for RawElement<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(names::RAW, &BytesSer(&self.0))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for RawElement<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_newtype_struct(names::RAW, CowBytesVisitor)
            .map(RawElement)
    }
}

/// An ENUMERATED value (X.690 8.4) given by its number, for enumerations
/// whose numbers are not the variant indexes serde uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Enumerated(pub i64);

impl Serialize for Enumerated {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return s.serialize_i64(self.0);
        }
        s.serialize_newtype_struct(names::ENUMERATED, &self.0)
    }
}

impl<'de> Deserialize<'de> for Enumerated {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            return i64::deserialize(d).map(Enumerated);
        }
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = i64;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an ENUMERATED number")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<i64, E> {
                Ok(v)
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<i64, E> {
                i64::try_from(v).map_err(E::custom)
            }
            fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<i64, D::Error> {
                i64::deserialize(d)
            }
        }
        d.deserialize_newtype_struct(names::ENUMERATED, V)
            .map(Enumerated)
    }
}
