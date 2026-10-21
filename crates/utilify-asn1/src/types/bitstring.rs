//! BIT STRING values (X.690 8.6).

use alloc::borrow::Cow;
use alloc::vec::Vec;

use crate::check;
use crate::error::{Error, ErrorKind, Result};

/// A BIT STRING value: the octets holding the bits, first bit in the most
/// significant bit of the first octet (X.690 8.6.2.1), and the number of
/// unused bits in the last octet (0–7).
///
/// ```
/// use utilify_asn1::BitString;
/// // X.690 8.6.4.2 example value: '0A3B5F291CD'H, 44 bits.
/// let b = BitString::from_bits(&[0x0a, 0x3b, 0x5f, 0x29, 0x1c, 0xd0], 44)?;
/// assert_eq!(b.unused_bits(), 4);
/// assert_eq!(b.to_contents(), [0x04, 0x0a, 0x3b, 0x5f, 0x29, 0x1c, 0xd0]);
/// assert_eq!(b.get(4), Some(true));
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BitString<'a> {
    unused_bits: u8,
    bytes: Cow<'a, [u8]>,
}

impl<'a> BitString<'a> {
    /// The value from contents octets (the unused-bits octet then the
    /// bits), checked against the basic rules (8.6.2).
    pub fn from_contents(contents: &'a [u8]) -> Result<BitString<'a>> {
        check::check_bit_string(contents, false).map_err(|v| Error::new(v.kind, None, v.reason))?;
        Ok(BitString::split(contents))
    }

    /// Split valid contents octets.
    pub(crate) fn split(contents: &'a [u8]) -> BitString<'a> {
        match contents.split_first() {
            Some((&unused_bits, bytes)) => BitString {
                unused_bits,
                bytes: Cow::Borrowed(bytes),
            },
            None => BitString {
                unused_bits: 0,
                bytes: Cow::Borrowed(&[]),
            },
        }
    }

    /// From octets and the unused-bit count of the last one. The count must
    /// be 0–7, and 0 when `bytes` is empty (8.6.2.2, 8.6.2.3). The unused
    /// bits are kept as given; the encoder clears them under CER and DER
    /// (11.2.1).
    pub fn new(bytes: impl Into<Cow<'a, [u8]>>, unused_bits: u8) -> Result<BitString<'a>> {
        let bytes = bytes.into();
        if unused_bits > 7 || (bytes.is_empty() && unused_bits != 0) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                None,
                "BIT STRING unused-bits count must be 0-7, and 0 when empty (8.6.2.2, 8.6.2.3)",
            ));
        }
        Ok(BitString { unused_bits, bytes })
    }

    /// All the bits of `bytes` (no unused bits).
    #[must_use]
    pub fn from_bytes(bytes: impl Into<Cow<'a, [u8]>>) -> BitString<'a> {
        BitString {
            unused_bits: 0,
            bytes: bytes.into(),
        }
    }

    /// The first `bit_len` bits of `bytes`; the remaining bits of the last
    /// octet are cleared. `bytes` must hold exactly `ceil(bit_len / 8)`
    /// octets.
    pub fn from_bits(bytes: &[u8], bit_len: usize) -> Result<BitString<'static>> {
        if bytes.len() != bit_len.div_ceil(8) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                None,
                "BIT STRING octet count does not match the bit length",
            ));
        }
        let unused = (bytes.len() * 8 - bit_len) as u8;
        let mut v = bytes.to_vec();
        if let Some(last) = v.last_mut() {
            *last &= !((1u16 << unused) - 1) as u8;
        }
        Ok(BitString {
            unused_bits: unused,
            bytes: Cow::Owned(v),
        })
    }

    /// Number of unused bits in the last octet (0–7).
    #[must_use]
    pub fn unused_bits(&self) -> u8 {
        self.unused_bits
    }

    /// The octets holding the bits (without the unused-bits octet).
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Number of bits in the value.
    #[must_use]
    pub fn bit_len(&self) -> usize {
        (self.bytes.len() * 8).saturating_sub(usize::from(self.unused_bits))
    }

    /// Bit `i` (0 is the first bit, the most significant bit of the first
    /// octet), or `None` past the end.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<bool> {
        if i >= self.bit_len() {
            return None;
        }
        Some(self.bytes[i / 8] & (0x80 >> (i % 8)) != 0)
    }

    /// The bits in order.
    pub fn bits(&self) -> impl Iterator<Item = bool> + '_ {
        (0..self.bit_len()).map(|i| self.bytes[i / 8] & (0x80 >> (i % 8)) != 0)
    }

    /// The contents octets: the unused-bits octet, then the bits.
    #[must_use]
    pub fn to_contents(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.bytes.len() + 1);
        v.push(self.unused_bits);
        v.extend_from_slice(&self.bytes);
        v
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> BitString<'static> {
        BitString {
            unused_bits: self.unused_bits,
            bytes: Cow::Owned(self.bytes.into_owned()),
        }
    }
}
