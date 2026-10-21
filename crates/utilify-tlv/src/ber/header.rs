//! Tag and length fields: incremental (sans-IO) header decoding shared by
//! the slice parser, the stream readers and the codec; length encoding.

use super::options::BerOptions;
use super::tag::{Tag, is_reserved_universal};
use crate::error::{Error, ErrorKind, Field};
use core::ops::Deref;

/// Largest header: a 4-byte tag and a length of `88` plus 8 bytes.
#[cfg(feature = "std")]
pub(crate) const MAX_HEADER_LEN: usize = 4 + 1 + 8;

/// A decoded tag and length field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) tag: Tag,
    /// Bytes in the tag field.
    pub(crate) tag_len: usize,
    /// Bytes in the tag and length fields.
    pub(crate) header_len: usize,
    /// The decoded length.
    pub(crate) length: u64,
}

/// Progress of header decoding over the bytes seen so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// At least `n` more bytes are needed, in `field`.
    Need { n: usize, field: Field },
    /// The header is complete.
    Done(Header),
}

/// Decodes the header at the start of `buf`, which holds every byte seen so
/// far (possibly fewer than a whole header). Error offsets are relative to
/// the start of `buf`. Never reads beyond the header, so `buf` may continue
/// with the value.
///
/// Rules: X.690 §8.1.2 (identifier), §8.1.3 (definite length), ISO/IEC
/// 7816-4 §5.2.2.1 / §5.2.2.2, EMV Book 3 Annex B1 / B2.
pub(crate) fn step(buf: &[u8], opts: &BerOptions) -> Result<Step, Error> {
    let Some(&first) = buf.first() else {
        return Ok(Step::Need {
            n: 1,
            field: Field::Tag,
        });
    };
    if first == 0xFF && !opts.allow_ff_tags {
        return Err(Error::at(ErrorKind::InvalidTagByte { byte: first }, 0));
    }
    let mut raw = u32::from(first);
    let mut tag_len = 1;
    if first & 0x1F != 0x1F {
        if is_reserved_universal(first) {
            return Err(Error::at(ErrorKind::ReservedTag, 0));
        }
    } else {
        loop {
            let Some(&b) = buf.get(tag_len) else {
                return Ok(Step::Need {
                    n: 1,
                    field: Field::Tag,
                });
            };
            if tag_len + 1 > opts.max_tag_len {
                return Err(Error::at(
                    ErrorKind::TagTooLong {
                        max: opts.max_tag_len,
                    },
                    0,
                ));
            }
            // X.690 §8.1.2.4.2 c, EMV Book 3 Annex B1: bits 7-1 of the
            // first subsequent byte are not all zero, whatever the profile.
            if tag_len == 1 && b & 0x7F == 0 {
                return Err(Error::at(ErrorKind::NonMinimalTag, 0));
            }
            raw = (raw << 8) | u32::from(b);
            tag_len += 1;
            if b & 0x80 == 0 {
                break;
            }
        }
    }
    let Some(tag) = Tag::from_raw(raw) else {
        // Unreachable: the loop above only builds well-formed encodings of
        // at most 4 bytes. Reported rather than panicking.
        return Err(Error::at(ErrorKind::NonMinimalTag, 0));
    };
    if opts.require_minimal_tag && !tag.is_minimal() {
        return Err(Error::at(ErrorKind::NonMinimalTag, 0));
    }
    let p = tag_len;
    let Some(&lb) = buf.get(p) else {
        return Ok(Step::Need {
            n: 1,
            field: Field::Length,
        });
    };
    if lb < 0x80 {
        return Ok(Step::Done(Header {
            tag,
            tag_len,
            header_len: p + 1,
            length: u64::from(lb),
        }));
    }
    if lb == 0x80 {
        return Err(Error::at(ErrorKind::IndefiniteLength, p));
    }
    let k = usize::from(lb & 0x7F);
    if k > max_subsequent_length_bytes(tag, opts) {
        return Err(Error::at(ErrorKind::InvalidLength { byte: lb }, p));
    }
    let have = buf.len() - p - 1;
    if have < k {
        return Ok(Step::Need {
            n: k - have,
            field: Field::Length,
        });
    }
    let bytes = &buf[p + 1..p + 1 + k];
    let length = bytes.iter().fold(0u64, |a, &b| (a << 8) | u64::from(b));
    if opts.require_minimal_length && ((k == 1 && length < 0x80) || (k > 1 && bytes[0] == 0)) {
        return Err(Error::at(ErrorKind::NonMinimalLength, p));
    }
    Ok(Step::Done(Header {
        tag,
        tag_len,
        header_len: p + 1 + k,
        length,
    }))
}

/// Largest number of bytes allowed after a long-form first length byte.
pub(crate) const fn max_subsequent_length_bytes(tag: Tag, opts: &BerOptions) -> usize {
    if opts.emv_length_limits {
        let emv = match tag.raw() {
            0x71 | 0x72 | 0x86 => 2,
            _ => 1,
        };
        if emv < opts.max_length_bytes {
            return emv;
        }
    }
    opts.max_length_bytes
}

/// Checks a complete header against the depth and value limits, in this
/// order: depth, length overflow, `max_value_len`. Offsets are relative to
/// the first tag byte. Returns the value length.
pub(crate) fn check(h: &Header, depth: usize, opts: &BerOptions) -> Result<usize, Error> {
    if depth >= opts.max_depth {
        return Err(Error::at(
            ErrorKind::DepthLimit {
                limit: opts.max_depth,
            },
            0,
        ));
    }
    let Ok(len) = usize::try_from(h.length) else {
        return Err(Error::at(ErrorKind::LengthOverflow, h.tag_len));
    };
    if len > opts.max_value_len {
        return Err(Error::at(
            ErrorKind::ValueLimit {
                length: h.length,
                limit: opts.max_value_len,
            },
            0,
        ));
    }
    Ok(len)
}

/// The minimal encoding of a length (X.690 §8.1.3.4, §8.1.3.5), without
/// allocating: 1 byte below 128, otherwise `8n` and `n` big-endian bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LengthBytes {
    bytes: [u8; 9],
    len: u8,
}

impl Deref for LengthBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

impl AsRef<[u8]> for LengthBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

/// The minimal BER encoding of `len` (X.690 §8.1.3.4, §8.1.3.5).
///
/// ```
/// use utilify_tlv::ber::encode_length;
///
/// assert_eq!(&*encode_length(38), [0x26]); // X.690 §8.1.3.4 example
/// assert_eq!(&*encode_length(201), [0x81, 0xC9]); // X.690 §8.1.3.5 example
/// ```
#[must_use]
pub const fn encode_length(len: usize) -> LengthBytes {
    let mut bytes = [0u8; 9];
    if len < 0x80 {
        bytes[0] = len as u8;
        return LengthBytes { bytes, len: 1 };
    }
    let be = (len as u64).to_be_bytes();
    let n = 8 - (len as u64).leading_zeros() as usize / 8;
    bytes[0] = 0x80 | n as u8;
    let mut i = 0;
    while i < n {
        bytes[1 + i] = be[8 - n + i];
        i += 1;
    }
    LengthBytes {
        bytes,
        len: 1 + n as u8,
    }
}

/// Number of bytes [`encode_length`] writes for `len`.
#[cfg(feature = "alloc")]
pub(crate) const fn length_size(len: usize) -> usize {
    if len < 0x80 {
        1
    } else {
        1 + (8 - (len as u64).leading_zeros() as usize / 8)
    }
}

/// Appends the minimal BER encoding of `len` (X.690 §8.1.3.4, §8.1.3.5).
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_length_into(len: usize, out: &mut alloc::vec::Vec<u8>) {
    out.extend_from_slice(&encode_length(len));
}
