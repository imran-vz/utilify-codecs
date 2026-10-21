//! BER-TLV tags (X.690 §8.1.2, ISO/IEC 7816-4 §5.2.2.1, EMV Book 3 Annex B1).

use core::fmt;
use core::ops::Deref;
use core::str::FromStr;

/// Tag class, bits 8-7 of the first tag byte (X.690 §8.1.2.2, Table 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    /// `00`
    Universal,
    /// `01`
    Application,
    /// `10`
    ContextSpecific,
    /// `11`
    Private,
}

impl Class {
    /// The two class bits (0 to 3).
    #[must_use]
    pub const fn bits(self) -> u8 {
        match self {
            Class::Universal => 0,
            Class::Application => 1,
            Class::ContextSpecific => 2,
            Class::Private => 3,
        }
    }

    /// The class for two class bits; higher bits are ignored.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Class {
        match bits & 3 {
            0 => Class::Universal,
            1 => Class::Application,
            2 => Class::ContextSpecific,
            _ => Class::Private,
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Class::Universal => "universal",
            Class::Application => "application",
            Class::ContextSpecific => "context-specific",
            Class::Private => "private",
        })
    }
}

/// A BER-TLV tag of 1 to 4 bytes, stored as its encoded bytes read as a
/// big-endian integer (the usual ISO/EMV notation: tag `9F02` is
/// `Tag::from_raw(0x9F02)`).
///
/// Every `Tag` value is a well-formed tag encoding (see
/// [`from_raw`](Self::from_raw)); it may still be a non-minimal
/// multi-byte form such as EMV's `9F02` (see [`is_minimal`](Self::is_minimal)).
///
/// ```
/// use utilify_tlv::ber::{Class, Tag};
///
/// let tag: Tag = "5F24".parse()?;
/// assert_eq!(tag.class(), Class::Application);
/// assert_eq!(tag.number(), 0x24);
/// assert_eq!(&*tag.to_bytes(), [0x5F, 0x24]);
/// assert_eq!(Tag::new(Class::Application, false, 0x24), Some(tag));
/// assert_eq!(tag.to_string(), "5F24");
/// # Ok::<(), utilify_tlv::ber::InvalidTag>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tag(u32);

/// Universal class, tag number 0 (`00` primitive, `20` constructed):
/// reserved for use by the encoding rules (X.680 §8.6 Table 1).
pub(crate) const fn is_reserved_universal(first: u8) -> bool {
    first & 0xDF == 0
}

impl Tag {
    /// Builds a tag from its encoded bytes as a big-endian integer.
    ///
    /// Returns `None` unless `raw` is a well-formed tag encoding (X.690
    /// §8.1.2):
    ///
    /// * a single byte whose number bits are not `11111` and which is not
    ///   universal tag number 0 (`00`, `20`), reserved for the encoding
    ///   rules (X.680 §8.6 Table 1; `00 00` is the end-of-contents marker
    ///   of X.690 §8.1.5), or
    /// * a first byte with number bits `11111` followed by subsequent bytes
    ///   where only the last has bit 8 clear and the first does not have
    ///   bits 7-1 all zero (X.690 §8.1.2.4.2 c, EMV Book 3 Annex B1).
    ///
    /// Two- and three-byte forms of numbers below 31 (EMV's `9F02`) are
    /// accepted; see
    /// [`BerOptions::require_minimal_tag`](crate::ber::BerOptions::require_minimal_tag).
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Tag> {
        let bytes = raw.to_be_bytes();
        let mut i = 0;
        while i < 3 && bytes[i] == 0 {
            i += 1;
        }
        let first = bytes[i];
        if i == 3 {
            return if first & 0x1F == 0x1F || is_reserved_universal(first) {
                None
            } else {
                Some(Tag(raw))
            };
        }
        if first & 0x1F != 0x1F || bytes[i + 1] & 0x7F == 0 {
            return None;
        }
        let mut j = i + 1;
        while j < 4 {
            let more = bytes[j] & 0x80 != 0;
            if more == (j == 3) {
                return None;
            }
            j += 1;
        }
        Some(Tag(raw))
    }

    /// Builds a tag from its encoded bytes (1 to 4 bytes); `None` unless
    /// they are exactly one well-formed tag (see [`from_raw`](Self::from_raw)).
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Tag> {
        if bytes.is_empty() || bytes.len() > 4 {
            return None;
        }
        // A leading 0x00 byte would be lost in the integer form.
        if bytes.len() > 1 && bytes[0] & 0x1F != 0x1F {
            return None;
        }
        let raw = bytes.iter().fold(0u32, |a, &b| (a << 8) | u32::from(b));
        Tag::from_raw(raw).filter(|t| t.byte_len() == bytes.len())
    }

    /// The shortest encoding of a tag (X.690 §8.1.2.2 to §8.1.2.4): one byte
    /// for numbers below 31, otherwise `11111` followed by the number in
    /// base 128.
    ///
    /// Returns `None` for universal tag 0 (reserved, X.680 §8.6) and for
    /// numbers that need more than four bytes (2^21 and above).
    #[must_use]
    pub const fn new(class: Class, constructed: bool, number: u32) -> Option<Tag> {
        let first = (class.bits() << 6) | if constructed { 0x20 } else { 0 };
        if number < 31 {
            return Tag::from_raw((first | number as u8) as u32);
        }
        if number >= 1 << 21 {
            return None;
        }
        let mut raw = (first | 0x1F) as u32;
        let mut started = false;
        let mut shift = 14i32;
        while shift >= 0 {
            let group = (number >> shift) & 0x7F;
            if group != 0 || started || shift == 0 {
                started = true;
                let more = if shift > 0 { 0x80 } else { 0 };
                raw = (raw << 8) | group | more;
            }
            shift -= 7;
        }
        Tag::from_raw(raw)
    }

    /// The encoded tag bytes as a big-endian integer.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Number of encoded bytes (1 to 4).
    #[must_use]
    pub const fn byte_len(self) -> usize {
        match self.0 {
            0..=0xFF => 1,
            0x100..=0xFFFF => 2,
            0x1_0000..=0xFF_FFFF => 3,
            _ => 4,
        }
    }

    /// The encoded bytes.
    #[must_use]
    pub const fn to_bytes(self) -> TagBytes {
        TagBytes {
            bytes: self.0.to_be_bytes(),
            start: (4 - self.byte_len()) as u8,
        }
    }

    const fn first_byte(self) -> u8 {
        self.0.to_be_bytes()[4 - self.byte_len()]
    }

    /// The class (bits 8-7 of the first byte).
    #[must_use]
    pub const fn class(self) -> Class {
        Class::from_bits(self.first_byte() >> 6)
    }

    /// Whether bit 6 of the first byte is set (X.690 §8.1.2.5): the value
    /// is a sequence of BER-TLV objects.
    #[must_use]
    pub const fn is_constructed(self) -> bool {
        self.first_byte() & 0x20 != 0
    }

    /// The tag number (X.690 §8.1.2.2 and §8.1.2.4).
    #[must_use]
    pub const fn number(self) -> u32 {
        let len = self.byte_len();
        if len == 1 {
            return self.0 & 0x1F;
        }
        let bytes = self.0.to_be_bytes();
        let mut n = 0;
        let mut i = 4 - len + 1;
        while i < 4 {
            n = (n << 7) | (bytes[i] & 0x7F) as u32;
            i += 1;
        }
        n
    }

    /// Whether this is the shortest encoding of its number: `false` for
    /// multi-byte forms of numbers below 31, such as EMV's `9F02`
    /// (X.690 §8.1.2.4, ISO/IEC 7816-4 §5.2.2.1).
    #[must_use]
    pub const fn is_minimal(self) -> bool {
        self.byte_len() == 1 || self.number() >= 31
    }
}

impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Tag({self})")
    }
}

impl fmt::Display for Tag {
    /// Upper-case hex of the encoded bytes, e.g. `9F02`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(self, f)
    }
}

impl fmt::UpperHex for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:0width$X}", self.0, width = self.byte_len() * 2)
    }
}

impl fmt::LowerHex for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:0width$x}", self.0, width = self.byte_len() * 2)
    }
}

/// The error for a byte sequence, integer or string that is not a
/// well-formed BER-TLV tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InvalidTag(());

impl fmt::Display for InvalidTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid BER-TLV tag")
    }
}

impl core::error::Error for InvalidTag {}

impl TryFrom<u32> for Tag {
    type Error = InvalidTag;

    /// As [`Tag::from_raw`].
    fn try_from(raw: u32) -> Result<Tag, InvalidTag> {
        Tag::from_raw(raw).ok_or(InvalidTag(()))
    }
}

impl TryFrom<&[u8]> for Tag {
    type Error = InvalidTag;

    /// As [`Tag::from_bytes`].
    fn try_from(bytes: &[u8]) -> Result<Tag, InvalidTag> {
        Tag::from_bytes(bytes).ok_or(InvalidTag(()))
    }
}

impl From<Tag> for u32 {
    fn from(tag: Tag) -> u32 {
        tag.0
    }
}

impl FromStr for Tag {
    type Err = InvalidTag;

    /// Parses the hex notation of the encoded bytes (`"9F02"`, `"bf0c"`):
    /// 2, 4, 6 or 8 hex digits, either case, nothing else.
    fn from_str(s: &str) -> Result<Tag, InvalidTag> {
        let s = s.as_bytes();
        if s.is_empty() || s.len() > 8 || s.len() % 2 != 0 {
            return Err(InvalidTag(()));
        }
        let mut bytes = [0u8; 4];
        for (i, pair) in s.chunks_exact(2).enumerate() {
            let hi = hex_digit(pair[0]).ok_or(InvalidTag(()))?;
            let lo = hex_digit(pair[1]).ok_or(InvalidTag(()))?;
            bytes[i] = (hi << 4) | lo;
        }
        Tag::from_bytes(&bytes[..s.len() / 2]).ok_or(InvalidTag(()))
    }
}

const fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// The encoded bytes of a [`Tag`] (1 to 4), without allocating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TagBytes {
    bytes: [u8; 4],
    start: u8,
}

impl Deref for TagBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes[usize::from(self.start)..]
    }
}

impl AsRef<[u8]> for TagBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}
