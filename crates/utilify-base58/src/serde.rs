//! Serde helpers for `#[serde(with = "…")]`: byte fields as Base58 strings.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Key {
//!     #[serde(with = "utilify_base58::serde")]
//!     public: [u8; 4],
//!     #[serde(with = "utilify_base58::serde::option")]
//!     tag: Option<Vec<u8>>,
//! }
//!
//! let key = Key { public: [0, 0, 0x28, 0x7f], tag: None };
//! let json = serde_json::to_string(&key)?;
//! assert_eq!(json, r#"{"public":"1145k","tag":null}"#);
//! assert_eq!(serde_json::from_str::<Key>(&json)?, key);
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! The value is always serialized as a string (also by binary formats).
//! Deserialization accepts a string, or bytes holding the UTF-8 text, and
//! applies [`Limits::DEFAULT`] to its length. The target type is anything
//! `TryFrom<Vec<u8>>`: `Vec<u8>`, `Box<[u8]>`, `[u8; N]` (the length must
//! match), and so on.
//!
//! For another alphabet or other limits, write a small `with` module around
//! [`serialize_with_alphabet`] and [`deserialize_with_alphabet`]:
//!
//! ```
//! mod ripple {
//!     use utilify_base58::{Alphabet, Limits};
//!
//!     pub fn serialize<S: serde::Serializer>(v: &Vec<u8>, s: S) -> Result<S::Ok, S::Error> {
//!         utilify_base58::serde::serialize_with_alphabet(&Alphabet::RIPPLE, v, s)
//!     }
//!     pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
//!         utilify_base58::serde::deserialize_with_alphabet(&Alphabet::RIPPLE, Limits::DEFAULT, d)
//!     }
//! }
//!
//! #[derive(serde::Serialize, serde::Deserialize)]
//! struct Account(#[serde(with = "ripple")] Vec<u8>);
//!
//! assert_eq!(serde_json::to_string(&Account(vec![0, 0]))?, r#""rr""#);
//! # Ok::<(), serde_json::Error>(())
//! ```

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
use ::serde::ser::{Serialize, Serializer};

use crate::error::DecodeError;
use crate::{Alphabet, Limits};

/// How the visitor turns text into bytes.
#[derive(Clone, Copy)]
enum Mode {
    Plain,
    #[cfg(feature = "check")]
    Check,
}

fn decode_text(
    alphabet: &Alphabet,
    limits: Limits,
    mode: Mode,
    text: &[u8],
) -> Result<Vec<u8>, DecodeError> {
    if text.len() > limits.max_input_len() {
        return Err(DecodeError::too_long(limits.max_input_len()));
    }
    match mode {
        Mode::Plain => alphabet.decode(text),
        #[cfg(feature = "check")]
        Mode::Check => alphabet.decode_check(text),
    }
}

struct Base58Visitor<'a, T> {
    alphabet: &'a Alphabet,
    limits: Limits,
    mode: Mode,
    target: PhantomData<T>,
}

impl<'de, T: TryFrom<Vec<u8>>> Visitor<'de> for Base58Visitor<'_, T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.mode {
            Mode::Plain => f.write_str("a Base58 string"),
            #[cfg(feature = "check")]
            Mode::Check => f.write_str("a Base58Check string"),
        }
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        self.visit_bytes(v.as_bytes())
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        let bytes = decode_text(self.alphabet, self.limits, self.mode, v).map_err(E::custom)?;
        let len = bytes.len();
        T::try_from(bytes).map_err(|_| E::invalid_length(len, &"a byte length the field accepts"))
    }
}

fn deserialize_mode<'de, D, T>(
    alphabet: &Alphabet,
    limits: Limits,
    mode: Mode,
    deserializer: D,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    deserializer.deserialize_str(Base58Visitor {
        alphabet,
        limits,
        mode,
        target: PhantomData,
    })
}

/// Serializes bytes as a Bitcoin-alphabet Base58 string.
pub fn serialize<S, T>(value: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: AsRef<[u8]> + ?Sized,
{
    serialize_with_alphabet(&Alphabet::BITCOIN, value, serializer)
}

/// Deserializes a Bitcoin-alphabet Base58 string, with [`Limits::DEFAULT`].
pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    deserialize_with_alphabet(&Alphabet::BITCOIN, Limits::DEFAULT, deserializer)
}

/// Serializes bytes as a Base58 string in `alphabet`.
pub fn serialize_with_alphabet<S, T>(
    alphabet: &Alphabet,
    value: &T,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: AsRef<[u8]> + ?Sized,
{
    serializer.collect_str(&alphabet.display(value.as_ref()))
}

/// Deserializes a Base58 string in `alphabet`, rejecting text longer than
/// `limits.max_input_len()` bytes.
pub fn deserialize_with_alphabet<'de, D, T>(
    alphabet: &Alphabet,
    limits: Limits,
    deserializer: D,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    deserialize_mode(alphabet, limits, Mode::Plain, deserializer)
}

/// A value to serialize as Base58, for `serialize_some`.
struct Encoded<'a, T: ?Sized> {
    alphabet: &'a Alphabet,
    mode: Mode,
    value: &'a T,
}

impl<T: AsRef<[u8]> + ?Sized> Serialize for Encoded<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.mode {
            Mode::Plain => serialize_with_alphabet(self.alphabet, self.value, serializer),
            #[cfg(feature = "check")]
            Mode::Check => {
                let text = self.alphabet.encode_check(self.value.as_ref());
                serializer.serialize_str(&text)
            }
        }
    }
}

struct OptionVisitor<'a, T> {
    alphabet: &'a Alphabet,
    limits: Limits,
    mode: Mode,
    target: PhantomData<T>,
}

impl<'de, T: TryFrom<Vec<u8>>> Visitor<'de> for OptionVisitor<'_, T> {
    type Value = Option<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an optional Base58 string")
    }

    fn visit_none<E: de::Error>(self) -> Result<Option<T>, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Option<T>, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<T>, D::Error> {
        deserialize_mode(self.alphabet, self.limits, self.mode, deserializer).map(Some)
    }
}

fn serialize_option<S, T>(
    alphabet: &Alphabet,
    mode: Mode,
    value: &Option<T>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: AsRef<[u8]>,
{
    match value {
        Some(value) => serializer.serialize_some(&Encoded {
            alphabet,
            mode,
            value,
        }),
        None => serializer.serialize_none(),
    }
}

fn deserialize_option<'de, D, T>(
    alphabet: &Alphabet,
    limits: Limits,
    mode: Mode,
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    deserializer.deserialize_option(OptionVisitor {
        alphabet,
        limits,
        mode,
        target: PhantomData,
    })
}

/// `Option` fields: `None` is the format's null, `Some` a Base58 string.
pub mod option {
    use super::*;

    /// Serializes `Option` bytes as null or a Bitcoin-alphabet Base58 string.
    pub fn serialize<S, T>(value: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]>,
    {
        serialize_with_alphabet(&Alphabet::BITCOIN, value, serializer)
    }

    /// Deserializes null or a Bitcoin-alphabet Base58 string, with
    /// [`Limits::DEFAULT`].
    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<Vec<u8>>,
    {
        deserialize_with_alphabet(&Alphabet::BITCOIN, Limits::DEFAULT, deserializer)
    }

    /// Serializes `Option` bytes in `alphabet`.
    pub fn serialize_with_alphabet<S, T>(
        alphabet: &Alphabet,
        value: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]>,
    {
        serialize_option(alphabet, Mode::Plain, value, serializer)
    }

    /// Deserializes null or a Base58 string in `alphabet`, with `limits`.
    pub fn deserialize_with_alphabet<'de, D, T>(
        alphabet: &Alphabet,
        limits: Limits,
        deserializer: D,
    ) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<Vec<u8>>,
    {
        deserialize_option(alphabet, limits, Mode::Plain, deserializer)
    }
}

/// Base58Check fields (`#[serde(with = "utilify_base58::serde::check")]`):
/// the payload is serialized with its checksum, and the checksum is verified
/// on deserialization.
#[cfg(feature = "check")]
#[cfg_attr(docsrs, doc(cfg(feature = "check")))]
pub mod check {
    use super::*;

    /// Serializes a payload as a Bitcoin-alphabet Base58Check string.
    pub fn serialize<S, T>(value: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]> + ?Sized,
    {
        serialize_with_alphabet(&Alphabet::BITCOIN, value, serializer)
    }

    /// Deserializes and verifies a Bitcoin-alphabet Base58Check string, with
    /// [`Limits::DEFAULT`].
    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<Vec<u8>>,
    {
        deserialize_with_alphabet(&Alphabet::BITCOIN, Limits::DEFAULT, deserializer)
    }

    /// Serializes a payload as a Base58Check string in `alphabet`.
    pub fn serialize_with_alphabet<S, T>(
        alphabet: &Alphabet,
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]> + ?Sized,
    {
        Encoded {
            alphabet,
            mode: Mode::Check,
            value,
        }
        .serialize(serializer)
    }

    /// Deserializes and verifies a Base58Check string in `alphabet`, with
    /// `limits`.
    pub fn deserialize_with_alphabet<'de, D, T>(
        alphabet: &Alphabet,
        limits: Limits,
        deserializer: D,
    ) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<Vec<u8>>,
    {
        deserialize_mode(alphabet, limits, Mode::Check, deserializer)
    }

    /// `Option` Base58Check fields.
    pub mod option {
        use super::super::*;

        /// Serializes `Option` payloads as null or a Bitcoin-alphabet
        /// Base58Check string.
        pub fn serialize<S, T>(value: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
        where
            S: Serializer,
            T: AsRef<[u8]>,
        {
            serialize_with_alphabet(&Alphabet::BITCOIN, value, serializer)
        }

        /// Deserializes null or a verified Bitcoin-alphabet Base58Check
        /// string, with [`Limits::DEFAULT`].
        pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
        where
            D: Deserializer<'de>,
            T: TryFrom<Vec<u8>>,
        {
            deserialize_with_alphabet(&Alphabet::BITCOIN, Limits::DEFAULT, deserializer)
        }

        /// Serializes `Option` payloads in `alphabet`.
        pub fn serialize_with_alphabet<S, T>(
            alphabet: &Alphabet,
            value: &Option<T>,
            serializer: S,
        ) -> Result<S::Ok, S::Error>
        where
            S: Serializer,
            T: AsRef<[u8]>,
        {
            serialize_option(alphabet, Mode::Check, value, serializer)
        }

        /// Deserializes null or a verified Base58Check string in `alphabet`.
        pub fn deserialize_with_alphabet<'de, D, T>(
            alphabet: &Alphabet,
            limits: Limits,
            deserializer: D,
        ) -> Result<Option<T>, D::Error>
        where
            D: Deserializer<'de>,
            T: TryFrom<Vec<u8>>,
        {
            deserialize_option(alphabet, limits, Mode::Check, deserializer)
        }
    }
}
