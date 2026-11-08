//! Tag and length fields: incremental (sans-IO) header decoding shared by
//! the slice parser, the stream readers and the codec; length encoding.

use super::options::BerOptions;
use super::tag::{Tag, is_reserved_universal};
use crate::error::{Error, ErrorKind, Field};
use core::ops::Deref;

/// Largest number of bytes after a long-form first length byte: 126
/// (`FE`), the most X.690 §8.1.3.5 allows (`FF` is reserved). The upper
/// bound of [`BerOptions::max_length_bytes`] and of
/// [`FixedOptions::length_size`](crate::fixed::FixedOptions::length_size)
/// with [`LengthEncoding::Ber`](crate::fixed::LengthEncoding::Ber).
///
/// Lengths must still fit in `u64`: beyond 8 subsequent bytes, the extra
/// leading bytes must be zero (a non-minimal form, rejected when minimal
/// lengths are required), otherwise [`ErrorKind::LengthOverflow`].
pub const MAX_LENGTH_BYTES: usize = 126;

/// Largest header a decoder can see: a 4-byte tag, a long-form first
/// length byte and [`MAX_LENGTH_BYTES`] subsequent bytes (131 bytes). The
/// size of the stream readers' header buffer.
#[cfg(feature = "std")]
pub(crate) const MAX_HEADER_LEN: usize = 4 + 1 + MAX_LENGTH_BYTES;

/// Largest header the encoders write: a 4-byte tag and a minimal length
/// field, `88` plus 8 bytes at most (13 bytes).
#[cfg(feature = "std")]
pub(crate) const MAX_ENCODED_HEADER_LEN: usize = 4 + 1 + 8;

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
    let max_k = max_subsequent_length_bytes(tag, opts);
    match length_step(&buf[p..], max_k, opts.require_minimal_length)
        .map_err(|e| e.shift(p as u64))?
    {
        LengthStep::Need(n) => Ok(Step::Need {
            n,
            field: Field::Length,
        }),
        LengthStep::Done(Length::Indefinite, _) => Err(Error::at(ErrorKind::IndefiniteLength, p)),
        LengthStep::Done(Length::Definite(length), used) => Ok(Step::Done(Header {
            tag,
            tag_len,
            header_len: p + used,
            length,
        })),
    }
}

/// A decoded BER length field (ITU-T X.690 §8.1.3).
///
/// Returned by [`decode_length`]. The indefinite form is reported rather
/// than rejected so that callers decide what to do with it; the TLV
/// parsers in this crate reject it ([`ErrorKind::IndefiniteLength`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Length {
    /// A definite length (X.690 §8.1.3.4 short form or §8.1.3.5 long
    /// form): the number of value bytes.
    Definite(u64),
    /// The indefinite form, the single byte `80` (X.690 §8.1.3.6): the
    /// value is ended by an end-of-contents marker `00 00`.
    Indefinite,
}

impl Length {
    /// The definite length, or `None` for [`Length::Indefinite`].
    #[must_use]
    pub const fn definite(self) -> Option<u64> {
        match self {
            Length::Definite(n) => Some(n),
            Length::Indefinite => None,
        }
    }

    /// The encoding of this length: the minimal definite form (as
    /// [`encode_length`]), or `80` for the indefinite form.
    ///
    /// ```
    /// use utilify_tlv::ber::Length;
    ///
    /// assert_eq!(&*Length::Definite(0x1234).to_bytes(), [0x82, 0x12, 0x34]);
    /// assert_eq!(&*Length::Indefinite.to_bytes(), [0x80]);
    /// ```
    #[must_use]
    pub const fn to_bytes(self) -> LengthBytes {
        match self {
            Length::Definite(n) => encode_length_u64(n),
            Length::Indefinite => {
                let mut bytes = [0u8; 9];
                bytes[0] = 0x80;
                LengthBytes { bytes, len: 1 }
            }
        }
    }
}

/// Progress of length decoding over the bytes seen so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LengthStep {
    /// At least `n` more bytes are needed.
    Need(usize),
    /// The length, and the number of bytes in the length field.
    Done(Length, usize),
}

/// Decodes the BER length field at the start of `buf` (X.690 §8.1.3),
/// allowing at most `max_k` bytes after a long-form first byte. Error
/// offsets point at the first length byte (offset 0). Never reads past the
/// length field.
pub(crate) fn length_step(
    buf: &[u8],
    max_k: usize,
    require_minimal: bool,
) -> Result<LengthStep, Error> {
    let Some(&lb) = buf.first() else {
        return Ok(LengthStep::Need(1));
    };
    if lb < 0x80 {
        return Ok(LengthStep::Done(Length::Definite(u64::from(lb)), 1));
    }
    if lb == 0x80 {
        return Ok(LengthStep::Done(Length::Indefinite, 1));
    }
    // X.690 §8.1.3.5 c: `FF` is reserved for future extensions.
    let k = usize::from(lb & 0x7F);
    if lb == 0xFF || k > max_k {
        return Err(Error::at(ErrorKind::InvalidLength { byte: lb }, 0));
    }
    let have = buf.len() - 1;
    if have < k {
        return Ok(LengthStep::Need(k - have));
    }
    let bytes = &buf[1..=k];
    if require_minimal && ((k == 1 && bytes[0] < 0x80) || (k > 1 && bytes[0] == 0)) {
        return Err(Error::at(ErrorKind::NonMinimalLength, 0));
    }
    let mut length = 0u64;
    for &b in bytes {
        if length >> 56 != 0 {
            return Err(Error::at(ErrorKind::LengthOverflow, 0));
        }
        length = (length << 8) | u64::from(b);
    }
    Ok(LengthStep::Done(Length::Definite(length), 1 + k))
}

/// Decodes one BER length field at the start of `input` (ITU-T X.690
/// §8.1.3; ISO/IEC 7816-4 §5.2.2.2), returning it and the number of bytes
/// it occupies. Bytes after the length field are ignored.
///
/// Applies [`BerOptions::max_length_bytes`] (more subsequent bytes is
/// [`ErrorKind::InvalidLength`]) and
/// [`BerOptions::require_minimal_length`]
/// ([`ErrorKind::NonMinimalLength`]). Every other option is ignored:
/// [`BerOptions::emv_length_limits`] depends on the tag, and
/// [`BerOptions::max_value_len`] on what the caller does with the length.
///
/// * `00`..`7F`: [`Length::Definite`], 1 byte (short form, §8.1.3.4).
/// * `81`..`FE`: [`Length::Definite`] from the following big-endian bytes
///   (long form, §8.1.3.5); leading zero bytes are allowed unless minimal
///   lengths are required.
/// * `80`: [`Length::Indefinite`], 1 byte (§8.1.3.6). Not an error here:
///   the caller decides (ISO/IEC 7816-4 and EMV do not use it, and DER
///   forbids it).
/// * `FF` (reserved, §8.1.3.5 c): [`ErrorKind::InvalidLength`].
/// * Input ending inside the field: [`ErrorKind::UnexpectedEnd`] with
///   [`Field::Length`], at the offset of the missing byte.
///
/// Error offsets are relative to the start of `input`.
///
/// ```
/// use utilify_tlv::ber::{decode_length, BerOptions, Length};
/// use utilify_tlv::ErrorKind;
///
/// let opts = BerOptions::STRICT;
/// assert_eq!(decode_length(&[0x26, 0xAA], &opts)?, (Length::Definite(38), 1));
/// assert_eq!(decode_length(&[0x81, 0xC9], &opts)?, (Length::Definite(201), 2));
/// assert_eq!(decode_length(&[0x80], &opts)?, (Length::Indefinite, 1));
/// let err = decode_length(&[0xFF], &opts).unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::InvalidLength { byte: 0xFF });
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
pub fn decode_length(input: &[u8], opts: &BerOptions) -> Result<(Length, usize), Error> {
    opts.validate()?;
    match length_step(input, opts.max_length_bytes, opts.require_minimal_length)? {
        LengthStep::Done(length, used) => Ok((length, used)),
        LengthStep::Need(_) => Err(Error::at(
            ErrorKind::UnexpectedEnd {
                field: Field::Length,
            },
            input.len(),
        )),
    }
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
    encode_length_u64(len as u64)
}

/// [`encode_length`] for a `u64`.
pub(crate) const fn encode_length_u64(len: u64) -> LengthBytes {
    let mut bytes = [0u8; 9];
    if len < 0x80 {
        bytes[0] = len as u8;
        return LengthBytes { bytes, len: 1 };
    }
    let be = len.to_be_bytes();
    let n = 8 - len.leading_zeros() as usize / 8;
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
