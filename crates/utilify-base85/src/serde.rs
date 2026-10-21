//! `serde` helpers (feature `serde`): serialize byte fields as base-85
//! strings with `#[serde(with = "…")]`.
//!
//! Each preset module ([`ascii85`], [`ascii85_bare`], [`adobe`], [`btoa`], [`z85`],
//! [`z85_padded`], [`rfc1924`]) has `serialize` / `deserialize` for any
//! `T: AsRef<[u8]>` / `T: TryFrom<Vec<u8>>` (`Vec<u8>`, `[u8; N]`,
//! `Box<[u8]>`, …) and an `option` submodule for `Option<T>`. Other
//! [`Options`] work through [`serialize_with`] / [`deserialize_with`].
//!
//! Serialization writes a string; deserialization accepts a string (or the
//! encoded text as bytes) and decodes it strictly with the module's
//! options. Errors carry the byte offset in their message.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Keys {
//!     #[serde(with = "utilify_base85::serde::z85")]
//!     public: [u8; 8],
//!     #[serde(with = "utilify_base85::serde::ascii85_bare::option", default)]
//!     note: Option<Vec<u8>>,
//! }
//!
//! let keys = Keys { public: [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B], note: None };
//! let json = serde_json::to_string(&keys).unwrap();
//! assert_eq!(json, r#"{"public":"HelloWorld","note":null}"#);
//! assert_eq!(serde_json::from_str::<Keys>(&json).unwrap(), keys);
//! ```

use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, Deserializer, Visitor};
use ::serde::ser::{self, Serialize, Serializer};

use crate::Options;

/// Serializes `bytes` as a base-85 string with `options`.
///
/// ```
/// # use serde::Serialize;
/// fn wide<S: serde::Serializer>(v: &Vec<u8>, s: S) -> Result<S::Ok, S::Error> {
///     utilify_base85::serde::serialize_with(&utilify_base85::Options::ASCII85_BARE.line_width(72), v, s)
/// }
/// #[derive(Serialize)]
/// struct Doc { #[serde(serialize_with = "wide")] body: Vec<u8> }
/// assert_eq!(serde_json::to_string(&Doc { body: vec![0; 4] }).unwrap(), r#"{"body":"z"}"#);
/// ```
pub fn serialize_with<T, S>(options: &Options, bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    T: AsRef<[u8]> + ?Sized,
    S: Serializer,
{
    let shown = options
        .display(bytes.as_ref())
        .map_err(<S::Error as ser::Error>::custom)?;
    serializer.collect_str(&shown)
}

/// Deserializes a base-85 string with `options` into any
/// `T: TryFrom<Vec<u8>>`.
pub fn deserialize_with<'de, T, D>(options: &Options, deserializer: D) -> Result<T, D::Error>
where
    T: TryFrom<Vec<u8>>,
    D: Deserializer<'de>,
{
    deserializer.deserialize_str(TextVisitor {
        options: *options,
        marker: PhantomData,
    })
}

/// Serializes an `Option` of bytes: `None` as the format's none, `Some` as
/// a base-85 string.
pub fn serialize_option_with<T, S>(
    options: &Options,
    bytes: &Option<T>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    T: AsRef<[u8]>,
    S: Serializer,
{
    struct Shown<'a>(&'a Options, &'a [u8]);
    impl Serialize for Shown<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize_with(self.0, self.1, s)
        }
    }
    match bytes {
        Some(b) => serializer.serialize_some(&Shown(options, b.as_ref())),
        None => serializer.serialize_none(),
    }
}

/// Deserializes an `Option` of bytes written by [`serialize_option_with`].
pub fn deserialize_option_with<'de, T, D>(
    options: &Options,
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    T: TryFrom<Vec<u8>>,
    D: Deserializer<'de>,
{
    deserializer.deserialize_option(OptionVisitor {
        options: *options,
        marker: PhantomData,
    })
}

struct TextVisitor<T> {
    options: Options,
    marker: PhantomData<fn() -> T>,
}

impl<T: TryFrom<Vec<u8>>> TextVisitor<T> {
    fn decode<E: de::Error>(&self, text: &[u8]) -> Result<T, E> {
        let bytes = self.options.decode(text).map_err(E::custom)?;
        let len = bytes.len();
        T::try_from(bytes).map_err(|_| E::invalid_length(len, &"a byte length the target accepts"))
    }
}

impl<'de, T: TryFrom<Vec<u8>>> Visitor<'de> for TextVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a base-85 string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        self.decode(v.as_bytes())
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<T, E> {
        self.decode(v)
    }
}

struct OptionVisitor<T> {
    options: Options,
    marker: PhantomData<fn() -> T>,
}

impl<'de, T: TryFrom<Vec<u8>>> Visitor<'de> for OptionVisitor<T> {
    type Value = Option<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an optional base-85 string")
    }

    fn visit_none<E: de::Error>(self) -> Result<Option<T>, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Option<T>, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Option<T>, D::Error> {
        deserialize_with(&self.options, d).map(Some)
    }
}

macro_rules! preset {
    ($(#[$doc:meta])* $name:ident => $opts:expr) => {
        $(#[$doc])*
        pub mod $name {
            use alloc::vec::Vec;

            use ::serde::{Deserializer, Serializer};

            const OPTIONS: crate::Options = $opts;

            /// Serializes bytes as a string.
            pub fn serialize<T, S>(bytes: &T, serializer: S) -> Result<S::Ok, S::Error>
            where
                T: AsRef<[u8]> + ?Sized,
                S: Serializer,
            {
                super::serialize_with(&OPTIONS, bytes, serializer)
            }

            /// Deserializes bytes from a string.
            pub fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
            where
                T: TryFrom<Vec<u8>>,
                D: Deserializer<'de>,
            {
                super::deserialize_with(&OPTIONS, deserializer)
            }

            /// The same for `Option<T>` fields.
            pub mod option {
                use alloc::vec::Vec;

                use ::serde::{Deserializer, Serializer};

                /// Serializes `Some` bytes as a string, `None` as none.
                pub fn serialize<T, S>(bytes: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
                where
                    T: AsRef<[u8]>,
                    S: Serializer,
                {
                    crate::serde::serialize_option_with(&super::OPTIONS, bytes, serializer)
                }

                /// Deserializes an optional string.
                pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
                where
                    T: TryFrom<Vec<u8>>,
                    D: Deserializer<'de>,
                {
                    crate::serde::deserialize_option_with(&super::OPTIONS, deserializer)
                }
            }
        }
    };
}

preset!(
    /// [`Options::ASCII85`](crate::Options::ASCII85): the PLRM filter form,
    /// ending in `~>`, with a newline at least every 80 characters.
    ascii85 => crate::Options::ASCII85
);
preset!(
    /// [`Options::ASCII85_BARE`](crate::Options::ASCII85_BARE): groups
    /// only, no delimiters or line breaks.
    ascii85_bare => crate::Options::ASCII85_BARE
);
preset!(
    /// [`Options::ADOBE`](crate::Options::ADOBE): `<~` … `~>` strings.
    adobe => crate::Options::ADOBE
);
preset!(
    /// [`Options::BTOA`](crate::Options::BTOA).
    btoa => crate::Options::BTOA
);
preset!(
    /// [`Options::Z85`](crate::Options::Z85): strict, lengths a multiple of 4.
    z85 => crate::Options::Z85
);
preset!(
    /// [`Options::Z85_PADDED`](crate::Options::Z85_PADDED).
    z85_padded => crate::Options::Z85_PADDED
);
preset!(
    /// [`Options::RFC1924`](crate::Options::RFC1924): data in the RFC 1924
    /// alphabet.
    rfc1924 => crate::Options::RFC1924
);
