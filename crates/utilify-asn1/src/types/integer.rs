//! INTEGER and ENUMERATED values (X.690 8.3, 8.4).

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::check;
use crate::error::{Error, ErrorKind, Result};

/// A two's complement INTEGER or ENUMERATED value of any size (X.690
/// 8.3.3), as its contents octets in the fewest octets (8.3.2).
///
/// Decoded values borrow the input; values built with `From` own their
/// octets.
///
/// ```
/// use utilify_asn1::Integer;
/// let i = Integer::from(-129i32);
/// assert_eq!(i.as_bytes(), &[0xff, 0x7f]);
/// assert_eq!(i64::try_from(&i), Ok(-129));
/// assert_eq!(i.to_string(), "-129");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Integer<'a>(Cow<'a, [u8]>);

impl<'a> Integer<'a> {
    /// The value from contents octets, which must be a valid INTEGER
    /// encoding (at least one octet, minimal; 8.3.1, 8.3.2).
    pub fn new(contents: impl Into<Cow<'a, [u8]>>) -> Result<Integer<'a>> {
        let contents = contents.into();
        check::check_integer(&contents).map_err(|v| Error::new(v.kind, None, v.reason))?;
        Ok(Integer(contents))
    }

    /// The value of big-endian two's complement octets of any length
    /// (leading sign octets are removed; empty input is zero).
    #[must_use]
    pub fn from_signed_bytes(bytes: &[u8]) -> Integer<'static> {
        let mut start = 0;
        while bytes.len() - start > 1
            && ((bytes[start] == 0 && bytes[start + 1] & 0x80 == 0)
                || (bytes[start] == 0xff && bytes[start + 1] & 0x80 != 0))
        {
            start += 1;
        }
        if bytes.is_empty() {
            return Integer(Cow::Owned(alloc::vec![0]));
        }
        Integer(Cow::Owned(bytes[start..].to_vec()))
    }

    /// The non-negative value of big-endian unsigned octets of any length.
    #[must_use]
    pub fn from_unsigned_bytes(bytes: &[u8]) -> Integer<'static> {
        let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
        let digits = &bytes[start..];
        let mut out = Vec::with_capacity(digits.len() + 1);
        if digits.first().is_none_or(|&b| b & 0x80 != 0) {
            out.push(0);
        }
        out.extend_from_slice(digits);
        Integer(Cow::Owned(out))
    }

    /// The value with the given sign and big-endian magnitude.
    #[must_use]
    pub fn from_sign_magnitude(negative: bool, magnitude: &[u8]) -> Integer<'static> {
        let pos = Integer::from_unsigned_bytes(magnitude);
        if !negative || pos.as_bytes().iter().all(|&b| b == 0) {
            return pos;
        }
        // Two's complement negation of the (sign-extended) magnitude.
        let mut v: Vec<u8> = pos.0.iter().map(|b| !b).collect();
        for b in v.iter_mut().rev() {
            let (x, carry) = b.overflowing_add(1);
            *b = x;
            if !carry {
                break;
            }
        }
        Integer::from_signed_bytes(&v)
    }

    /// Parse the text [`Display`](fmt::Display) produces: optional `-`,
    /// then decimal digits (at most [`Integer::MAX_DECIMAL_DIGITS`]) or
    /// `0x` and hexadecimal digits (any length; linear).
    pub fn parse_text(text: &str) -> Result<Integer<'static>> {
        let bad = || Error::new(ErrorKind::InvalidInput, None, "not an integer");
        let (negative, rest) = match text.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, text),
        };
        let mut mag: Vec<u8> = Vec::new();
        if let Some(hex) = rest.strip_prefix("0x") {
            if hex.is_empty() {
                return Err(bad());
            }
            let digits: Vec<u8> = hex
                .bytes()
                .map(|c| (c as char).to_digit(16).map(|d| d as u8))
                .collect::<Option<_>>()
                .ok_or_else(bad)?;
            let odd = digits.len() % 2;
            if odd == 1 {
                mag.push(digits[0]);
            }
            for p in digits[odd..].chunks(2) {
                mag.push((p[0] << 4) | p[1]);
            }
        } else {
            if rest.is_empty() || !rest.bytes().all(|c| c.is_ascii_digit()) {
                return Err(bad());
            }
            if rest.len() > Integer::MAX_DECIMAL_DIGITS {
                return Err(Error::new(
                    ErrorKind::LengthLimit,
                    None,
                    "decimal integer text too long (quadratic conversion)",
                ));
            }
            // Little-endian base-256 accumulation.
            let mut le: Vec<u8> = Vec::new();
            for d in rest.bytes() {
                let mut carry = u32::from(d - b'0');
                for b in le.iter_mut() {
                    let v = u32::from(*b) * 10 + carry;
                    *b = v as u8;
                    carry = v >> 8;
                }
                while carry > 0 {
                    le.push(carry as u8);
                    carry >>= 8;
                }
            }
            le.reverse();
            mag = le;
        }
        Ok(Integer::from_sign_magnitude(negative, &mag))
    }

    /// The longest decimal text [`Integer::parse_text`] accepts (more than
    /// [`Display`](fmt::Display) writes for [`Integer::MAX_DECIMAL_BITS`]).
    pub const MAX_DECIMAL_DIGITS: usize = 1024;

    /// The contents octets.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> Integer<'static> {
        Integer(Cow::Owned(self.0.into_owned()))
    }

    /// `true` if the value is negative.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        self.0.first().is_some_and(|&b| b & 0x80 != 0)
    }

    /// The magnitude as big-endian unsigned octets without leading zeros
    /// (empty for zero).
    #[must_use]
    pub fn magnitude(&self) -> Vec<u8> {
        let mut mag: Vec<u8> = if self.is_negative() {
            let mut m: Vec<u8> = self.0.iter().map(|b| !b).collect();
            for b in m.iter_mut().rev() {
                let (v, carry) = b.overflowing_add(1);
                *b = v;
                if !carry {
                    break;
                }
            }
            m
        } else {
            self.0.to_vec()
        };
        let start = mag.iter().position(|&b| b != 0).unwrap_or(mag.len());
        mag.drain(..start);
        mag
    }

    /// The value as `i128`, if it fits.
    #[must_use]
    pub fn to_i128(&self) -> Option<i128> {
        let b = &self.0;
        if b.is_empty() || b.len() > 16 {
            return None;
        }
        let mut v: i128 = if self.is_negative() { -1 } else { 0 };
        for &x in b.iter() {
            v = (v << 8) | i128::from(x);
        }
        Some(v)
    }

    /// The value as `u128`, if it is non-negative and fits.
    #[must_use]
    pub fn to_u128(&self) -> Option<u128> {
        if self.is_negative() {
            return None;
        }
        let b = &self.0;
        let b = if b.len() == 17 && b[0] == 0 {
            &b[1..]
        } else {
            &b[..]
        };
        if b.len() > 16 {
            return None;
        }
        Some(b.iter().fold(0u128, |v, &x| (v << 8) | u128::from(x)))
    }

    /// The value as `i64`, if it fits.
    #[must_use]
    pub fn to_i64(&self) -> Option<i64> {
        self.to_i128().and_then(|v| i64::try_from(v).ok())
    }

    /// The value as `u64`, if it is non-negative and fits.
    #[must_use]
    pub fn to_u64(&self) -> Option<u64> {
        self.to_u128().and_then(|v| u64::try_from(v).ok())
    }

    /// The value in decimal, of any size. Takes time quadratic in the
    /// length; [`Display`](fmt::Display) switches to hexadecimal above
    /// [`Integer::MAX_DECIMAL_BITS`] to stay linear.
    #[must_use]
    pub fn to_decimal(&self) -> String {
        if let Some(v) = self.to_i128() {
            return v.to_string();
        }
        let digits = bytes_to_decimal(&self.magnitude());
        if self.is_negative() {
            alloc::format!("-{digits}")
        } else {
            digits
        }
    }

    /// Values up to this many bits are displayed in decimal, larger ones in
    /// hexadecimal (`0x…` or `-0x…`).
    pub const MAX_DECIMAL_BITS: usize = 1024;
}

impl fmt::Display for Integer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.len() * 8 <= Integer::MAX_DECIMAL_BITS + 8 {
            return f.write_str(&self.to_decimal());
        }
        let mag = self.magnitude();
        if self.is_negative() {
            f.write_str("-")?;
        }
        f.write_str("0x")?;
        for (i, b) in mag.iter().enumerate() {
            if i == 0 {
                write!(f, "{b:x}")?;
            } else {
                write!(f, "{b:02x}")?;
            }
        }
        Ok(())
    }
}

macro_rules! from_signed {
    ($($t:ty),*) => {$(
        impl From<$t> for Integer<'static> {
            fn from(v: $t) -> Integer<'static> {
                Integer::from_signed_bytes(&v.to_be_bytes())
            }
        }
        impl TryFrom<&Integer<'_>> for $t {
            type Error = Error;
            fn try_from(i: &Integer<'_>) -> Result<$t> {
                i.to_i128()
                    .and_then(|v| <$t>::try_from(v).ok())
                    .ok_or(Error::new(ErrorKind::InvalidValue, None, concat!("INTEGER out of range for ", stringify!($t))))
            }
        }
        impl TryFrom<Integer<'_>> for $t {
            type Error = Error;
            fn try_from(i: Integer<'_>) -> Result<$t> {
                <$t>::try_from(&i)
            }
        }
    )*};
}

macro_rules! from_unsigned {
    ($($t:ty),*) => {$(
        impl From<$t> for Integer<'static> {
            fn from(v: $t) -> Integer<'static> {
                Integer::from_unsigned_bytes(&v.to_be_bytes())
            }
        }
        impl TryFrom<&Integer<'_>> for $t {
            type Error = Error;
            fn try_from(i: &Integer<'_>) -> Result<$t> {
                i.to_u128()
                    .and_then(|v| <$t>::try_from(v).ok())
                    .ok_or(Error::new(ErrorKind::InvalidValue, None, concat!("INTEGER out of range for ", stringify!($t))))
            }
        }
        impl TryFrom<Integer<'_>> for $t {
            type Error = Error;
            fn try_from(i: Integer<'_>) -> Result<$t> {
                <$t>::try_from(&i)
            }
        }
    )*};
}

from_signed!(i8, i16, i32, i64, i128, isize);
from_unsigned!(u8, u16, u32, u64, u128, usize);

impl AsRef<[u8]> for Integer<'_> {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Big-endian unsigned bytes to decimal. Quadratic; callers bound sizes.
pub(crate) fn bytes_to_decimal(bytes: &[u8]) -> String {
    limbs_to_string(&to_limbs(bytes))
}

const LIMB_BASE: u64 = 1_000_000_000;

/// Big-endian bytes to little-endian limbs in base 10^9.
fn to_limbs(bytes: &[u8]) -> Vec<u32> {
    let mut limbs: Vec<u32> = Vec::new();
    for &b in bytes {
        let mut carry = u64::from(b);
        for limb in limbs.iter_mut() {
            let v = (u64::from(*limb) << 8) + carry;
            *limb = (v % LIMB_BASE) as u32;
            carry = v / LIMB_BASE;
        }
        while carry > 0 {
            limbs.push((carry % LIMB_BASE) as u32);
            carry /= LIMB_BASE;
        }
    }
    limbs
}

fn limbs_to_string(limbs: &[u32]) -> String {
    use core::fmt::Write as _;
    let mut limbs = limbs;
    while let Some((&0, rest)) = limbs.split_last() {
        limbs = rest;
    }
    let Some((last, rest)) = limbs.split_last() else {
        return "0".into();
    };
    let mut s = last.to_string();
    for limb in rest.iter().rev() {
        let _ = write!(s, "{limb:09}");
    }
    s
}
