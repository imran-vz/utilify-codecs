#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "std")]
mod buffer;
#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
mod encode;
mod error;
#[cfg(feature = "std")]
mod io;
mod options;
#[cfg(feature = "alloc")]
mod q;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use decode::Decoder;
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use encode::Encoder;
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::{DecoderReader, EncoderWriter};
pub use options::{DecodeOptions, EncodeOptions, LineEnding, Mode, QPlacement, Strictness};
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use q::{decode_q, decode_q_into, encode_q, encode_q_into, encode_q_with};

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

/// Encodes `input` as Quoted-Printable with [`EncodeOptions::RFC2045`]
/// (text mode, 76-character lines, CRLF line breaks).
///
/// ```
/// let encoded = utilify_quoted_printable::encode(b"caf\xE9 = 3\r\n");
/// assert_eq!(encoded, "caf=E9 =3D 3\r\n");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(input: &[u8]) -> String {
    encode_with(input, &EncodeOptions::RFC2045)
}

/// Encodes `input` as Quoted-Printable with the given options.
///
/// Encoding never fails: every octet sequence has a Quoted-Printable form.
///
/// ```
/// use utilify_quoted_printable::{encode_with, EncodeOptions, Mode};
///
/// let binary = EncodeOptions::RFC2045.mode(Mode::Binary);
/// assert_eq!(encode_with(b"a\r\nb", &binary), "a=0D=0Ab");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode_with(input: &[u8], options: &EncodeOptions) -> String {
    let mut out = String::new();
    encode_into(input, options, &mut out);
    out
}

/// Encodes `input` as Quoted-Printable, appending to `out`.
///
/// ```
/// use utilify_quoted_printable::{encode_into, EncodeOptions};
///
/// let mut out = String::from("Content-Transfer-Encoding: quoted-printable\r\n\r\n");
/// encode_into(b"caf\xE9", &EncodeOptions::RFC2045, &mut out);
/// assert!(out.ends_with("\r\n\r\ncaf=E9"));
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_into(input: &[u8], options: &EncodeOptions, out: &mut String) {
    let mut encoder = Encoder::new(*options);
    encoder.encode_chunk(input, out);
    encoder.finish(out);
}

/// Encodes `input` as Quoted-Printable into a [`core::fmt::Write`] (a
/// `String`, a `Formatter`, …), in bounded memory.
///
/// ```
/// use std::fmt::Write;
/// use utilify_quoted_printable::{encode_to_fmt, EncodeOptions};
///
/// let mut out = String::new();
/// write!(out, "body: ").unwrap();
/// encode_to_fmt(b"caf\xE9", &EncodeOptions::RFC2045, &mut out).unwrap();
/// assert_eq!(out, "body: caf=E9");
/// ```
///
/// # Errors
///
/// Errors from `out`.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_to_fmt<W: core::fmt::Write + ?Sized>(
    input: &[u8],
    options: &EncodeOptions,
    out: &mut W,
) -> core::fmt::Result {
    let mut encoder = Encoder::new(*options);
    let mut buffer = String::new();
    for chunk in input.chunks(1024) {
        encoder.encode_chunk(chunk, &mut buffer);
        out.write_str(&buffer)?;
        buffer.clear();
    }
    encoder.finish(&mut buffer);
    out.write_str(&buffer)
}

/// Decodes Quoted-Printable `input` with [`DecodeOptions::STRICT`].
///
/// ```
/// let decoded = utilify_quoted_printable::decode(b"caf=E9 =3D=\r\n 3").unwrap();
/// assert_eq!(decoded, b"caf\xE9 = 3");
/// assert!(utilify_quoted_printable::decode(b"=zz").is_err());
/// ```
///
/// # Errors
///
/// Returns an [`Error`] when the input is not valid Quoted-Printable
/// according to RFC 2045 §6.7.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode(input: &[u8]) -> Result<Vec<u8>> {
    decode_with(input, &DecodeOptions::STRICT)
}

/// Decodes Quoted-Printable `input` with the given options.
///
/// ```
/// use utilify_quoted_printable::{decode_with, DecodeOptions};
///
/// let decoded = decode_with(b"a=zz=3d", &DecodeOptions::LENIENT).unwrap();
/// assert_eq!(decoded, b"a=zz=");
/// ```
///
/// # Errors
///
/// [`Strictness::Strict`] decoding returns errors when the input is not
/// valid according to RFC 2045 §6.7; [`Strictness::Lenient`] decoding only
/// fails on the white-space resource limit ([`Error::WhitespaceLimit`]).
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_with(input: &[u8], options: &DecodeOptions) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decode_into(input, options, &mut out)?;
    Ok(out)
}

/// Decodes Quoted-Printable `input`, appending to `out`. On error, `out` is
/// left unchanged.
///
/// ```
/// use utilify_quoted_printable::{decode_into, DecodeOptions};
///
/// let mut out = b"body: ".to_vec();
/// decode_into(b"caf=E9", &DecodeOptions::STRICT, &mut out).unwrap();
/// assert_eq!(out, b"body: caf\xE9");
/// ```
///
/// # Errors
///
/// As [`decode_with`].
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_into(input: &[u8], options: &DecodeOptions, out: &mut Vec<u8>) -> Result<()> {
    let len = out.len();
    let mut decoder = Decoder::new(*options);
    let result = decoder
        .decode_chunk_partial(input, out)
        .and_then(|()| decoder.finish_partial(out));
    if result.is_err() {
        out.truncate(len);
    }
    result
}

/// Uppercase hexadecimal digits (RFC 2045 §6.7 rule 1).
#[cfg(feature = "alloc")]
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// Appends `=XX` for `byte` to `out`.
#[cfg(feature = "alloc")]
fn push_escape(out: &mut String, byte: u8) {
    out.push('=');
    out.push(char::from(HEX_UPPER[usize::from(byte >> 4)]));
    out.push(char::from(HEX_UPPER[usize::from(byte & 0x0F)]));
}

/// Value of a hex digit; `upper_only` rejects `a`-`f`.
#[cfg(feature = "alloc")]
const fn hex_value(byte: u8, upper_only: bool) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        b'a'..=b'f' if !upper_only => Some(byte - b'a' + 10),
        _ => None,
    }
}
