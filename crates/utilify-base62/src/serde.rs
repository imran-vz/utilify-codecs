//! Helpers for `#[serde(with = "…")]`: fields stored as base-62 strings.
//!
//! | Field type | Attribute |
//! |---|---|
//! | `Vec<u8>`, `[u8; N]`, anything `AsRef<[u8]>` + `TryFrom<Vec<u8>>` | `#[serde(with = "utilify_base62::serde")]` |
//! | `Option` of those | `#[serde(with = "utilify_base62::serde::option")]` |
//! | `u64` | `#[serde(with = "utilify_base62::serde::u64")]` |
//! | `u128` | `#[serde(with = "utilify_base62::serde::u128")]` |
//!
//! All use [`Options::DEFAULT`], including its input limit when
//! deserialising. For other options, call `serialize_with` and
//! `deserialize_with` (with `alloc`) from a small module of your own:
//!
//! ```
//! # #[cfg(feature = "alloc")] {
//! mod short_id {
//!     use utilify_base62::{LeadingZeros, Options};
//!     const OPTS: Options = Options::new().with_leading_zeros(LeadingZeros::FixedWidth);
//!
//!     pub fn serialize<S: serde::Serializer>(v: &[u8; 16], s: S) -> Result<S::Ok, S::Error> {
//!         utilify_base62::serde::serialize_with(v, &OPTS, s)
//!     }
//!     pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
//!         utilify_base62::serde::deserialize_with(d, &OPTS)
//!     }
//! }
//! # }
//! ```
//!
//! Strings are serialised with `serialize_str`. Deserialisation accepts
//! borrowed, transient and owned strings, and byte strings holding the text
//! (for binary formats that store strings as bytes).

use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
#[cfg(feature = "alloc")]
use ::serde::ser::Serializer;

use crate::options::Options;

#[cfg(feature = "alloc")]
use alloc::vec::Vec;

/// The options of the plain helpers.
static DEFAULT: Options = Options::DEFAULT;

/// Visits a string or byte string and decodes it with `decode`.
struct TextVisitor<'a, T, F> {
    options: &'a Options,
    expecting: &'static str,
    decode: F,
    marker: PhantomData<T>,
}

impl<'de, T, F> Visitor<'de> for TextVisitor<'_, T, F>
where
    F: FnOnce(&Options, &[u8]) -> Result<T, crate::Error>,
{
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.expecting)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        self.visit_bytes(v.as_bytes())
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        (self.decode)(self.options, v).map_err(E::custom)
    }
}

fn deserialize_text<'de, D, T, F>(
    deserializer: D,
    options: &Options,
    expecting: &'static str,
    decode: F,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    F: FnOnce(&Options, &[u8]) -> Result<T, crate::Error>,
{
    deserializer.deserialize_str(TextVisitor {
        options,
        expecting,
        decode,
        marker: PhantomData,
    })
}

/// Serialises bytes as a base-62 string with [`Options::DEFAULT`].
///
/// # Errors
///
/// Errors of the serializer.
#[cfg(feature = "alloc")]
pub fn serialize<S, T>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: AsRef<[u8]> + ?Sized,
{
    serialize_with(bytes.as_ref(), &DEFAULT, serializer)
}

/// Deserialises a base-62 string with [`Options::DEFAULT`] into any type
/// built from `Vec<u8>` (`Vec<u8>`, `[u8; N]`, `Box<[u8]>`, …).
///
/// # Errors
///
/// Decoding errors, a decoded length the target type rejects, and errors of
/// the deserializer.
#[cfg(feature = "alloc")]
pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    deserialize_with(deserializer, &DEFAULT)
}

/// Serialises bytes as a base-62 string with the given options.
///
/// # Errors
///
/// Errors of the serializer.
#[cfg(feature = "alloc")]
pub fn serialize_with<S>(bytes: &[u8], options: &Options, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(&options.encode(bytes))
}

/// Deserialises a base-62 string with the given options (including its
/// input limit) into any type built from `Vec<u8>`.
///
/// # Errors
///
/// Decoding errors, a decoded length the target type rejects, and errors of
/// the deserializer.
#[cfg(feature = "alloc")]
pub fn deserialize_with<'de, D, T>(deserializer: D, options: &Options) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    let bytes: Vec<u8> = deserialize_text(
        deserializer,
        options,
        "a base-62 string",
        |o: &Options, v: &[u8]| o.decode(v),
    )?;
    let len = bytes.len();
    T::try_from(bytes)
        .map_err(|_| de::Error::invalid_length(len, &"a byte length accepted by the target type"))
}

/// `Option` of a byte field: `None` ↔ the format's null.
#[cfg(feature = "alloc")]
pub mod option {
    use alloc::vec::Vec;

    use ::serde::de::{Deserialize, Deserializer};
    use ::serde::ser::{Serialize, Serializer};

    struct Ser<'a>(&'a [u8]);

    impl Serialize for Ser<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            super::serialize(self.0, serializer)
        }
    }

    struct De(Vec<u8>);

    impl<'de> Deserialize<'de> for De {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<De, D::Error> {
            super::deserialize(deserializer).map(De)
        }
    }

    /// Serialises `Some(bytes)` as a base-62 string, `None` as none.
    ///
    /// # Errors
    ///
    /// Errors of the serializer.
    pub fn serialize<S, T>(value: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]>,
    {
        match value {
            Some(bytes) => serializer.serialize_some(&Ser(bytes.as_ref())),
            None => serializer.serialize_none(),
        }
    }

    /// Deserialises an optional base-62 string.
    ///
    /// # Errors
    ///
    /// As [`super::deserialize`].
    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<Vec<u8>>,
    {
        match Option::<De>::deserialize(deserializer)? {
            None => Ok(None),
            Some(De(bytes)) => {
                let len = bytes.len();
                T::try_from(bytes).map(Some).map_err(|_| {
                    ::serde::de::Error::invalid_length(
                        len,
                        &"a byte length accepted by the target type",
                    )
                })
            }
        }
    }
}

/// A `u64` field as a base-62 string ([`Options::encode_u64`] /
/// [`Options::decode_u64`] with [`Options::DEFAULT`]); works without
/// `alloc`.
pub mod u64 {
    use ::serde::de::Deserializer;
    use ::serde::ser::Serializer;

    use crate::options::Options;

    /// Serialises the value as a base-62 string.
    ///
    /// # Errors
    ///
    /// Errors of the serializer.
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(super::DEFAULT.encode_u64(*value).as_str())
    }

    /// Deserialises a base-62 string into a `u64`.
    ///
    /// # Errors
    ///
    /// Decoding errors (including overflow) and errors of the deserializer.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        super::deserialize_text(
            deserializer,
            &super::DEFAULT,
            "a base-62 u64",
            |o: &Options, v: &[u8]| o.decode_u64(v),
        )
    }
}

/// A `u128` field as a base-62 string ([`Options::encode_u128`] /
/// [`Options::decode_u128`] with [`Options::DEFAULT`]); works without
/// `alloc`.
pub mod u128 {
    use ::serde::de::Deserializer;
    use ::serde::ser::Serializer;

    use crate::options::Options;

    /// Serialises the value as a base-62 string.
    ///
    /// # Errors
    ///
    /// Errors of the serializer.
    pub fn serialize<S: Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(super::DEFAULT.encode_u128(*value).as_str())
    }

    /// Deserialises a base-62 string into a `u128`.
    ///
    /// # Errors
    ///
    /// Decoding errors (including overflow) and errors of the deserializer.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
        super::deserialize_text(
            deserializer,
            &super::DEFAULT,
            "a base-62 u128",
            |o: &Options, v: &[u8]| o.decode_u128(v),
        )
    }
}
