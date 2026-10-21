#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod alphabet;
#[cfg(feature = "check")]
mod check;
#[cfg(feature = "alloc")]
mod convert;
#[cfg(feature = "alloc")]
mod display;
mod error;
mod inplace;
#[cfg(feature = "std")]
mod io;
mod limits;
mod lookup;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

pub use alphabet::Alphabet;
#[cfg(feature = "check")]
#[cfg_attr(docsrs, doc(cfg(feature = "check")))]
pub use check::CHECKSUM_LEN;
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use display::Base58Display;
pub use error::{
    AlphabetError, AlphabetErrorKind, DecodeError, DecodeErrorKind, EncodeError, EncodeErrorKind,
    Result,
};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::{IoError, IoErrorKind};
pub use limits::Limits;

/// The Bitcoin alphabet as a `'static` value for the shortcuts below.
static BITCOIN: Alphabet = Alphabet::BITCOIN;

/// Encodes `bytes` with the Bitcoin alphabet (draft-msporny-base58-03 §3).
///
/// ```
/// assert_eq!(utilify_base58::encode(b"Hello World!"), "2NEpo7TZRRrLZSi2U");
/// assert_eq!(utilify_base58::encode(&[0, 0, 0x28, 0x7f, 0xb4, 0xcd]), "11233QC4");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    BITCOIN.encode(bytes)
}

/// Appends the Bitcoin-alphabet encoding of `bytes` to `out`; see
/// [`Alphabet::encode_into`].
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_into(bytes: &[u8], out: &mut String) -> usize {
    BITCOIN.encode_into(bytes, out)
}

/// Encodes `bytes` with the Bitcoin alphabet into the caller's buffer `out`;
/// see [`Alphabet::encode_to_slice`] (allocation-free up to 256 bytes, or
/// without `alloc`).
pub fn encode_to_slice(bytes: &[u8], out: &mut [u8]) -> Result<usize, EncodeError> {
    BITCOIN.encode_to_slice(bytes, out)
}

/// A [`Display`](core::fmt::Display) wrapper for the Bitcoin-alphabet
/// encoding of `bytes`; see [`Alphabet::display`].
///
/// ```
/// assert_eq!(utilify_base58::display(&[0, 1]).to_string(), "12");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn display(bytes: &[u8]) -> Base58Display<'_> {
    BITCOIN.display(bytes)
}

/// Decodes Bitcoin-alphabet Base58 strictly (draft-msporny-base58-03 §4).
///
/// ```
/// use utilify_base58::{decode, DecodeErrorKind};
///
/// assert_eq!(decode("11233QC4")?, [0, 0, 0x28, 0x7f, 0xb4, 0xcd]);
/// let err = decode("2NEpo0").unwrap_err();
/// assert_eq!(err.kind(), DecodeErrorKind::InvalidCharacter { character: '0' });
/// assert_eq!((err.index(), err.byte_offset()), (Some(5), Some(5)));
/// # Ok::<(), utilify_base58::DecodeError>(())
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    BITCOIN.decode(input)
}

/// Appends the decoding of Bitcoin-alphabet `input` to `out`; see
/// [`Alphabet::decode_into`].
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_into(input: impl AsRef<[u8]>, out: &mut Vec<u8>) -> Result<usize> {
    BITCOIN.decode_into(input, out)
}

/// Decodes Bitcoin-alphabet `input` into the caller's buffer `out`; see
/// [`Alphabet::decode_to_slice`] (allocation-free up to 256 bytes, or
/// without `alloc`).
pub fn decode_to_slice(input: impl AsRef<[u8]>, out: &mut [u8]) -> Result<usize> {
    BITCOIN.decode_to_slice(input, out)
}

/// Base58Check-encodes `payload` with the Bitcoin alphabet; see
/// [`Alphabet::encode_check`].
///
/// ```
/// // The address of the Bitcoin genesis block's coinbase output:
/// // version 0x00 followed by a 20-byte public-key hash.
/// let mut payload = vec![0x00];
/// payload.extend([
///     0x62, 0xe9, 0x07, 0xb1, 0x5c, 0xbf, 0x27, 0xd5, 0x42, 0x53,
///     0x99, 0xeb, 0xf6, 0xf0, 0xfb, 0x50, 0xeb, 0xb8, 0x8f, 0x18,
/// ]);
/// assert_eq!(utilify_base58::encode_check(&payload), "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa");
/// ```
#[cfg(all(feature = "check", feature = "alloc"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "check", feature = "alloc"))))]
#[must_use]
pub fn encode_check(payload: &[u8]) -> String {
    BITCOIN.encode_check(payload)
}

/// Decodes Bitcoin-alphabet Base58Check text and verifies its checksum; see
/// [`Alphabet::decode_check`].
#[cfg(all(feature = "check", feature = "alloc"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "check", feature = "alloc"))))]
pub fn decode_check(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    BITCOIN.decode_check(input)
}
