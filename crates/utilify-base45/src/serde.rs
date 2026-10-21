//! `serde` helpers (feature `serde`): store bytes as RFC 9285 Base45
//! strings.
//!
//! Use with `#[serde(with = "utilify_base45::serde")]` on any field whose
//! type is `AsRef<[u8]>` (serialization) and `TryFrom<Vec<u8>>`
//! (deserialization): `Vec<u8>`, `[u8; N]`, `Box<[u8]>`, ... For `Option`s
//! use [`option`]. Deserialization accepts strings (borrowed or owned) and
//! byte strings holding the text, decodes them strictly (the input bounds the
//! output) and reports [`Error`](crate::Error)'s message, with its position.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Ticket {
//!     #[serde(with = "utilify_base45::serde")]
//!     payload: Vec<u8>,
//!     #[serde(with = "utilify_base45::serde")]
//!     tag: [u8; 2],
//!     #[serde(with = "utilify_base45::serde::option", default)]
//!     extra: Option<Vec<u8>>,
//! }
//!
//! let t = Ticket { payload: b"Hello!!".to_vec(), tag: *b"AB", extra: None };
//! let json = serde_json::to_string(&t)?;
//! assert_eq!(json, r#"{"payload":"%69 VD92EX0","tag":"BB8","extra":null}"#);
//! assert_eq!(serde_json::from_str::<Ticket>(&json)?, t);
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! For another alphabet or [`NonAlphabet::Skip`](crate::NonAlphabet::Skip),
//! write a small `with` module around [`Options::encode`](crate::Options::encode)
//! and [`Options::decode`](crate::Options::decode).

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
use ::serde::ser::Serializer;

use crate::options::Options;

/// Serializes `bytes` as a Base45 string.
///
/// # Errors
///
/// Those of the serializer.
pub fn serialize<S, T>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: AsRef<[u8]> + ?Sized,
{
    serializer.collect_str(&Options::RFC9285.display(bytes.as_ref()))
}

/// Deserializes a Base45 string.
///
/// # Errors
///
/// If the input is not a string, is not valid Base45 (RFC 9285, strict), or
/// does not convert to `T` (for example a wrong length for `[u8; N]`).
pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    deserializer.deserialize_str(Base45Visitor(PhantomData))
}

struct Base45Visitor<T>(PhantomData<T>);

impl<T: TryFrom<Vec<u8>>> Base45Visitor<T> {
    fn convert<E: de::Error>(text: &[u8]) -> Result<T, E> {
        let bytes = Options::RFC9285.decode(text).map_err(E::custom)?;
        let len = bytes.len();
        T::try_from(bytes)
            .map_err(|_| E::invalid_length(len, &"a byte length accepted by the target type"))
    }
}

impl<T: TryFrom<Vec<u8>>> Visitor<'_> for Base45Visitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Base45 (RFC 9285) string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        Self::convert(v.as_bytes())
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        Self::convert(v)
    }
}

/// The same for `Option<T>`: `None` is serialized as none (`null` in JSON).
/// Add `#[serde(default)]` to accept a missing field.
pub mod option {
    use alloc::vec::Vec;
    use core::fmt;
    use core::marker::PhantomData;

    use ::serde::de::{self, Deserializer, Visitor};
    use ::serde::ser::Serializer;

    /// Serializes `Some(bytes)` as a Base45 string and `None` as none.
    ///
    /// # Errors
    ///
    /// Those of the serializer.
    pub fn serialize<S, T>(bytes: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]>,
    {
        match bytes {
            Some(b) => serializer.serialize_some(&Wrap(b.as_ref())),
            None => serializer.serialize_none(),
        }
    }

    /// Deserializes an optional Base45 string.
    ///
    /// # Errors
    ///
    /// As for [`deserialize`](super::deserialize).
    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<Vec<u8>>,
    {
        deserializer.deserialize_option(OptionVisitor(PhantomData))
    }

    struct Wrap<'a>(&'a [u8]);

    impl ::serde::Serialize for Wrap<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            super::serialize(self.0, serializer)
        }
    }

    struct OptionVisitor<T>(PhantomData<T>);

    impl<'de, T: TryFrom<Vec<u8>>> Visitor<'de> for OptionVisitor<T> {
        type Value = Option<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an optional Base45 (RFC 9285) string")
        }

        fn visit_none<E: de::Error>(self) -> Result<Option<T>, E> {
            Ok(None)
        }

        fn visit_unit<E: de::Error>(self) -> Result<Option<T>, E> {
            Ok(None)
        }

        fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<T>, D::Error> {
            super::deserialize(deserializer).map(Some)
        }
    }
}
