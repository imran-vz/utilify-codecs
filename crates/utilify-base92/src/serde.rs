//! `serde` helpers: byte fields as base92 strings.
//!
//! Use with `#[serde(with = "utilify_base92::serde")]` on a field whose type
//! is `Vec<u8>`, `[u8; N]`, `Box<[u8]>` or anything else that is
//! `AsRef<[u8]>` and `TryFrom<Vec<u8>>`, and
//! `#[serde(with = "utilify_base92::serde::option")]` for an `Option` of
//! one. Encoding uses [`Options::SPEC`](crate::Options::SPEC) and decoding
//! is strict; decoding is bounded by the size of the string the
//! deserializer provides (the output is always shorter).
//!
//! Serialization goes through `Serializer::collect_str`, so formats such as
//! `serde_json` encode without an intermediate `String`. Deserialization
//! accepts a string or a byte string (taken as base92 text), borrowed or
//! owned.
//!
//! ```
//! # #[cfg(feature = "serde")]
//! # fn main() {
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Record {
//!     #[serde(with = "utilify_base92::serde")]
//!     data: Vec<u8>,
//!     #[serde(with = "utilify_base92::serde")]
//!     tag: [u8; 2],
//!     #[serde(with = "utilify_base92::serde::option", default)]
//!     extra: Option<Vec<u8>>,
//! }
//!
//! let r = Record { data: b"hello world".to_vec(), tag: *b"ok", extra: None };
//! let json = serde_json::to_string(&r).unwrap();
//! assert_eq!(json, r#"{"data":"Fc_$aOTdKnsM*k","tag":"I2:","extra":null}"#);
//! assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), r);
//! # }
//! # #[cfg(not(feature = "serde"))]
//! # fn main() {}
//! ```

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
use ::serde::ser::{Serialize, Serializer};

use crate::display::Base92Display;
use crate::options::Options;
use crate::slice::decode_with;

/// Serializes bytes as a base92 string.
///
/// # Errors
///
/// Whatever the serializer returns.
pub fn serialize<T, S>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    T: AsRef<[u8]> + ?Sized,
    S: Serializer,
{
    serializer.collect_str(&Base92Display::new(bytes.as_ref()))
}

/// Deserializes bytes from a base92 string.
///
/// # Errors
///
/// A custom error naming the [`Error`](crate::Error) if the string is not
/// strict base92, an invalid-length error if the bytes do not fit `T`
/// (such as an array of the wrong size), or the deserializer's error.
pub fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: TryFrom<Vec<u8>>,
    D: Deserializer<'de>,
{
    deserializer.deserialize_str(Base92Visitor(PhantomData))
}

struct Base92Visitor<T>(PhantomData<T>);

impl<T: TryFrom<Vec<u8>>> Base92Visitor<T> {
    fn decode<E: de::Error>(&self, text: &[u8]) -> Result<T, E> {
        let bytes = decode_with(text, Options::SPEC)
            .map_err(|e| E::custom(format_args!("invalid base92: {e}")))?;
        let len = bytes.len();
        T::try_from(bytes).map_err(|_| E::invalid_length(len, self))
    }
}

impl<T: TryFrom<Vec<u8>>> Visitor<'_> for Base92Visitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a base92 string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        self.decode(v.as_bytes())
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        self.decode(v)
    }
}

/// `serde` helpers for `Option` fields: `None` is `null` (or the format's
/// equivalent), `Some(bytes)` a base92 string.
///
/// Add `#[serde(default)]` too so that a missing field reads as `None`.
pub mod option {
    use super::{Base92Display, Deserializer, PhantomData, Serialize, Serializer, Vec, de, fmt};

    /// Serializes `Some(bytes)` as a base92 string and `None` as none.
    ///
    /// # Errors
    ///
    /// Whatever the serializer returns.
    pub fn serialize<T, S>(value: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: AsRef<[u8]>,
        S: Serializer,
    {
        match value {
            Some(bytes) => serializer.serialize_some(&AsBase92(bytes.as_ref())),
            None => serializer.serialize_none(),
        }
    }

    /// Deserializes an optional base92 string.
    ///
    /// # Errors
    ///
    /// As [`super::deserialize`].
    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        T: TryFrom<Vec<u8>>,
        D: Deserializer<'de>,
    {
        deserializer.deserialize_option(OptionVisitor(PhantomData))
    }

    struct AsBase92<'a>(&'a [u8]);

    impl Serialize for AsBase92<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(&Base92Display::new(self.0))
        }
    }

    struct OptionVisitor<T>(PhantomData<T>);

    impl<'de, T: TryFrom<Vec<u8>>> de::Visitor<'de> for OptionVisitor<T> {
        type Value = Option<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an optional base92 string")
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            super::deserialize(d).map(Some)
        }
    }
}
