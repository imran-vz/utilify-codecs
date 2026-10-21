#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

mod alphabet;
#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod budget;
mod display;
mod engine;
mod error;
#[cfg(feature = "std")]
mod io;
mod options;
#[cfg(feature = "std")]
mod stream;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

pub use alphabet::Alphabet;
pub use display::Base45Display;
pub use error::{AlphabetError, Error, ErrorKind, Result};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::{DecoderReader, EncoderWriter};
pub use options::{NonAlphabet, Options};

/// Number of symbols in the encoding of `len` bytes (RFC 9285, Section 4:
/// three per pair of bytes, two for a trailing byte), or `None` if that
/// number does not fit in a `usize`. With the RFC 9285 alphabet (or any
/// ASCII alphabet) this is also the length in bytes; see
/// [`Options::encoded_byte_len`] for other alphabets.
///
/// ```
/// assert_eq!(utilify_base45::encoded_len(7), Some(11));
/// assert_eq!(utilify_base45::encoded_len(usize::MAX), None);
/// ```
#[must_use]
pub const fn encoded_len(len: usize) -> Option<usize> {
    match (len / 2).checked_mul(3) {
        Some(n) => n.checked_add((len % 2) * 2),
        None => None,
    }
}

/// An upper bound on the number of bytes decoded from `len` bytes of input,
/// with any options: two bytes per three symbols, one for a final pair.
/// Exact for valid input with an ASCII alphabet and no skipped characters.
///
/// ```
/// assert_eq!(utilify_base45::decoded_len_estimate(11), 7);
/// assert_eq!(utilify_base45::decoded_len_estimate(3), 2);
/// ```
#[must_use]
pub const fn decoded_len_estimate(len: usize) -> usize {
    len / 3 * 2 + (len % 3) / 2
}

/// Encodes `input` with the RFC 9285 alphabet (Section 4).
///
/// ```
/// assert_eq!(utilify_base45::encode(b"Hello!!"), "%69 VD92EX0");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(input: &[u8]) -> String {
    Options::RFC9285.encode(input)
}

/// Encodes `input` with the RFC 9285 alphabet, appending to `out`.
///
/// ```
/// let mut s = String::from("HC1:");
/// utilify_base45::encode_into(b"AB", &mut s);
/// assert_eq!(s, "HC1:BB8");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_into(input: &[u8], out: &mut String) {
    Options::RFC9285.encode_into(input, out);
}

/// Encodes `input` with the RFC 9285 alphabet into `out`, returning the
/// number of bytes written ([`encoded_len`] is enough). No allocation.
///
/// ```
/// let mut buf = [0u8; 16];
/// let n = utilify_base45::encode_to_slice(b"ietf!", &mut buf)?;
/// assert_eq!(&buf[..n], b"QED8WEX0");
/// assert!(utilify_base45::encode_to_slice(b"ietf!", &mut buf[..4]).is_err());
/// # Ok::<(), utilify_base45::Error>(())
/// ```
///
/// # Errors
///
/// [`ErrorKind::OutputTooSmall`], as for [`Options::encode_to_slice`].
pub fn encode_to_slice(input: &[u8], out: &mut [u8]) -> Result<usize> {
    Options::RFC9285.encode_to_slice(input, out)
}

/// Encodes `input` with the RFC 9285 alphabet to a [`core::fmt::Write`].
///
/// # Errors
///
/// Only those of `out`.
pub fn encode_to_fmt<W: core::fmt::Write + ?Sized>(input: &[u8], out: &mut W) -> core::fmt::Result {
    Options::RFC9285.encode_to_fmt(input, out)
}

/// A [`Display`](core::fmt::Display) wrapper that encodes `input` with the
/// RFC 9285 alphabet when formatted, without allocating.
///
/// ```
/// assert_eq!(utilify_base45::display(b"AB").to_string(), "BB8");
/// ```
#[must_use]
pub const fn display(input: &[u8]) -> Base45Display<'_> {
    Base45Display::new(input, &Options::RFC9285)
}

/// Decodes RFC 9285 Base45 (Section 4, with the checks of Section 6).
///
/// ```
/// assert_eq!(utilify_base45::decode("QED8WEX0")?, b"ietf!");
/// assert!(utilify_base45::decode("GGW").is_err()); // 65536
/// # Ok::<(), utilify_base45::Error>(())
/// ```
///
/// # Errors
///
/// See [`ErrorKind`]; the error carries the byte offset.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    Options::RFC9285.decode(input)
}

/// Decodes RFC 9285 Base45, appending to `out`; returns the number of bytes
/// appended. On error `out` keeps its original contents.
///
/// # Errors
///
/// As for [`decode`].
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_into(input: &[u8], out: &mut Vec<u8>) -> Result<usize> {
    Options::RFC9285.decode_into(input, out)
}

/// Decodes RFC 9285 Base45 into `out`, returning the number of bytes
/// written ([`decoded_len_estimate`] is enough). No allocation.
///
/// ```
/// let mut buf = [0u8; 8];
/// let n = utilify_base45::decode_to_slice(b"QED8WEX0", &mut buf)?;
/// assert_eq!(&buf[..n], b"ietf!");
/// # Ok::<(), utilify_base45::Error>(())
/// ```
///
/// # Errors
///
/// As for [`Options::decode_to_slice`].
pub fn decode_to_slice(input: &[u8], out: &mut [u8]) -> Result<usize> {
    Options::RFC9285.decode_to_slice(input, out)
}
