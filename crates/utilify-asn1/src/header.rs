//! Identifier and length octets (ITU-T X.690 8.1.2, 8.1.3).

use crate::error::{Error, ErrorKind, Result};
use crate::options::Rules;
use crate::tag::{Class, Tag};

/// How an element's length is encoded (X.690 8.1.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Length {
    /// Definite form: the number of contents octets.
    Definite(usize),
    /// Indefinite form (`0x80`), terminated by end-of-contents octets
    /// (X.690 8.1.3.6). Only constructed encodings use it.
    Indefinite,
}

impl Length {
    /// The definite length, or `None` for the indefinite form.
    #[must_use]
    pub const fn definite(self) -> Option<usize> {
        match self {
            Length::Definite(n) => Some(n),
            Length::Indefinite => None,
        }
    }

    /// The length octets of the definite form in the fewest octets
    /// (X.690 8.1.3.4, 8.1.3.5, 10.1), or `0x80` for the indefinite form.
    #[must_use]
    pub fn to_bytes(self) -> LengthBytes {
        let mut buf = [0u8; 9];
        let n = match self {
            Length::Indefinite => {
                buf[0] = 0x80;
                return LengthBytes { buf, len: 1 };
            }
            Length::Definite(n) => n as u64,
        };
        if n < 0x80 {
            buf[0] = n as u8;
            return LengthBytes { buf, len: 1 };
        }
        let bytes = n.to_be_bytes();
        let skip = bytes.iter().take_while(|&&b| b == 0).count();
        let count = bytes.len() - skip;
        buf[0] = 0x80 | count as u8;
        buf[1..=count].copy_from_slice(&bytes[skip..]);
        LengthBytes {
            buf,
            len: count + 1,
        }
    }
}

/// Encoded length octets, returned by [`Length::to_bytes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LengthBytes {
    buf: [u8; 9],
    len: usize,
}

impl AsRef<[u8]> for LengthBytes {
    fn as_ref(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl core::ops::Deref for LengthBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Append the definite length octets for `n` in the fewest octets
/// (X.690 8.1.3.4, 8.1.3.5, 10.1).
#[cfg(feature = "alloc")]
pub fn encode_length(n: usize, out: &mut alloc::vec::Vec<u8>) {
    out.extend_from_slice(&Length::Definite(n).to_bytes());
}

/// The identifier and length of one element.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Header {
    /// The identifier.
    pub tag: Tag,
    /// The length as encoded.
    pub length: Length,
    /// Byte offset of the identifier octets (from the start of the input or
    /// stream).
    pub offset: u64,
    /// Number of identifier and length octets.
    pub header_len: usize,
}

impl Header {
    /// Decode the identifier and length octets at the start of `input`
    /// under `rules` (the header-level rules: 8.1.2, 8.1.3, and the length
    /// forms of 9.1 and 10.1). The contents are not looked at.
    ///
    /// ```
    /// use utilify_asn1::{Header, Length, Rules, Tag};
    /// let h = Header::decode(&[0x30, 0x81, 0xc9], Rules::Der)?;
    /// assert_eq!(h.tag, Tag::SEQUENCE);
    /// assert_eq!(h.length, Length::Definite(201));
    /// assert_eq!(h.header_len, 3);
    /// # Ok::<(), utilify_asn1::Error>(())
    /// ```
    pub fn decode(input: &[u8], rules: Rules) -> Result<Header> {
        match parse_header(input, 0, rules)? {
            Some(h) => Ok(h),
            None => Err(Error::at(
                ErrorKind::UnexpectedEnd,
                input.len() as u64,
                "header incomplete",
            )),
        }
    }

    /// Offset just after the identifier and length octets.
    #[must_use]
    pub fn contents_offset(&self) -> u64 {
        self.offset + self.header_len as u64
    }
}

/// Parse a header from `b`, the bytes available at absolute offset `pos`.
/// `Ok(None)` if `b` ends before the header does.
pub(crate) fn parse_header(b: &[u8], pos: u64, rules: Rules) -> Result<Option<Header>> {
    let Some(&first) = b.first() else {
        return Ok(None);
    };
    let class = Class::from_bits(first);
    let constructed = first & 0x20 != 0;
    let mut p = 1usize;
    let number = if first & 0x1f != 0x1f {
        u64::from(first & 0x1f)
    } else {
        // 8.1.2.4 high tag number form.
        let mut n: u64 = 0;
        let mut count = 0;
        loop {
            let Some(&octet) = b.get(p) else {
                return Ok(None);
            };
            p += 1;
            if count == 0 && octet & 0x7f == 0 {
                return Err(Error::at(
                    ErrorKind::InvalidTag,
                    pos,
                    "first subsequent octet of a high tag number has bits 7-1 zero (8.1.2.4.2 c)",
                ));
            }
            count += 1;
            if n > (u64::MAX >> 7) {
                return Err(Error::at(
                    ErrorKind::InvalidTag,
                    pos,
                    "tag number too large",
                ));
            }
            n = (n << 7) | u64::from(octet & 0x7f);
            if octet & 0x80 == 0 {
                break;
            }
        }
        if n < 31 {
            return Err(Error::at(
                ErrorKind::InvalidTag,
                pos,
                "tag number below 31 in high-tag-number form (8.1.2.2)",
            ));
        }
        n
    };
    let tag = Tag::new(class, constructed, number);

    let len_off = pos + p as u64;
    let Some(&lb) = b.get(p) else {
        return Ok(None);
    };
    p += 1;
    let length = if lb < 0x80 {
        if rules == Rules::Cer && constructed {
            return Err(cer_definite(pos));
        }
        Length::Definite(usize::from(lb))
    } else if lb == 0x80 {
        if !constructed {
            return Err(Error::at(
                ErrorKind::InvalidLength,
                len_off,
                "indefinite length on a primitive encoding (8.1.3.2 a)",
            ));
        }
        if rules == Rules::Der {
            return Err(Error::at(
                ErrorKind::NotCanonical,
                pos,
                "indefinite length (10.1)",
            ));
        }
        Length::Indefinite
    } else if lb == 0xff {
        return Err(Error::at(
            ErrorKind::InvalidLength,
            len_off,
            "length initial octet 0xFF is reserved (8.1.3.5 c)",
        ));
    } else {
        let count = usize::from(lb & 0x7f);
        let Some(octets) = b.get(p..p + count) else {
            return Ok(None);
        };
        p += count;
        let mut n: usize = 0;
        for &octet in octets {
            if n > (usize::MAX >> 8) {
                return Err(Error::at(
                    ErrorKind::InvalidLength,
                    len_off,
                    "length too large",
                ));
            }
            n = (n << 8) | usize::from(octet);
        }
        let minimal = octets[0] != 0 && n >= 0x80;
        match rules {
            Rules::Der if !minimal => {
                return Err(Error::at(
                    ErrorKind::NotCanonical,
                    pos,
                    "length not encoded in the fewest octets (10.1)",
                ));
            }
            Rules::Cer if constructed => return Err(cer_definite(pos)),
            Rules::Cer if !minimal => {
                return Err(Error::at(
                    ErrorKind::NotCanonical,
                    pos,
                    "length not encoded in the fewest octets (9.1)",
                ));
            }
            _ => {}
        }
        Length::Definite(n)
    };
    Ok(Some(Header {
        tag,
        length,
        offset: pos,
        header_len: p,
    }))
}

fn cer_definite(pos: u64) -> Error {
    Error::at(
        ErrorKind::NotCanonical,
        pos,
        "constructed encoding with the definite length form (9.1)",
    )
}
