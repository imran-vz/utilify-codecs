//! One-shot encoding and decoding over slices (and `Vec`s with `alloc`).

#[cfg(feature = "alloc")]
use alloc::vec::Vec;

use crate::{Error, ErrorKind, Options, Result, Variant};

/// Largest code byte; a `0xFF` block carries 254 data bytes and no implied
/// zero (Cheshire & Baker 1999, §III.A, Table 1).
pub(crate) const MAX_CODE: u8 = 0xFF;
/// Data bytes carried by a maximum-length (`0xFF`) code block.
pub(crate) const MAX_RUN: usize = 254;

/// Largest possible encoded length for `n` input bytes under `opts`.
///
/// Basic COBS adds at most one byte per 254 input bytes and at least one
/// byte (§III.C, §IV.B): `n + max(1, ceil(n / 254))`. With
/// [`Options::always_append_phantom`] the bound is `n + floor(n / 254) + 1`.
/// COBS/R never exceeds COBS. The delimiter adds one byte. Saturates at
/// `usize::MAX`.
///
/// It is a `const fn`, so it can size arrays:
///
/// ```
/// use utilify_cobs::{Options, max_encoded_len};
/// const OPTS: Options = Options::STANDARD.delimiter(true);
/// let buf = [0u8; max_encoded_len(64, &OPTS)];
/// assert_eq!(buf.len(), 66);
/// assert_eq!(max_encoded_len(0, &Options::STANDARD), 1);
/// assert_eq!(max_encoded_len(254, &Options::STANDARD), 255);
/// assert_eq!(max_encoded_len(254, &Options::PAPER_LISTING), 256);
/// assert_eq!(max_encoded_len(255, &Options::STANDARD.delimiter(true)), 258);
/// ```
#[must_use]
pub const fn max_encoded_len(n: usize, opts: &Options) -> usize {
    let overhead = if opts.always_append_phantom {
        n / MAX_RUN + 1
    } else if n == 0 {
        1
    } else {
        n.div_ceil(MAX_RUN)
    };
    n.saturating_add(overhead)
        .saturating_add(opts.delimiter as usize)
}

/// Worst-case COBS overhead in bytes for `n` input bytes under
/// [`Options::STANDARD`]: `max(1, ceil(n / 254))`.
///
/// ```
/// assert_eq!(utilify_cobs::max_overhead(1000), 4);
/// ```
#[must_use]
pub const fn max_overhead(n: usize) -> usize {
    if n == 0 { 1 } else { n.div_ceil(MAX_RUN) }
}

/// Largest possible decoded length for `m` encoded bytes (no delimiter).
/// Basic COBS output is always shorter than its input; COBS/R can be as long.
#[must_use]
pub const fn max_decoded_len(m: usize) -> usize {
    m
}

/// Walk the code blocks of `input`, calling `emit` with each piece of output
/// in order. Linear time; no allocation.
fn encode_pieces(input: &[u8], opts: &Options, mut emit: impl FnMut(&[u8])) {
    let mut rest = input;
    loop {
        let window = &rest[..rest.len().min(MAX_RUN)];
        if let Some(i) = window.iter().position(|&b| b == 0) {
            // (i) non-zero bytes followed by a zero: code i+1, zero implied.
            emit(&[(i + 1) as u8]);
            emit(&window[..i]);
            rest = &rest[i + 1..];
            continue;
        }
        if window.len() == MAX_RUN {
            rest = &rest[MAX_RUN..];
            if rest.is_empty() && !opts.always_append_phantom {
                // §III.B optimization: the packet ends with a 0xFF block, so
                // the phantom zero need not be encoded.
                final_block(MAX_CODE, window, opts, &mut emit);
                break;
            }
            emit(&[MAX_CODE]);
            emit(window);
            continue;
        }
        // Final block: the remaining bytes plus the phantom zero.
        final_block((window.len() + 1) as u8, window, opts, &mut emit);
        break;
    }
    if opts.delimiter {
        emit(&[0]);
    }
}

fn final_block(code: u8, data: &[u8], opts: &Options, emit: &mut impl FnMut(&[u8])) {
    if opts.variant == Variant::CobsR {
        if let Some((&last, head)) = data.split_last() {
            if last >= code {
                emit(&[last]);
                emit(head);
                return;
            }
        }
    }
    emit(&[code]);
    emit(data);
}

/// Encode with [`Options::STANDARD`].
///
/// ```
/// assert_eq!(utilify_cobs::encode(b"\x11\x22\x00\x33"), b"\x03\x11\x22\x02\x33");
/// assert_eq!(utilify_cobs::encode(b""), b"\x01");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(input: &[u8]) -> Vec<u8> {
    encode_with(input, &Options::STANDARD)
}

/// Encode with the given options.
///
/// ```
/// use utilify_cobs::{Options, encode_with};
/// assert_eq!(encode_with(b"\x11\x00", &Options::STANDARD.delimiter(true)), b"\x02\x11\x01\x00");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode_with(input: &[u8], opts: &Options) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(input, &mut out, opts);
    out
}

/// Encode, appending to `out`. Returns the number of bytes appended.
///
/// ```
/// use utilify_cobs::{Options, encode_into};
/// let mut out = b"hdr".to_vec();
/// assert_eq!(encode_into(b"\x00", &mut out, &Options::STANDARD), 2);
/// assert_eq!(out, b"hdr\x01\x01");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_into(input: &[u8], out: &mut Vec<u8>, opts: &Options) -> usize {
    let start = out.len();
    out.reserve(max_encoded_len(input.len(), opts));
    encode_pieces(input, opts, |piece| out.extend_from_slice(piece));
    out.len() - start
}

/// Exact encoded length of `input` under `opts`.
#[must_use]
pub fn encoded_len(input: &[u8], opts: &Options) -> usize {
    let mut n = 0usize;
    encode_pieces(input, opts, |piece| n += piece.len());
    n
}

/// Encode into the start of `out`, returning the number of bytes written.
/// A buffer of [`max_encoded_len`] bytes is always large enough. Works
/// without `std` or `alloc`.
///
/// ```
/// use utilify_cobs::{Options, encode_to_slice};
/// let mut buf = [0u8; 8];
/// let n = encode_to_slice(b"abc", &mut buf, &Options::STANDARD).unwrap();
/// assert_eq!(&buf[..n], b"\x04abc");
/// ```
///
/// # Errors
///
/// [`ErrorKind::OutputTooSmall`] if `out` is shorter than the encoding;
/// nothing is written then.
pub fn encode_to_slice(input: &[u8], out: &mut [u8], opts: &Options) -> Result<usize> {
    if out.len() < max_encoded_len(input.len(), opts) {
        let required = encoded_len(input, opts);
        if out.len() < required {
            return Err(Error::new(
                ErrorKind::OutputTooSmall {
                    required,
                    capacity: out.len(),
                },
                None,
            ));
        }
    }
    let mut at = 0usize;
    encode_pieces(input, opts, |piece| {
        // Length was checked above; `get_mut` keeps this panic-free anyway.
        if let Some(dst) = out.get_mut(at..at + piece.len()) {
            dst.copy_from_slice(piece);
        }
        at += piece.len();
    });
    Ok(at)
}

/// The encoded data of `input` without its delimiter, after checking the
/// delimiter, the absence of zero bytes and emptiness.
fn checked_payload<'a>(input: &'a [u8], opts: &Options) -> Result<&'a [u8]> {
    let payload = if opts.delimiter {
        match input.split_last() {
            Some((0, payload)) => payload,
            _ => return Err(Error::at(ErrorKind::MissingDelimiter, input.len())),
        }
    } else {
        input
    };
    if let Some(position) = payload.iter().position(|&b| b == 0) {
        return Err(Error::at(ErrorKind::ZeroByte, position));
    }
    if payload.is_empty() && !opts.lenient {
        return Err(Error::at(ErrorKind::Empty, 0));
    }
    Ok(payload)
}

/// Validate `input` and call `emit` with each piece of decoded output.
fn decode_pieces(input: &[u8], opts: &Options, mut emit: impl FnMut(&[u8])) -> Result<()> {
    let payload = checked_payload(input, opts)?;
    let len = payload.len();
    let mut pos = 0usize;
    while pos < len {
        let code = payload[pos];
        let wanted = code as usize - 1;
        let available = len - pos - 1;
        let data = &payload[pos + 1..];
        if wanted > available {
            if opts.variant == Variant::CobsR {
                // COBS/R: the final code byte is really the final data byte.
                emit(data);
                emit(&[code]);
                return Ok(());
            }
            if opts.lenient {
                emit(data);
                return Ok(());
            }
            return Err(Error::at(ErrorKind::Truncated { code, available }, pos));
        }
        emit(&data[..wanted]);
        pos += 1 + wanted;
        // Every block but 0xFF ends in an implied zero; the last block's is
        // the phantom zero and is dropped (§III.B).
        if code != MAX_CODE && pos < len {
            emit(&[0]);
        }
    }
    Ok(())
}

/// Decode with [`Options::STANDARD`].
///
/// ```
/// use utilify_cobs::{decode, ErrorKind};
/// assert_eq!(decode(b"\x03\x11\x22\x02\x33").unwrap(), b"\x11\x22\x00\x33");
/// let err = decode(b"\x03\x11\x00").unwrap_err();
/// assert_eq!((err.kind(), err.position()), (ErrorKind::ZeroByte, Some(2)));
/// assert!(matches!(decode(b"\x05\x11").unwrap_err().kind(), ErrorKind::Truncated { .. }));
/// ```
///
/// # Errors
///
/// [`ErrorKind::Empty`], [`ErrorKind::ZeroByte`] or [`ErrorKind::Truncated`]
/// for invalid input.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode(input: &[u8]) -> Result<Vec<u8>> {
    decode_with(input, &Options::STANDARD)
}

/// Decode with the given options.
///
/// # Errors
///
/// As [`decode`], plus [`ErrorKind::MissingDelimiter`] when
/// [`Options::delimiter`] is on and the input does not end with `0x00`.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_with(input: &[u8], opts: &Options) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decode_into(input, &mut out, opts)?;
    Ok(out)
}

/// Decode, appending to `out`. Returns the number of bytes appended. The
/// input is validated before `out` is touched, so on error `out` (length and
/// capacity) is unchanged, and the reservation is exactly the decoded size.
///
/// # Errors
///
/// As [`decode_with`].
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_into(input: &[u8], out: &mut Vec<u8>, opts: &Options) -> Result<usize> {
    // Validate first and reserve exactly what the valid input decodes to:
    // invalid input never makes `out` allocate (LIBRARY_STANDARD §3).
    let n = decoded_len(input, opts)?;
    out.reserve(n);
    decode_pieces(input, opts, |piece| out.extend_from_slice(piece))?;
    Ok(n)
}

/// Exact decoded length of `input` under `opts`, validating it fully.
///
/// # Errors
///
/// [`ErrorKind::Empty`], [`ErrorKind::ZeroByte`] or [`ErrorKind::Truncated`]
/// for invalid input, and [`ErrorKind::MissingDelimiter`] when
/// [`Options::delimiter`] is on and the input does not end with `0x00`.
pub fn decoded_len(input: &[u8], opts: &Options) -> Result<usize> {
    let mut n = 0usize;
    decode_pieces(input, opts, |piece| n += piece.len())?;
    Ok(n)
}

/// Decode into the start of `out`, returning the number of bytes written.
/// A buffer of `input.len()` bytes is always large enough. Works without
/// `std` or `alloc`. On error the contents of `out` are unspecified.
///
/// ```
/// use utilify_cobs::{Options, decode_to_slice};
/// let mut buf = [0u8; 8];
/// let n = decode_to_slice(b"\x04abc\x00", &mut buf, &Options::STANDARD.delimiter(true)).unwrap();
/// assert_eq!(&buf[..n], b"abc");
/// ```
///
/// # Errors
///
/// [`ErrorKind::Empty`], [`ErrorKind::ZeroByte`] or [`ErrorKind::Truncated`]
/// for invalid input, and [`ErrorKind::MissingDelimiter`] when
/// [`Options::delimiter`] is on and the input does not end with `0x00`.
/// Input errors are reported first, then [`ErrorKind::OutputTooSmall`].
pub fn decode_to_slice(input: &[u8], out: &mut [u8], opts: &Options) -> Result<usize> {
    if out.len() < max_decoded_len(input.len()) {
        let required = decoded_len(input, opts)?;
        if out.len() < required {
            return Err(Error::new(
                ErrorKind::OutputTooSmall {
                    required,
                    capacity: out.len(),
                },
                None,
            ));
        }
    }
    let mut at = 0usize;
    decode_pieces(input, opts, |piece| {
        if let Some(dst) = out.get_mut(at..at + piece.len()) {
            dst.copy_from_slice(piece);
        }
        at += piece.len();
    })?;
    Ok(at)
}

/// Decode `buf` in place: the decoded bytes are written to the start of
/// `buf` and their count is returned. Decoded output never outruns the
/// encoded input, so no extra space is needed. Works without `std` or
/// `alloc`. The input is validated before anything is written, so on error
/// `buf` is unchanged.
///
/// ```
/// use utilify_cobs::{Options, decode_in_place};
/// let mut frame = *b"\x03\x11\x22\x02\x33";
/// let n = decode_in_place(&mut frame, &Options::STANDARD).unwrap();
/// assert_eq!(&frame[..n], b"\x11\x22\x00\x33");
/// ```
///
/// # Errors
///
/// [`ErrorKind::Empty`], [`ErrorKind::ZeroByte`] or [`ErrorKind::Truncated`]
/// for invalid input, and [`ErrorKind::MissingDelimiter`] when
/// [`Options::delimiter`] is on and the input does not end with `0x00`.
pub fn decode_in_place(buf: &mut [u8], opts: &Options) -> Result<usize> {
    // Validate without writing; the copying pass below cannot fail.
    decode_pieces(buf, opts, |_| {})?;
    let len = buf.len() - usize::from(opts.delimiter);
    let mut pos = 0usize;
    let mut out = 0usize;
    // Invariant: out <= pos, because a block of `c` encoded bytes decodes to
    // at most `c` bytes; so the copies below only move data towards the
    // front and never overwrite a code byte that is still to be read.
    while pos < len {
        let code = buf[pos];
        let wanted = code as usize - 1;
        let available = len - pos - 1;
        if wanted > available {
            buf.copy_within(pos + 1..len, out);
            out += available;
            if opts.variant == Variant::CobsR {
                buf[out] = code;
                out += 1;
            }
            return Ok(out);
        }
        buf.copy_within(pos + 1..pos + 1 + wanted, out);
        out += wanted;
        pos += 1 + wanted;
        if code != MAX_CODE && pos < len {
            buf[out] = 0;
            out += 1;
        }
    }
    Ok(out)
}

/// Encode into a [`bytes::BufMut`]. Returns the number of bytes written.
///
/// ```
/// use bytes::BytesMut;
/// use utilify_cobs::{Options, encode_to_buf};
/// let mut dst = BytesMut::new();
/// encode_to_buf(b"\x11\x00", &mut dst, &Options::STANDARD.delimiter(true)).unwrap();
/// assert_eq!(&dst[..], b"\x02\x11\x01\x00");
/// ```
///
/// # Errors
///
/// [`ErrorKind::OutputTooSmall`] if `dst.remaining_mut()` is smaller than the
/// encoding (for example a fixed `&mut [u8]`); nothing is written then.
#[cfg(feature = "bytes")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytes")))]
pub fn encode_to_buf<B: bytes::BufMut + ?Sized>(
    input: &[u8],
    dst: &mut B,
    opts: &Options,
) -> Result<usize> {
    let required = if dst.remaining_mut() >= max_encoded_len(input.len(), opts) {
        None
    } else {
        Some(encoded_len(input, opts))
    };
    if let Some(required) = required {
        if dst.remaining_mut() < required {
            return Err(Error::new(
                ErrorKind::OutputTooSmall {
                    required,
                    capacity: dst.remaining_mut(),
                },
                None,
            ));
        }
    }
    let mut n = 0usize;
    encode_pieces(input, opts, |piece| {
        dst.put_slice(piece);
        n += piece.len();
    });
    Ok(n)
}

/// Decode into a [`bytes::BufMut`]. Returns the number of bytes written.
/// The input is validated first, so on error nothing is written.
///
/// ```
/// use bytes::BytesMut;
/// use utilify_cobs::{Options, decode_to_buf};
/// let mut dst = BytesMut::new();
/// decode_to_buf(b"\x02\x11\x01", &mut dst, &Options::STANDARD).unwrap();
/// assert_eq!(&dst[..], b"\x11\x00");
/// ```
///
/// # Errors
///
/// As [`decode_with`], then [`ErrorKind::OutputTooSmall`] if
/// `dst.remaining_mut()` is too small.
#[cfg(feature = "bytes")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytes")))]
pub fn decode_to_buf<B: bytes::BufMut + ?Sized>(
    input: &[u8],
    dst: &mut B,
    opts: &Options,
) -> Result<usize> {
    let required = decoded_len(input, opts)?;
    if dst.remaining_mut() < required {
        return Err(Error::new(
            ErrorKind::OutputTooSmall {
                required,
                capacity: dst.remaining_mut(),
            },
            None,
        ));
    }
    decode_pieces(input, opts, |piece| dst.put_slice(piece))?;
    Ok(required)
}
