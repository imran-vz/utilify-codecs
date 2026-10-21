//! serde support.
//!
//! * [`CodePage`] serializes as its number (a `u16`). Human-readable
//!   formats deserialize it from a number or a string (a number or a name,
//!   as `CodePage::from_str` accepts); compact formats from the `u16`.
//! * [`Options`], [`OnError`](crate::OnError) and
//!   [`BomHandling`](crate::BomHandling) derive `Serialize` /
//!   `Deserialize`.
//! * [`Encoded`] stores a text field as bytes in a code page, for
//!   `#[serde(with = "…")]`: strict encoding when serializing (an
//!   unencodable character is a serialization error), strict decoding when
//!   deserializing. Deserialization accepts byte strings and sequences of
//!   integers 0-255 (what `serde_json` writes for bytes).
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Record {
//!     page: utilify_codepages::CodePage,
//!     #[serde(with = "utilify_codepages::serde::Encoded::<20127>")]
//!     name: String,
//! }
//!
//! let r = Record { page: "utf-8".parse().unwrap(), name: "Ada".into() };
//! let json = serde_json::to_string(&r).unwrap();
//! assert_eq!(json, r#"{"page":65001,"name":[65,100,97]}"#);
//! assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), r);
//! ```

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use core::str::FromStr;

use ::serde::de::{self, Deserializer, SeqAccess, Visitor};
use ::serde::ser::{self, Serializer};
use ::serde::{Deserialize, Serialize};

use crate::{CodePage, Error, Options};

impl Serialize for CodePage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.number())
    }
}

impl<'de> Deserialize<'de> for CodePage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;

        impl Visitor<'_> for V {
            type Value = CodePage;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a code page number or name")
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<CodePage, E> {
                let n = u32::try_from(v).unwrap_or(u32::MAX);
                CodePage::new(n).ok_or_else(|| E::custom(Error::UnknownCodePage(n)))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<CodePage, E> {
                match u64::try_from(v) {
                    Ok(v) => self.visit_u64(v),
                    Err(_) => Err(E::invalid_value(de::Unexpected::Signed(v), &self)),
                }
            }

            fn visit_u16<E: de::Error>(self, v: u16) -> Result<CodePage, E> {
                self.visit_u64(u64::from(v))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<CodePage, E> {
                CodePage::from_str(v).map_err(E::custom)
            }
        }

        // Human-readable formats (JSON, TOML, ...) take a number or a name;
        // compact ones (bincode, postcard, ...) carry the u16 written by
        // `Serialize`.
        if deserializer.is_human_readable() {
            deserializer.deserialize_any(V)
        } else {
            deserializer.deserialize_u16(V)
        }
    }
}

/// `#[serde(with = "utilify_codepages::serde::Encoded::<N>")]`: a text field
/// stored as its bytes in code page `N` (see the [module docs](self)).
/// Works with any field type that is `AsRef<str>` when serializing and
/// `From<String>` when deserializing (`String`, `Box<str>`, `Cow<str>`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Encoded<const CP: u16>;

impl<const CP: u16> Encoded<CP> {
    /// Serializes `text` as bytes in code page `CP`.
    ///
    /// # Errors
    ///
    /// When the page is not compiled in or a character is unencodable.
    pub fn serialize<T, S>(text: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: AsRef<str> + ?Sized,
        S: Serializer,
    {
        let cp = CodePage::new(u32::from(CP))
            .ok_or_else(|| ser::Error::custom(Error::UnknownCodePage(u32::from(CP))))?;
        let bytes = cp
            .encode(text.as_ref(), &Options::STRICT)
            .map_err(ser::Error::custom)?;
        serializer.serialize_bytes(&bytes)
    }

    /// Deserializes bytes in code page `CP` into text.
    ///
    /// # Errors
    ///
    /// When the page is not compiled in, the input is not bytes, or the
    /// bytes are not valid in the page.
    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
    where
        T: From<String>,
        D: Deserializer<'de>,
    {
        struct V<const CP: u16, T>(PhantomData<T>);

        impl<const CP: u16, T: From<String>> V<CP, T> {
            fn decode<E: de::Error>(bytes: &[u8]) -> Result<T, E> {
                let cp = CodePage::new(u32::from(CP))
                    .ok_or_else(|| E::custom(Error::UnknownCodePage(u32::from(CP))))?;
                let text = cp.decode(bytes, &Options::STRICT).map_err(E::custom)?;
                Ok(T::from(text.into_owned()))
            }
        }

        impl<'de, const CP: u16, T: From<String>> Visitor<'de> for V<CP, T> {
            type Value = T;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "bytes in code page {CP}")
            }

            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
                Self::decode(v)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<T, A::Error> {
                let mut bytes = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
                while let Some(b) = seq.next_element::<u8>()? {
                    bytes.push(b);
                }
                Self::decode(&bytes)
            }
        }

        deserializer.deserialize_bytes(V::<CP, T>(PhantomData))
    }
}
