//! The stack-allocated result of the integer encoders.

use core::borrow::Borrow;
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::Deref;

use crate::alphabet::Alphabet;

/// Room for 22 symbols (`u128` in fixed width) of up to 4 bytes each.
const CAPACITY: usize = 22 * 4;

/// A `u64` or `u128` encoded in base 62, held on the stack (no allocation).
///
/// Dereferences to `str`; compares, orders and hashes as its text.
///
/// ```
/// let id = utilify_base62::encode_u64(1_000_000);
/// assert_eq!(id, "4C92");
/// assert_eq!(id.len(), 4);
/// assert_eq!(format!("{id:>6}"), "  4C92");
/// ```
#[derive(Clone, Copy)]
pub struct EncodedInt {
    buf: [u8; CAPACITY],
    len: u8,
}

impl EncodedInt {
    /// Encodes `value` with at least `min_digits` digits (at most 22).
    pub(crate) fn new(alphabet: &Alphabet, value: u128, min_digits: usize) -> EncodedInt {
        // Digits, least significant first; u64 arithmetic once it fits.
        let mut digits = [0u8; 22];
        let mut count = 0;
        let mut wide = value;
        while wide > u128::from(u64::MAX) && count < 22 {
            digits[count] = (wide % 62) as u8;
            wide /= 62;
            count += 1;
        }
        let mut narrow = u64::try_from(wide).unwrap_or(u64::MAX);
        while (narrow > 0 || count < min_digits) && count < 22 {
            digits[count] = (narrow % 62) as u8;
            narrow /= 62;
            count += 1;
        }
        let mut buf = [0u8; CAPACITY];
        let mut len = 0;
        for &digit in digits[..count].iter().rev() {
            let mut tmp = [0u8; 4];
            let bytes = alphabet.sym(digit).encode_utf8(&mut tmp).as_bytes();
            if let Some(dst) = buf.get_mut(len..len + bytes.len()) {
                dst.copy_from_slice(bytes);
                len += bytes.len();
            }
        }
        EncodedInt {
            buf,
            len: len as u8,
        }
    }

    /// The encoded text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Only whole UTF-8 encoded characters are ever written.
        core::str::from_utf8(self.as_bytes()).unwrap_or_default()
    }

    /// The encoded text as UTF-8 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or_default()
    }
}

impl Deref for EncodedInt {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for EncodedInt {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<[u8]> for EncodedInt {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl Borrow<str> for EncodedInt {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for EncodedInt {
    /// Writes the text, honouring width, fill and alignment.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl fmt::Debug for EncodedInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl PartialEq for EncodedInt {
    fn eq(&self, other: &EncodedInt) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for EncodedInt {}

impl PartialOrd for EncodedInt {
    fn partial_cmp(&self, other: &EncodedInt) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for EncodedInt {
    fn cmp(&self, other: &EncodedInt) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for EncodedInt {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq<str> for EncodedInt {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for EncodedInt {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<EncodedInt> for str {
    fn eq(&self, other: &EncodedInt) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<EncodedInt> for &str {
    fn eq(&self, other: &EncodedInt) -> bool {
        *self == other.as_str()
    }
}

#[cfg(feature = "alloc")]
impl From<EncodedInt> for alloc::string::String {
    fn from(e: EncodedInt) -> alloc::string::String {
        alloc::string::String::from(e.as_str())
    }
}

#[cfg(feature = "alloc")]
impl PartialEq<alloc::string::String> for EncodedInt {
    fn eq(&self, other: &alloc::string::String) -> bool {
        self.as_str() == other.as_str()
    }
}
