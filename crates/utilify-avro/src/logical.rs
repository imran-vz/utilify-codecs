//! Values of logical types (Avro 1.12 specification, "Logical Types").
//!
//! A [`Datum`](crate::Datum) holds the underlying type (the encoding is the
//! underlying type's); these helpers convert to and from the logical
//! values: [`Decimal`] (unscaled two's-complement integers with a scale),
//! [`Duration`] (months, days, milliseconds), and UUID text. `date`,
//! `time-*`, `timestamp-*` and `local-timestamp-*` are plain `int`s and
//! `long`s counted from the Unix epoch (or midnight) in the unit their name
//! says.

use core::fmt;
use core::str::FromStr;

use crate::prelude::*;

/// A `decimal` value (§ Logical Types, Decimal): the unscaled value as a
/// big-endian two's-complement integer, and the scale (`value = unscaled ×
/// 10^-scale`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Decimal {
    unscaled: Vec<u8>,
    scale: u32,
}

/// Why text or bytes are not a valid logical value.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogicalError {
    /// The text is not a decimal number with at most `scale` fraction
    /// digits.
    InvalidDecimal,
    /// The value does not fit in the `fixed` size.
    TooLarge,
    /// Not the canonical 8-4-4-4-12 hexadecimal UUID text (RFC 9562 § 4).
    InvalidUuid,
    /// A `duration` is exactly 12 bytes.
    InvalidDuration,
}

impl fmt::Display for LogicalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LogicalError::InvalidDecimal => "invalid decimal text",
            LogicalError::TooLarge => "the value does not fit",
            LogicalError::InvalidUuid => "invalid UUID text",
            LogicalError::InvalidDuration => "a duration is 12 bytes",
        })
    }
}

impl core::error::Error for LogicalError {}

impl Decimal {
    /// From the encoded bytes (of a `bytes` or `fixed` value) and the
    /// schema's scale. An empty slice is zero. O(1) besides the copy.
    pub fn from_bytes(unscaled: &[u8], scale: u32) -> Decimal {
        Decimal {
            unscaled: unscaled.to_vec(),
            scale,
        }
    }

    /// The unscaled value's two's-complement bytes. O(1).
    pub fn unscaled(&self) -> &[u8] {
        &self.unscaled
    }

    /// The scale. O(1).
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// The bytes for a `bytes` value: the minimal two's-complement form.
    /// O(n).
    pub fn to_bytes(&self) -> Vec<u8> {
        let b = &self.unscaled;
        let neg = b.first().is_some_and(|x| x & 0x80 != 0);
        let fill = if neg { 0xff } else { 0 };
        let mut i = 0;
        while i + 1 < b.len() && b[i] == fill && (b[i + 1] & 0x80 != 0) == neg {
            i += 1;
        }
        b[i..].to_vec()
    }

    /// The bytes for a `fixed` value of `size` bytes (sign-extended).
    /// O(size).
    pub fn to_fixed(&self, size: usize) -> Result<Vec<u8>, LogicalError> {
        let b = self.to_bytes();
        if b.len() > size {
            return Err(LogicalError::TooLarge);
        }
        let neg = b.first().is_some_and(|x| x & 0x80 != 0);
        let mut out = vec![if neg { 0xff } else { 0 }; size - b.len()];
        out.extend_from_slice(&b);
        Ok(out)
    }

    /// Parses decimal text (`-12.34`, `5`, `0.001`) at `scale`: the text
    /// may have at most `scale` fraction digits (fewer are padded).
    ///
    /// Cost: O(digits²).
    pub fn parse(text: &str, scale: u32) -> Result<Decimal, LogicalError> {
        let (neg, body) = match text.strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (int, frac) = body.split_once('.').unwrap_or((body, ""));
        if int.is_empty() && frac.is_empty()
            || !int.bytes().chain(frac.bytes()).all(|c| c.is_ascii_digit())
            || frac.len() > scale as usize
        {
            return Err(LogicalError::InvalidDecimal);
        }
        // Magnitude, little-endian base 256.
        let mut mag: Vec<u8> = Vec::new();
        let pad = scale as usize - frac.len();
        for d in int
            .bytes()
            .chain(frac.bytes())
            .chain(core::iter::repeat_n(b'0', pad))
        {
            let mut carry = u32::from(d - b'0');
            for x in mag.iter_mut() {
                let v = u32::from(*x) * 10 + carry;
                *x = v as u8;
                carry = v >> 8;
            }
            while carry > 0 {
                mag.push(carry as u8);
                carry >>= 8;
            }
        }
        // Two's complement, big-endian, with a sign byte.
        mag.push(0);
        if neg {
            let mut carry = 1u16;
            for x in mag.iter_mut() {
                let v = u16::from(!*x) + carry;
                *x = v as u8;
                carry = v >> 8;
            }
        }
        mag.reverse();
        let d = Decimal {
            unscaled: mag,
            scale,
        };
        Ok(Decimal {
            unscaled: d.to_bytes(),
            scale,
        })
    }
}

/// The exact decimal text (`-12.34`).
///
/// Cost: O(n²) in the byte length (a base conversion).
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.unscaled;
        let neg = b.first().is_some_and(|x| x & 0x80 != 0);
        // Magnitude, big-endian.
        let mut mag: Vec<u8> = b.clone();
        if neg {
            let mut carry = 1u16;
            for x in mag.iter_mut().rev() {
                let v = u16::from(!*x) + carry;
                *x = v as u8;
                carry = v >> 8;
            }
        }
        // Repeated division by 10.
        let mut digits: Vec<u8> = Vec::new();
        loop {
            let mut rem = 0u32;
            let mut nonzero = false;
            for x in mag.iter_mut() {
                let v = (rem << 8) | u32::from(*x);
                *x = (v / 10) as u8;
                rem = v % 10;
                nonzero |= *x != 0;
            }
            digits.push(b'0' + rem as u8);
            if !nonzero {
                break;
            }
        }
        let scale = self.scale as usize;
        while digits.len() <= scale {
            digits.push(b'0');
        }
        digits.reverse();
        let (int, frac) = digits.split_at(digits.len() - scale);
        let all_zero = digits.iter().all(|&d| d == b'0');
        if neg && !all_zero {
            f.write_str("-")?;
        }
        f.write_str(core::str::from_utf8(int).unwrap_or("0"))?;
        if !frac.is_empty() {
            f.write_str(".")?;
            f.write_str(core::str::from_utf8(frac).unwrap_or(""))?;
        }
        Ok(())
    }
}

/// A `duration` value (§ Logical Types, Duration): months, days and
/// milliseconds, each an unsigned 32-bit little-endian integer in a
/// `fixed` of 12 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Duration {
    /// Months.
    pub months: u32,
    /// Days.
    pub days: u32,
    /// Milliseconds.
    pub millis: u32,
}

impl Duration {
    /// From the 12 bytes of the `fixed` value. O(1).
    pub fn from_bytes(b: &[u8]) -> Result<Duration, LogicalError> {
        let b: &[u8; 12] = b.try_into().map_err(|_| LogicalError::InvalidDuration)?;
        let n = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Ok(Duration {
            months: n(0),
            days: n(4),
            millis: n(8),
        })
    }

    /// The 12 bytes of the `fixed` value. O(1).
    pub fn to_bytes(self) -> [u8; 12] {
        let mut out = [0u8; 12];
        out[..4].copy_from_slice(&self.months.to_le_bytes());
        out[4..8].copy_from_slice(&self.days.to_le_bytes());
        out[8..].copy_from_slice(&self.millis.to_le_bytes());
        out
    }
}

/// A UUID (§ Logical Types, UUID): text `string` values and `fixed(16)`
/// values convert through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Uuid(pub [u8; 16]);

/// The canonical text, lowercase (RFC 9562 § 4).
impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// Parses the canonical 8-4-4-4-12 text (either case).
impl FromStr for Uuid {
    type Err = LogicalError;
    fn from_str(s: &str) -> Result<Uuid, LogicalError> {
        let b = s.as_bytes();
        if b.len() != 36 {
            return Err(LogicalError::InvalidUuid);
        }
        let mut out = [0u8; 16];
        let mut j = 0;
        let mut i = 0;
        while i < 36 {
            if matches!(i, 8 | 13 | 18 | 23) {
                if b[i] != b'-' {
                    return Err(LogicalError::InvalidUuid);
                }
                i += 1;
                continue;
            }
            let h = |c: u8| match c {
                b'0'..=b'9' => Ok(c - b'0'),
                b'a'..=b'f' => Ok(c - b'a' + 10),
                b'A'..=b'F' => Ok(c - b'A' + 10),
                _ => Err(LogicalError::InvalidUuid),
            };
            out[j] = (h(b[i])? << 4) | h(b[i + 1])?;
            j += 1;
            i += 2;
        }
        Ok(Uuid(out))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn decimals() {
        // § Logical Types example: bytes 0x30 0x39 at scale 2 is 123.45.
        assert_eq!(Decimal::from_bytes(&[0x30, 0x39], 2).to_string(), "123.45");
        assert_eq!(Decimal::from_bytes(&[0xff], 0).to_string(), "-1");
        assert_eq!(Decimal::from_bytes(&[0xff, 0x38], 3).to_string(), "-0.200");
        assert_eq!(Decimal::from_bytes(&[], 2).to_string(), "0.00");
        for (t, sc) in [
            ("123.45", 2),
            ("-0.2", 3),
            ("0", 0),
            ("-128", 0),
            ("128", 0),
            ("99999999999999999999999.5", 1),
        ] {
            let d = Decimal::parse(t, sc).unwrap();
            let again = Decimal::from_bytes(d.unscaled(), sc);
            let expect = if t == "-0.2" {
                "-0.200".to_owned()
            } else {
                t.to_owned()
            };
            assert_eq!(again.to_string(), expect, "{t}");
        }
        assert_eq!(Decimal::parse("-128", 0).unwrap().to_bytes(), [0x80]);
        assert_eq!(Decimal::parse("128", 0).unwrap().to_bytes(), [0x00, 0x80]);
        assert_eq!(
            Decimal::parse("-1", 0).unwrap().to_fixed(3).unwrap(),
            [0xff, 0xff, 0xff]
        );
        assert!(Decimal::parse("1.234", 2).is_err());
        assert!(Decimal::parse("x", 2).is_err());
        assert!(Decimal::parse("70000", 0).unwrap().to_fixed(2).is_err());
    }

    #[test]
    fn durations_and_uuids() {
        let d = Duration {
            months: 1,
            days: 2,
            millis: 3,
        };
        assert_eq!(Duration::from_bytes(&d.to_bytes()).unwrap(), d);
        assert!(Duration::from_bytes(&[0; 11]).is_err());
        let u: Uuid = "123E4567-e89b-12d3-a456-426614174000".parse().unwrap();
        assert_eq!(u.to_string(), "123e4567-e89b-12d3-a456-426614174000");
        assert!(
            "123e4567e89b-12d3-a456-426614174000x"
                .parse::<Uuid>()
                .is_err()
        );
    }
}
