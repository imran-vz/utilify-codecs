//! Generic TLV with fixed-size tag and length fields.
//!
//! Many protocols and file formats use "type, length, value" records whose
//! type and length occupy a fixed number of bytes (for example a 1-byte tag
//! and a 2-byte big-endian length). The options cover the real-world
//! variation:
//!
//! * field widths: a tag of 0 to [`MAX_FIELD_SIZE`] bytes (0 for
//!   length-value records with no tag) and a length of 1 to
//!   [`MAX_FIELD_SIZE`] bytes ([`FixedOptions::tag_size`],
//!   [`FixedOptions::length_size`]; with a BER length, up to
//!   [`ber::MAX_LENGTH_BYTES`] subsequent
//!   length bytes);
//! * byte order ([`Endian`]);
//! * a fixed-size length field or a BER length field (ITU-T X.690 §8.1.3
//!   definite form, as in ISO/IEC 7816-4 §5.2.2.2) after the fixed-size
//!   tag ([`LengthEncoding`]);
//! * whether the length counts only the value (the default; IEEE 802.11
//!   elements, most proprietary formats) or the whole record
//!   ([`FixedOptions::length_includes_header`]; RFC 2865 §5 RADIUS
//!   attributes, RFC 1661 §6 PPP configuration options).
//!
//! ```
//! use utilify_tlv::fixed::{self, Endian, FixedOptions, LengthEncoding};
//!
//! let opts = FixedOptions::new(1, 2).endian(Endian::Big);
//! let mut records = fixed::iter(&[0x01, 0x00, 0x02, b'h', b'i'], &opts);
//! let first = records.next().unwrap()?;
//! assert_eq!((first.tag(), first.value()), (1, &b"hi"[..]));
//! assert!(records.next().is_none());
//!
//! // RADIUS (RFC 2865 §5): User-Name attribute, length counts the header.
//! let radius = FixedOptions::new(1, 1).length_includes_header(true);
//! let attr = fixed::iter(&[0x01, 0x05, b'b', b'o', b'b'], &radius).next().unwrap()?;
//! assert_eq!(attr.value(), b"bob");
//!
//! // A 2-byte tag followed by a BER length (`81 xx` long form here).
//! let mixed = FixedOptions::new(2, 4).length_encoding(LengthEncoding::Ber);
//! let mut input = vec![0x01, 0x02, 0x81, 0x80];
//! input.extend_from_slice(&[0xAA; 0x80]);
//! let rec = fixed::iter(&input, &mixed).next().unwrap()?;
//! assert_eq!((rec.tag(), rec.header_len(), rec.length()), (0x0102, 4, 0x80));
//!
//! // Length-value records: no tag field.
//! let lv = FixedOptions::new(0, 1);
//! let values: Vec<_> = fixed::iter(&[2, b'h', b'i', 0], &lv)
//!     .map(|r| r.map(|r| r.value()))
//!     .collect::<Result<_, _>>()?;
//! assert_eq!(values, [&b"hi"[..], &b""[..]]);
//! # Ok::<(), utilify_tlv::Error>(())
//! ```
//!
//! # Field widths
//!
//! Tags are exposed as `u64` and lengths as `u64`/`usize`, but fields may be
//! wider than 8 bytes (up to [`MAX_FIELD_SIZE`]): a value is accepted when
//! its extra most-significant bytes (the first bytes in big endian, the
//! last in little endian) are zero. Otherwise decoding fails with
//! [`ErrorKind::TagOverflow`] or [`ErrorKind::LengthOverflow`], and the
//! encoders write the extra bytes as zeros. A length that fits in `u64` but
//! not in `usize` (or over [`FixedOptions::max_value_len`]) is
//! [`ErrorKind::ValueLimit`], as for narrower fields.

use crate::ber::{self, DEFAULT_MAX_VALUE_LEN, Length, LengthStep};
use crate::error::{Error, ErrorKind, Field};
use core::fmt;
use core::iter::FusedIterator;
use core::ops::Deref;

#[cfg(feature = "alloc")]
use alloc::vec::Vec;

/// Byte order of multi-byte tag and length fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Endian {
    /// Most significant byte first (network order).
    #[default]
    Big,
    /// Least significant byte first.
    Little,
}

/// Largest [`FixedOptions::tag_size`] and fixed-size
/// [`FixedOptions::length_size`]: 32 bytes (256 bits). Wider fields would
/// only add zero bytes to a `u64` tag or length. With
/// [`LengthEncoding::Ber`], `length_size` may go up to
/// [`ber::MAX_LENGTH_BYTES`] (126), the X.690
/// limit on subsequent length bytes.
pub const MAX_FIELD_SIZE: usize = 32;

/// How the length field after the tag is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum LengthEncoding {
    /// An unsigned integer of [`FixedOptions::length_size`] bytes in the
    /// configured byte order.
    #[default]
    Fixed,
    /// A BER length field, definite form (ITU-T X.690 §8.1.3.4, §8.1.3.5;
    /// ISO/IEC 7816-4 §5.2.2.2): `00`..`7F` is the length itself, `81`..
    /// announce that many big-endian bytes, at most
    /// [`FixedOptions::length_size`] of them (4 allows `81` to `84`; up to
    /// [`ber::MAX_LENGTH_BYTES`], `FE`, the
    /// X.690 §8.1.3.5 limit). Values must fit in `u64`: extra leading bytes
    /// must be zero, otherwise [`ErrorKind::LengthOverflow`]. The
    /// byte order option does not apply to it. The indefinite form `80` is
    /// [`ErrorKind::IndefiniteLength`] and `FF` (reserved) or a longer
    /// field is [`ErrorKind::InvalidLength`]; non-minimal long forms are
    /// accepted unless [`FixedOptions::require_minimal_length`] is set.
    /// Encoders write the minimal form. Cannot be combined with
    /// [`FixedOptions::length_includes_header`].
    Ber,
}

/// Options for fixed-size TLV.
///
/// The default is a 1-byte tag and a 1-byte length counting the value
/// only, big endian, values of at most 16 MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FixedOptions {
    /// Size of the tag field in bytes, 0 to [`MAX_FIELD_SIZE`]. With 0 the
    /// records are length-value pairs: there is no tag field and every
    /// record has tag 0 (encoders reject any other tag).
    pub tag_size: usize,
    /// Size of the length field in bytes, 1 to [`MAX_FIELD_SIZE`]. With
    /// [`LengthEncoding::Ber`], the largest number of bytes after a
    /// long-form first length byte instead, 1 to
    /// [`ber::MAX_LENGTH_BYTES`] (the length
    /// field then has 1 to `1 + length_size` bytes).
    pub length_size: usize,
    /// Encoding of the length field.
    pub length_encoding: LengthEncoding,
    /// With [`LengthEncoding::Ber`], reject long-form lengths that could
    /// have been shorter (`81 05`, `82 00 80`), as DER does (X.690
    /// §10.1). Ignored for fixed-size length fields.
    pub require_minimal_length: bool,
    /// Byte order of the tag and length fields.
    pub endian: Endian,
    /// The length field counts the tag and length fields as well as the
    /// value (RFC 2865 §5, RFC 1661 §6), instead of the value only.
    pub length_includes_header: bool,
    /// Largest value length accepted, in every entry point. Bounds the
    /// memory a stream reader or codec buffers for one record.
    pub max_value_len: usize,
}

impl Default for FixedOptions {
    /// One-byte tag, one-byte length, big endian.
    fn default() -> Self {
        FixedOptions::new(1, 1)
    }
}

impl FixedOptions {
    /// Options with the given field sizes, big endian, length of the value
    /// only.
    #[must_use]
    pub const fn new(tag_size: usize, length_size: usize) -> Self {
        FixedOptions {
            tag_size,
            length_size,
            length_encoding: LengthEncoding::Fixed,
            require_minimal_length: false,
            endian: Endian::Big,
            length_includes_header: false,
            max_value_len: DEFAULT_MAX_VALUE_LEN,
        }
    }

    /// Sets [`endian`](Self::endian).
    #[must_use]
    pub const fn endian(mut self, endian: Endian) -> Self {
        self.endian = endian;
        self
    }

    /// Sets [`tag_size`](Self::tag_size).
    #[must_use]
    pub const fn tag_size(mut self, size: usize) -> Self {
        self.tag_size = size;
        self
    }

    /// Sets [`length_size`](Self::length_size).
    #[must_use]
    pub const fn length_size(mut self, size: usize) -> Self {
        self.length_size = size;
        self
    }

    /// Sets [`length_encoding`](Self::length_encoding).
    #[must_use]
    pub const fn length_encoding(mut self, encoding: LengthEncoding) -> Self {
        self.length_encoding = encoding;
        self
    }

    /// Sets [`require_minimal_length`](Self::require_minimal_length).
    #[must_use]
    pub const fn require_minimal_length(mut self, yes: bool) -> Self {
        self.require_minimal_length = yes;
        self
    }

    /// Sets [`length_includes_header`](Self::length_includes_header).
    #[must_use]
    pub const fn length_includes_header(mut self, yes: bool) -> Self {
        self.length_includes_header = yes;
        self
    }

    /// Sets [`max_value_len`](Self::max_value_len).
    #[must_use]
    pub const fn max_value_len(mut self, n: usize) -> Self {
        self.max_value_len = n;
        self
    }

    /// Size of the tag and length fields together. With
    /// [`LengthEncoding::Ber`] the header size varies per record, and this
    /// is the largest one (`tag_size + 1 + length_size`); see
    /// [`Tlv::header_len`].
    #[must_use]
    pub const fn header_len(&self) -> usize {
        let length = match self.length_encoding {
            LengthEncoding::Fixed => self.length_size,
            LengthEncoding::Ber => self.length_size.saturating_add(1),
        };
        self.tag_size.saturating_add(length)
    }

    /// Checks that the options are consistent.
    pub fn validate(&self) -> Result<(), Error> {
        if self.tag_size > MAX_FIELD_SIZE {
            return Err(Error::new(ErrorKind::InvalidOptions(
                "tag size must be 0 to 32 bytes",
            )));
        }
        match self.length_encoding {
            LengthEncoding::Fixed if !(1..=MAX_FIELD_SIZE).contains(&self.length_size) => {
                return Err(Error::new(ErrorKind::InvalidOptions(
                    "length size must be 1 to 32 bytes",
                )));
            }
            LengthEncoding::Ber if !(1..=ber::MAX_LENGTH_BYTES).contains(&self.length_size) => {
                return Err(Error::new(ErrorKind::InvalidOptions(
                    "BER length size must be 1 to 126 subsequent bytes",
                )));
            }
            _ => {}
        }
        if self.length_includes_header && self.length_encoding == LengthEncoding::Ber {
            return Err(Error::new(ErrorKind::InvalidOptions(
                "a BER length cannot include the header",
            )));
        }
        Ok(())
    }
}

/// Largest header a decoder can see: a tag of `MAX_FIELD_SIZE` bytes and a
/// BER length field of `1 + ber::MAX_LENGTH_BYTES` bytes (159 bytes; a
/// fixed-size length field has at most `MAX_FIELD_SIZE`). The size of the
/// stream readers' header buffer.
#[cfg(feature = "std")]
pub(crate) const MAX_HEADER_LEN: usize = MAX_FIELD_SIZE + 1 + ber::MAX_LENGTH_BYTES;

/// Reads an unsigned integer, or `None` if it does not fit in `u64`
/// (leading zero bytes are allowed).
fn read_uint(bytes: &[u8], endian: Endian) -> Option<u64> {
    fn fold<'a>(it: impl Iterator<Item = &'a u8>) -> Option<u64> {
        let mut acc = 0u64;
        for &b in it {
            if acc >> 56 != 0 {
                return None;
            }
            acc = (acc << 8) | u64::from(b);
        }
        Some(acc)
    }
    match endian {
        Endian::Big => fold(bytes.iter()),
        Endian::Little => fold(bytes.iter().rev()),
    }
}

/// Progress of header decoding over the bytes seen so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// At least `n` more bytes are needed, in `field`.
    Need { n: usize, field: Field },
    /// The header is complete.
    Done {
        tag: u64,
        /// Bytes in the tag and length fields.
        header_len: usize,
        /// The value length, checked against `max_value_len`.
        value_len: usize,
    },
}

/// Decodes the header at the start of `buf`, which holds the bytes seen so
/// far (possibly fewer than a whole header, possibly followed by the
/// value), checking the length mode and `max_value_len`. The options must
/// be valid. Offsets are relative to the first tag byte.
pub(crate) fn step(buf: &[u8], opts: &FixedOptions) -> Result<Step, Error> {
    let ts = opts.tag_size;
    if buf.len() < ts {
        return Ok(Step::Need {
            n: ts - buf.len(),
            field: Field::Tag,
        });
    }
    let Some(tag) = read_uint(&buf[..ts], opts.endian) else {
        return Err(Error::at(ErrorKind::TagOverflow, 0));
    };
    let (length, header) = match opts.length_encoding {
        LengthEncoding::Fixed => {
            let header = ts + opts.length_size;
            if buf.len() < header {
                return Ok(Step::Need {
                    n: header - buf.len(),
                    field: Field::Length,
                });
            }
            let Some(length) = read_uint(&buf[ts..header], opts.endian) else {
                return Err(Error::at(ErrorKind::LengthOverflow, ts));
            };
            (length, header)
        }
        LengthEncoding::Ber => {
            match ber::length_step(&buf[ts..], opts.length_size, opts.require_minimal_length)
                .map_err(|e| e.shift(ts as u64))?
            {
                LengthStep::Need(n) => {
                    return Ok(Step::Need {
                        n,
                        field: Field::Length,
                    });
                }
                LengthStep::Done(Length::Indefinite, _) => {
                    return Err(Error::at(ErrorKind::IndefiniteLength, ts));
                }
                LengthStep::Done(Length::Definite(length), used) => (length, ts + used),
            }
        }
    };
    let value_len = if opts.length_includes_header {
        match length.checked_sub(header as u64) {
            Some(v) => v,
            None => {
                return Err(Error::at(ErrorKind::LengthTooSmall { length, header }, 0));
            }
        }
    } else {
        length
    };
    match usize::try_from(value_len) {
        Ok(len) if len <= opts.max_value_len => Ok(Step::Done {
            tag,
            header_len: header,
            value_len: len,
        }),
        _ => Err(Error::at(
            ErrorKind::ValueLimit {
                length: value_len,
                limit: opts.max_value_len,
            },
            0,
        )),
    }
}

/// One record of a fixed-size TLV input, borrowed from it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tlv<'a> {
    raw: &'a [u8],
    offset: usize,
    tag: u64,
    tag_size: usize,
    header_len: usize,
}

impl<'a> Tlv<'a> {
    /// Offset of the first tag byte in the input.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Offset of the first value byte in the input.
    #[must_use]
    pub fn value_offset(&self) -> usize {
        self.offset + self.header_len
    }

    /// The tag as an unsigned integer (read with the configured byte order).
    #[must_use]
    pub fn tag(&self) -> u64 {
        self.tag
    }

    /// The raw tag bytes.
    #[must_use]
    pub fn tag_bytes(&self) -> &'a [u8] {
        &self.raw[..self.tag_size]
    }

    /// Size of the tag and length fields of this record (varies with
    /// [`LengthEncoding::Ber`]).
    #[must_use]
    pub fn header_len(&self) -> usize {
        self.header_len
    }

    /// The value bytes.
    #[must_use]
    pub fn value(&self) -> &'a [u8] {
        &self.raw[self.header_len..]
    }

    /// The number of value bytes.
    #[must_use]
    pub fn length(&self) -> usize {
        self.raw.len() - self.header_len
    }

    /// The whole encoded record.
    #[must_use]
    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    /// An owned copy, with [`offset`](Self::offset) as the record offset.
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    #[must_use]
    pub fn to_record(&self) -> Record {
        Record {
            tag: self.tag,
            value: self.value().to_vec(),
            offset: self.offset as u64,
        }
    }
}

impl fmt::Debug for Tlv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tlv")
            .field("offset", &self.offset)
            .field("tag", &self.tag)
            .field("value", &self.value())
            .finish()
    }
}

/// Iterator over the records of a fixed-size TLV input; see [`iter`].
///
/// Yields `Err` once and then stops if the input is malformed.
#[derive(Debug, Clone)]
pub struct Iter<'a> {
    input: &'a [u8],
    pos: usize,
    opts: FixedOptions,
    done: bool,
}

impl<'a> Iter<'a> {
    /// The bytes not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> &'a [u8] {
        &self.input[self.pos.min(self.input.len())..]
    }

    fn next_record(&mut self) -> Result<Tlv<'a>, Error> {
        self.opts.validate()?;
        let start = self.pos;
        let rest = &self.input[start..];
        let ts = self.opts.tag_size;
        let (tag, hl, len) = match step(rest, &self.opts).map_err(|e| e.shift(start as u64))? {
            Step::Need { field, .. } => {
                return Err(Error::at(
                    ErrorKind::UnexpectedEnd { field },
                    self.input.len(),
                ));
            }
            Step::Done {
                tag,
                header_len,
                value_len,
            } => (tag, header_len, value_len),
        };
        let available = rest.len() - hl;
        if len > available {
            let length = if self.opts.length_includes_header {
                len as u64 + hl as u64
            } else {
                len as u64
            };
            return Err(Error::at(
                ErrorKind::TruncatedValue {
                    length,
                    available: available as u64,
                },
                start,
            ));
        }
        self.pos = start + hl + len;
        Ok(Tlv {
            raw: &rest[..hl + len],
            offset: start,
            tag,
            tag_size: ts,
            header_len: hl,
        })
    }
}

impl<'a> Iterator for Iter<'a> {
    type Item = Result<Tlv<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if let Err(e) = self.opts.validate() {
            self.done = true;
            return Some(Err(e));
        }
        if self.pos >= self.input.len() {
            return None;
        }
        let r = self.next_record();
        self.done = r.is_err();
        Some(r)
    }
}

impl FusedIterator for Iter<'_> {}

/// Iterates over the records of a fixed-size TLV input, without allocating.
///
/// The records must exactly fill the input; an incomplete trailing record
/// is an error.
#[must_use]
pub fn iter<'a>(input: &'a [u8], opts: &FixedOptions) -> Iter<'a> {
    Iter {
        input,
        pos: 0,
        opts: *opts,
        done: false,
    }
}

/// Parses a whole fixed-size TLV input.
///
/// The records must exactly fill the input; an incomplete trailing record
/// is an error.
///
/// ```
/// use utilify_tlv::fixed::{self, FixedOptions};
///
/// let records = fixed::parse(&[7, 0, 2, b'a', b'b', 8, 0, 0], &FixedOptions::new(1, 2))?;
/// assert_eq!(records.len(), 2);
/// assert_eq!((records[1].tag(), records[1].offset()), (8, 5));
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn parse<'a>(input: &'a [u8], opts: &FixedOptions) -> Result<Vec<Tlv<'a>>, Error> {
    opts.validate()?;
    iter(input, opts).collect()
}

/// The encoded tag and length fields of one record (1 to
/// `2 × MAX_FIELD_SIZE` bytes), without allocating. Encoders write a BER
/// length in its minimal form (at most 9 bytes), so it fits as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeaderBytes {
    bytes: [u8; 2 * MAX_FIELD_SIZE],
    len: u8,
}

impl Deref for HeaderBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

impl AsRef<[u8]> for HeaderBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

/// Writes `v` into all of `out` (any width; bytes beyond the eighth are
/// zero). `v` must fit (see [`fits`]).
fn put_uint(out: &mut [u8], v: u64, endian: Endian) {
    let n = out.len();
    for i in 0..n {
        let byte = if i < 8 { (v >> (8 * i)) as u8 } else { 0 };
        match endian {
            Endian::Big => out[n - 1 - i] = byte,
            Endian::Little => out[i] = byte,
        }
    }
}

const fn fits(v: u64, size: usize) -> bool {
    size >= 8 || v >> (8 * size) == 0
}

/// Encodes the tag and length fields for a record with a `value_len`-byte
/// value, after checking the options, the tag width, the length field and
/// [`FixedOptions::max_value_len`] (so the decoders accept the record).
/// With [`LengthEncoding::Ber`] the length is written in its minimal form,
/// and [`ErrorKind::ValueTooLong`] if that needs more than
/// [`FixedOptions::length_size`] subsequent bytes.
///
/// ```
/// use utilify_tlv::fixed::{encode_header, Endian, FixedOptions};
///
/// let h = encode_header(0x0102, 3, &FixedOptions::new(2, 2).endian(Endian::Little))?;
/// assert_eq!(&*h, [0x02, 0x01, 0x03, 0x00]);
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
pub fn encode_header(
    tag: u64,
    value_len: usize,
    opts: &FixedOptions,
) -> Result<HeaderBytes, Error> {
    opts.validate()?;
    if value_len > opts.max_value_len {
        return Err(Error::new(ErrorKind::ValueLimit {
            length: value_len as u64,
            limit: opts.max_value_len,
        }));
    }
    if !fits(tag, opts.tag_size) {
        return Err(Error::new(ErrorKind::TagOutOfRange { tag }));
    }
    let too_long = Error::new(ErrorKind::ValueTooLong { length: value_len });
    let mut bytes = [0u8; 2 * MAX_FIELD_SIZE];
    let ts = opts.tag_size;
    if opts.length_encoding == LengthEncoding::Ber {
        let length = ber::encode_length(value_len);
        if length.len() - 1 > opts.length_size {
            return Err(too_long);
        }
        put_uint(&mut bytes[..ts], tag, opts.endian);
        bytes[ts..ts + length.len()].copy_from_slice(&length);
        return Ok(HeaderBytes {
            bytes,
            len: (ts + length.len()) as u8,
        });
    }
    let mut len = value_len as u64;
    if opts.length_includes_header {
        len = len
            .checked_add(opts.header_len() as u64)
            .ok_or(too_long.clone())?;
    }
    if !fits(len, opts.length_size) {
        return Err(too_long);
    }
    let hl = opts.header_len();
    put_uint(&mut bytes[..ts], tag, opts.endian);
    put_uint(&mut bytes[ts..hl], len, opts.endian);
    Ok(HeaderBytes {
        bytes,
        len: hl as u8,
    })
}

/// Encodes records as a fixed-size TLV stream.
///
/// ```
/// use utilify_tlv::fixed::{self, FixedOptions};
///
/// let bytes = fixed::encode([(7, &b"ab"[..])], &FixedOptions::new(1, 2))?;
/// assert_eq!(bytes, [7, 0, 2, b'a', b'b']);
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode<'v, I>(records: I, opts: &FixedOptions) -> Result<Vec<u8>, Error>
where
    I: IntoIterator<Item = (u64, &'v [u8])>,
{
    let mut out = Vec::new();
    encode_into(records, opts, &mut out)?;
    Ok(out)
}

/// As [`encode`], appending to `out`; on error `out` is left unchanged.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_into<'v, I>(records: I, opts: &FixedOptions, out: &mut Vec<u8>) -> Result<(), Error>
where
    I: IntoIterator<Item = (u64, &'v [u8])>,
{
    opts.validate()?;
    let start = out.len();
    for (tag, value) in records {
        match encode_header(tag, value.len(), opts) {
            Ok(h) => {
                out.extend_from_slice(&h);
                out.extend_from_slice(value);
            }
            Err(e) => {
                out.truncate(start);
                return Err(e);
            }
        }
    }
    Ok(())
}

/// One fixed-size TLV record with an owned value.
///
/// Produced by the stream readers ([`io::FixedReader`](crate::io::FixedReader)
/// and the async mirrors) with `V = Vec<u8>`, and by
/// [`FixedCodec`](crate::codec::FixedCodec) with `V = bytes::Bytes`.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Record<V = Vec<u8>> {
    /// The tag as an unsigned integer.
    pub tag: u64,
    /// The value bytes.
    pub value: V,
    /// Offset of the first tag byte in the stream it was read from; `0` for
    /// records built with [`Record::new`].
    pub offset: u64,
}

#[cfg(feature = "alloc")]
impl<V> Record<V> {
    /// A record with offset 0.
    #[must_use]
    pub const fn new(tag: u64, value: V) -> Self {
        Record {
            tag,
            value,
            offset: 0,
        }
    }

    /// Sets the offset.
    #[must_use]
    pub fn with_offset(mut self, offset: u64) -> Self {
        self.offset = offset;
        self
    }

    /// Converts the value storage (for example `Bytes` to `Vec<u8>`).
    #[must_use]
    pub fn map_value<W>(self, f: impl FnOnce(V) -> W) -> Record<W> {
        Record {
            tag: self.tag,
            value: f(self.value),
            offset: self.offset,
        }
    }
}

#[cfg(feature = "alloc")]
impl<V: AsRef<[u8]>> Record<V> {
    /// Appends the encoded record to `out`; unchanged on error.
    pub fn encode_into(&self, opts: &FixedOptions, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_into([(self.tag, self.value.as_ref())], opts, out)
    }

    /// The encoded record.
    pub fn to_vec(&self, opts: &FixedOptions) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.encode_into(opts, &mut out)?;
        Ok(out)
    }
}

#[cfg(feature = "alloc")]
impl From<Tlv<'_>> for Record {
    fn from(tlv: Tlv<'_>) -> Self {
        tlv.to_record()
    }
}
