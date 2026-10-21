// The README's examples use the byte-string and I/O APIs, so it is the crate
// documentation when `std` is on (the default, and docs.rs).
#![cfg_attr(feature = "std", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "std"),
    doc = "Base62 as big-integer radix conversion with GMP, inverted or custom \
           alphabets and an explicit leading-zero policy. This build has no `std`; \
           see the README (crate documentation with the default features) for \
           the full guide.\n\n```\nassert_eq!(utilify_base62::encode_u64(61), \"z\");\n```"
)]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod alphabet;
#[cfg(feature = "alloc")]
mod bytes;
mod error;
mod int;
#[cfg(feature = "std")]
mod io;
mod options;
#[cfg(feature = "serde")]
pub mod serde;
mod width;

pub use alphabet::Alphabet;
#[cfg(feature = "alloc")]
pub use bytes::Display;
pub use error::{Error, ErrorKind, Result};
pub use int::EncodedInt;
pub use options::{DEFAULT_MAX_INPUT_LEN, InvalidSymbols, LeadingZeros, Options};

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

/// The options of the free functions.
static DEFAULT: Options = Options::DEFAULT;

/// Encodes with [`Options::DEFAULT`] ([`Alphabet::GMP`], leading zero
/// bytes preserved).
///
/// ```
/// assert_eq!(utilify_base62::encode(b"\0Hello"), "05TP3P3v");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode(input: &[u8]) -> String {
    DEFAULT.encode(input)
}

/// Encodes with [`Options::DEFAULT`] and appends the text to `out`.
#[cfg(feature = "alloc")]
pub fn encode_into(input: &[u8], out: &mut String) {
    DEFAULT.encode_into(input, out);
}

/// Decodes with [`Options::DEFAULT`] (strict, leading zero symbols
/// preserved, 64 KiB input limit).
///
/// Accepts `&str`, `String`, `&[u8]` or anything else that is bytes.
///
/// # Errors
///
/// See [`Options::decode`].
///
/// ```
/// use utilify_base62::ErrorKind;
///
/// assert_eq!(utilify_base62::decode("05TP3P3v")?, b"\0Hello");
/// assert_eq!(utilify_base62::decode(b"05TP3P3v")?, b"\0Hello");
/// assert!(utilify_base62::decode("5TP3 P3v").is_err());
/// assert_eq!(utilify_base62::decode([0xff]).unwrap_err().kind(), ErrorKind::InvalidUtf8);
/// # Ok::<(), utilify_base62::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    DEFAULT.decode(input)
}

/// Decodes with [`Options::DEFAULT`] and appends the bytes to `out`.
///
/// # Errors
///
/// See [`Options::decode_into`].
#[cfg(feature = "alloc")]
pub fn decode_into(input: impl AsRef<[u8]>, out: &mut Vec<u8>) -> Result<usize> {
    DEFAULT.decode_into(input, out)
}

/// A [`core::fmt::Display`] adapter encoding `input` with
/// [`Options::DEFAULT`].
///
/// ```
/// assert_eq!(format!("{}", utilify_base62::display(b"Hi")), "4oz");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn display(input: &[u8]) -> Display<'_> {
    DEFAULT.display(input)
}

/// Encodes a `u64` with [`Options::DEFAULT`] (minimal digits), without
/// allocating.
///
/// ```
/// assert_eq!(utilify_base62::encode_u64(61), "z");
/// assert_eq!(utilify_base62::encode_u64(u64::MAX), "LygHa16AHYF");
/// ```
#[must_use]
pub fn encode_u64(value: u64) -> EncodedInt {
    DEFAULT.encode_u64(value)
}

/// Decodes a `u64` with [`Options::DEFAULT`].
///
/// # Errors
///
/// See [`Options::decode_u64`].
pub fn decode_u64(input: impl AsRef<[u8]>) -> Result<u64> {
    DEFAULT.decode_u64(input)
}

/// Encodes a `u128` with [`Options::DEFAULT`] (minimal digits), without
/// allocating.
#[must_use]
pub fn encode_u128(value: u128) -> EncodedInt {
    DEFAULT.encode_u128(value)
}

/// Decodes a `u128` with [`Options::DEFAULT`].
///
/// # Errors
///
/// See [`Options::decode_u128`].
pub fn decode_u128(input: impl AsRef<[u8]>) -> Result<u128> {
    DEFAULT.decode_u128(input)
}
