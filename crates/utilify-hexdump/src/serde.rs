//! `#[serde(with = "...")]` helpers that store byte fields as hex strings:
//! [`hex`] (bare, `deadbeef`) and [`colon`] (`de:ad:be:ef`, the usual form
//! of fingerprints and MAC addresses).
//!
//! Fields may be any `T: AsRef<[u8]>` to serialise and any
//! `T: TryFrom<Vec<u8>>` to deserialise (`Vec<u8>`, `Box<[u8]>`,
//! `[u8; N]`, ...). Decoding is strict ([`crate::hex::decode`] with the
//! module's delimiter, either letter case) and its errors carry the column.
//! A hex dump is a rendering of bytes, not a data model, so the crate is not
//! a serde data format.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Key {
//!     #[serde(with = "utilify_hexdump::serde::colon")]
//!     fingerprint: [u8; 4],
//!     #[serde(with = "utilify_hexdump::serde::hex")]
//!     salt: Vec<u8>,
//! }
//!
//! let k = Key { fingerprint: [0xde, 0xad, 0xbe, 0xef], salt: vec![1, 2] };
//! let json = serde_json::to_string(&k).unwrap();
//! assert_eq!(json, r#"{"fingerprint":"de:ad:be:ef","salt":"0102"}"#);
//! assert_eq!(serde_json::from_str::<Key>(&json).unwrap(), k);
//! ```

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
use ::serde::ser::Serializer;

use crate::hex::{Delimiter, EncodeOptions, display};

fn serialize_with<S: Serializer>(bytes: &[u8], d: Delimiter, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(&display(bytes, &EncodeOptions::new(d)))
}

struct HexVisitor<T> {
    delimiter: Delimiter,
    out: PhantomData<T>,
}

impl<T: TryFrom<Vec<u8>>> HexVisitor<T> {
    fn finish<E: de::Error>(&self, text: &str) -> Result<T, E> {
        let bytes = crate::hex::decode(text, Some(self.delimiter)).map_err(E::custom)?;
        let n = bytes.len();
        T::try_from(bytes).map_err(|_| E::invalid_length(n, &"a byte string of the field's length"))
    }
}

impl<T: TryFrom<Vec<u8>>> Visitor<'_> for HexVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a hex string ({} delimiter)", self.delimiter)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        self.finish(v)
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        let s = core::str::from_utf8(v)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(v), &self))?;
        self.finish(s)
    }
}

fn deserialize_with<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(
    d: D,
    delimiter: Delimiter,
) -> Result<T, D::Error> {
    d.deserialize_str(HexVisitor {
        delimiter,
        out: PhantomData,
    })
}

/// Bytes as bare lower-case hex (`deadbeef`); either case is accepted.
pub mod hex {
    use super::*;

    /// Serialises `bytes` as bare lower-case hex.
    pub fn serialize<S: Serializer, T: AsRef<[u8]> + ?Sized>(
        bytes: &T,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        serialize_with(bytes.as_ref(), Delimiter::Bare, s)
    }

    /// Deserialises bare hex.
    pub fn deserialize<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(
        d: D,
    ) -> Result<T, D::Error> {
        deserialize_with(d, Delimiter::Bare)
    }
}

/// Bytes as colon-separated lower-case hex (`de:ad:be:ef`); either case is
/// accepted.
pub mod colon {
    use super::*;

    /// Serialises `bytes` as colon-separated lower-case hex.
    pub fn serialize<S: Serializer, T: AsRef<[u8]> + ?Sized>(
        bytes: &T,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        serialize_with(bytes.as_ref(), Delimiter::Colon, s)
    }

    /// Deserialises colon-separated hex.
    pub fn deserialize<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(
        d: D,
    ) -> Result<T, D::Error> {
        deserialize_with(d, Delimiter::Colon)
    }
}
