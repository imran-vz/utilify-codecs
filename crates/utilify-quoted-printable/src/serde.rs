//! `serde` helpers that store bytes as Quoted-Printable strings, for
//! `#[serde(with = "…")]`.
//!
//! - [`serialize`] / [`deserialize`] (this module): RFC 2045 §6.7 in
//!   [`Mode::Binary`] (CR and LF are data and are
//!   escaped, as the RFC requires for binary data, so every byte string
//!   round-trips exactly), 76-character lines, CRLF soft breaks, and strict
//!   decoding.
//! - [`lenient`]: the same encoding, lenient decoding.
//! - [`q`]: the RFC 2047 §4.2 "Q" encoding ([`encode_q`](crate::encode_q),
//!   strict [`decode_q`](crate::decode_q)).
//!
//! Deserialisation accepts a string or bytes, and produces any `T:
//! From<Vec<u8>>` (`Vec<u8>`, `Box<[u8]>`, …). Decoded output is at most
//! twice the size of the input.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Part {
//!     #[serde(with = "utilify_quoted_printable::serde")]
//!     body: Vec<u8>,
//!     #[serde(with = "utilify_quoted_printable::serde::q")]
//!     name: Vec<u8>,
//! }
//!
//! let part = Part { body: b"caf\xE9 = 3\r\n".to_vec(), name: b"Andr\xE9 M".to_vec() };
//! let json = serde_json::to_string(&part).unwrap();
//! assert_eq!(json, r#"{"body":"caf=E9 =3D 3=0D=0A","name":"Andr=E9_M"}"#);
//! assert_eq!(serde_json::from_str::<Part>(&json).unwrap(), part);
//! ```

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
use ::serde::ser::Serializer;

use crate::error::Result;
use crate::options::{DecodeOptions, EncodeOptions, Mode};

/// Serialises `bytes` as a Quoted-Printable string, in binary mode.
///
/// # Errors
///
/// Errors from the serializer.
pub fn serialize<S, T>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
    T: AsRef<[u8]> + ?Sized,
{
    serializer.serialize_str(&crate::encode_with(bytes.as_ref(), &BINARY))
}

/// Byte strings are binary data (RFC 2045 §6.7, "WARNING TO IMPLEMENTORS").
const BINARY: EncodeOptions = EncodeOptions::RFC2045.mode(Mode::Binary);

/// Deserialises a Quoted-Printable string, decoding strictly.
///
/// # Errors
///
/// A custom error naming the [`Error`](crate::Error) when the string is not
/// valid Quoted-Printable; errors from the deserializer.
pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: From<Vec<u8>>,
{
    deserializer.deserialize_str(QpVisitor(
        |input: &[u8]| crate::decode_with(input, &DecodeOptions::STRICT),
        PhantomData,
    ))
}

/// Quoted-Printable with lenient decoding (see
/// [`Strictness::Lenient`](crate::Strictness::Lenient)); fails only on the white-space resource limit.
pub mod lenient {
    use alloc::vec::Vec;
    use core::marker::PhantomData;

    use ::serde::de::Deserializer;
    use ::serde::ser::Serializer;

    use super::QpVisitor;
    use crate::error::Result;
    use crate::options::DecodeOptions;

    /// Serialises `bytes` as a Quoted-Printable string, in binary mode.
    ///
    /// # Errors
    ///
    /// Errors from the serializer.
    pub fn serialize<S, T>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]> + ?Sized,
    {
        super::serialize(bytes, serializer)
    }

    /// Deserialises a Quoted-Printable string, decoding leniently.
    ///
    /// # Errors
    ///
    /// Errors from the deserializer.
    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: From<Vec<u8>>,
    {
        deserializer.deserialize_str(QpVisitor(
            |input: &[u8]| crate::decode_with(input, &DecodeOptions::LENIENT),
            PhantomData,
        ))
    }
}

/// The RFC 2047 §4.2 "Q" encoding.
pub mod q {
    use alloc::vec::Vec;
    use core::marker::PhantomData;

    use ::serde::de::Deserializer;
    use ::serde::ser::Serializer;

    use super::QpVisitor;
    use crate::error::Result;
    use crate::options::Strictness;

    /// Serialises `bytes` as "Q" `encoded-text` ([`encode_q`](crate::encode_q)).
    ///
    /// # Errors
    ///
    /// Errors from the serializer.
    pub fn serialize<S, T>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: AsRef<[u8]> + ?Sized,
    {
        serializer.serialize_str(&crate::encode_q(bytes.as_ref()))
    }

    /// Deserialises "Q" `encoded-text`, decoding strictly.
    ///
    /// # Errors
    ///
    /// A custom error naming the [`Error`](crate::Error) when the string is
    /// not valid "Q" `encoded-text`; errors from the deserializer.
    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: From<Vec<u8>>,
    {
        deserializer.deserialize_str(QpVisitor(
            |input: &[u8]| crate::decode_q(input, Strictness::Strict),
            PhantomData,
        ))
    }
}

/// Decodes a string or bytes with `F`.
struct QpVisitor<F, T>(F, PhantomData<fn() -> T>);

impl<F, T> QpVisitor<F, T>
where
    F: Fn(&[u8]) -> Result<Vec<u8>>,
    T: From<Vec<u8>>,
{
    fn decode<E: de::Error>(&self, input: &[u8]) -> Result<T, E> {
        (self.0)(input).map(T::from).map_err(E::custom)
    }
}

impl<F, T> Visitor<'_> for QpVisitor<F, T>
where
    F: Fn(&[u8]) -> Result<Vec<u8>>,
    T: From<Vec<u8>>,
{
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Quoted-Printable string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        self.decode(v.as_bytes())
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        self.decode(v)
    }
}
