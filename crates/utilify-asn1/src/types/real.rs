//! REAL values (X.690 8.5, 11.3).

use alloc::borrow::Cow;
use alloc::vec::Vec;

use crate::error::{Error, ErrorKind, Result};

/// The form of a REAL value's encoding (X.690 8.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RealKind {
    /// Plus zero: no contents octets (8.5.2).
    PlusZero,
    /// Minus zero: special value `43` (8.5.3, 8.5.9).
    MinusZero,
    /// PLUS-INFINITY: special value `40` (8.5.9).
    PlusInfinity,
    /// MINUS-INFINITY: special value `41` (8.5.9).
    MinusInfinity,
    /// NOT-A-NUMBER: special value `42` (8.5.9).
    NotANumber,
    /// Binary encoding: sign × N × 2^F × B^E with B = 2, 8 or 16 (8.5.7).
    Binary,
    /// Decimal encoding: an ISO 6093 NR1, NR2 or NR3 number (8.5.8).
    Decimal,
}

/// A REAL value as its contents octets (X.690 8.5).
///
/// ```
/// use utilify_asn1::{Real, RealKind};
/// let r = Real::from_f64(0.15625); // 5 × 2^-5
/// assert_eq!(r.as_bytes(), &[0x80, 0xfb, 0x05]);
/// assert_eq!(r.kind(), RealKind::Binary);
/// assert_eq!(r.to_f64(), 0.15625);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Real<'a>(Cow<'a, [u8]>);

impl<'a> Real<'a> {
    /// A REAL from contents octets, checked against the basic rules (8.5).
    pub fn new(contents: impl Into<Cow<'a, [u8]>>) -> Result<Real<'a>> {
        let c = contents.into();
        check_real(&c, false).map_err(|(_, r)| Error::new(ErrorKind::InvalidValue, None, r))?;
        Ok(Real(c))
    }

    /// The canonical (CER and DER, 11.3.1) encoding of an `f64`: zero as no
    /// contents octets, minus zero, the infinities and NaN as special
    /// values, other values in base 2 with an odd mantissa and scale 0.
    #[must_use]
    pub fn from_f64(v: f64) -> Real<'static> {
        Real(Cow::Owned(encode_f64(v)))
    }

    /// The contents octets.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> Real<'static> {
        Real(Cow::Owned(self.0.into_owned()))
    }

    /// The encoding's form.
    #[must_use]
    pub fn kind(&self) -> RealKind {
        match self.0.first() {
            None => RealKind::PlusZero,
            Some(&f) if f & 0x80 != 0 => RealKind::Binary,
            Some(0x40) => RealKind::PlusInfinity,
            Some(0x41) => RealKind::MinusInfinity,
            Some(0x42) => RealKind::NotANumber,
            Some(0x43) => RealKind::MinusZero,
            Some(_) => RealKind::Decimal,
        }
    }

    /// The nearest `f64` (round half to even, with a single rounding),
    /// saturating to infinity or zero beyond the `f64` range. NaN for
    /// malformed contents.
    #[must_use]
    pub fn to_f64(&self) -> f64 {
        decode_f64(&self.0).unwrap_or(f64::NAN)
    }
}

impl From<f64> for Real<'static> {
    fn from(v: f64) -> Real<'static> {
        Real::from_f64(v)
    }
}

impl From<&Real<'_>> for f64 {
    fn from(r: &Real<'_>) -> f64 {
        r.to_f64()
    }
}

fn encode_f64(v: f64) -> Vec<u8> {
    if v.is_nan() {
        return alloc::vec![0x42];
    }
    if v.is_infinite() {
        return alloc::vec![if v > 0.0 { 0x40 } else { 0x41 }];
    }
    if v == 0.0 {
        return if v.is_sign_negative() {
            alloc::vec![0x43]
        } else {
            Vec::new()
        };
    }
    let bits = v.to_bits();
    let negative = bits >> 63 != 0;
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mut m, mut e) = if exp_bits == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), exp_bits - 1075)
    };
    let tz = m.trailing_zeros();
    m >>= tz;
    e += tz as i32;
    let exp = minimal_signed(i64::from(e));
    let mut out = Vec::with_capacity(1 + exp.len() + 8);
    out.push(0x80 | if negative { 0x40 } else { 0 } | (exp.len() as u8 - 1));
    out.extend_from_slice(&exp);
    let mant = m.to_be_bytes();
    let skip = mant.iter().take_while(|&&b| b == 0).count();
    out.extend_from_slice(&mant[skip..]);
    out
}

/// Two's complement in the fewest octets.
fn minimal_signed(v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let mut start = 0;
    while start + 1 < b.len()
        && ((b[start] == 0 && b[start + 1] & 0x80 == 0)
            || (b[start] == 0xff && b[start + 1] & 0x80 != 0))
    {
        start += 1;
    }
    b[start..].to_vec()
}

fn decode_f64(c: &[u8]) -> Option<f64> {
    let Some((&first, rest)) = c.split_first() else {
        return Some(0.0);
    };
    if first & 0x80 != 0 {
        let negative = first & 0x40 != 0;
        let log2_base: i64 = match (first >> 4) & 3 {
            0 => 1,
            1 => 3,
            2 => 4,
            _ => return None,
        };
        let scale = i64::from((first >> 2) & 3);
        let (exp, n) = match first & 3 {
            f @ 0..=2 => rest.split_at_checked(usize::from(f) + 1)?,
            _ => {
                let (&x, rest) = rest.split_first()?;
                rest.split_at_checked(usize::from(x))?
            }
        };
        // Exponent: two's complement of any length, saturated.
        let negative_exp = exp.first().is_some_and(|&b| b & 0x80 != 0);
        let significant = exp
            .iter()
            .position(|&b| b != if negative_exp { 0xff } else { 0 })
            .unwrap_or(exp.len());
        let e: i64 = if exp.len() - significant > 6 {
            if negative_exp { -(1 << 50) } else { 1 << 50 }
        } else {
            let mut v: i64 = if negative_exp { -1 } else { 0 };
            for &b in exp {
                v = (v << 8) | i64::from(b);
            }
            v
        };
        // Mantissa: keep the top 64 significant bits, folding the rest
        // into a sticky bit.
        let start = n.iter().position(|&b| b != 0)?;
        let n = &n[start..];
        let mut m: u64 = 0;
        let mut shift: i64 = 0;
        let mut sticky = false;
        for (i, &b) in n.iter().enumerate() {
            if i < 8 {
                m = (m << 8) | u64::from(b);
            } else {
                shift += 8;
                sticky |= b != 0;
            }
        }
        let k = scale + log2_base * e + shift;
        return Some(compose(negative, m, sticky, k));
    }
    match first {
        0x40 => return Some(f64::INFINITY),
        0x41 => return Some(f64::NEG_INFINITY),
        0x42 => return Some(f64::NAN),
        0x43 => return Some(-0.0),
        _ => {}
    }
    if first & 0xc0 != 0 {
        return None;
    }
    // Decimal: ISO 6093 text. Leading spaces, ',' as the decimal mark and
    // 'e' are mapped to Rust's float syntax, which parses exactly.
    let text = core::str::from_utf8(rest).ok()?;
    let text = text.trim_start_matches(' ');
    let mut buf = alloc::string::String::with_capacity(text.len());
    for ch in text.chars() {
        buf.push(if ch == ',' { '.' } else { ch });
    }
    buf.parse::<f64>().ok()
}

/// `(-1)^negative × (m + sticky ε) × 2^k` rounded once to the nearest `f64`.
fn compose(negative: bool, m: u64, sticky: bool, k: i64) -> f64 {
    let sign = if negative { -1.0 } else { 1.0 };
    if m == 0 {
        return sign * 0.0;
    }
    let lz = m.leading_zeros();
    let m = m << lz;
    let k = k.saturating_sub(i64::from(lz));
    // Value = m × 2^k with m in [2^63, 2^64): exponent of the leading bit.
    let lead = k.saturating_add(63);
    if lead > 1023 {
        return sign * f64::INFINITY;
    }
    // Number of low bits of m to drop: 11 for a normal result, more for a
    // subnormal one.
    let drop: i64 = if lead >= -1022 {
        11
    } else {
        11 + (-1022 - lead)
    };
    if drop > 64 {
        return sign * 0.0;
    }
    let drop = drop as u32;
    let wide = u128::from(m);
    let kept = (wide >> drop) as u64;
    let rem = wide & ((1u128 << drop) - 1);
    let half = 1u128 << (drop - 1);
    let round_up = rem > half || (rem == half && (sticky || kept & 1 == 1));
    let mut mant = kept + u64::from(round_up);
    let mut biased: i64 = if lead >= -1022 { lead + 1023 } else { 0 };
    if biased > 0 {
        if mant == 1 << 53 {
            mant >>= 1;
            biased += 1;
        }
        if biased >= 0x7ff {
            return sign * f64::INFINITY;
        }
        let bits = ((biased as u64) << 52) | (mant & ((1 << 52) - 1));
        sign * f64::from_bits(bits)
    } else {
        // Subnormal (a carry into bit 52 yields the smallest normal).
        sign * f64::from_bits(mant)
    }
}

/// REAL contents (X.690 8.5), and under the canonical rules their form
/// (11.3). `Err((true, reason))` for a malformed encoding,
/// `Err((false, reason))` for a valid one that is not canonical.
pub(crate) fn check_real(
    c: &[u8],
    canonical: bool,
) -> core::result::Result<(), (bool, &'static str)> {
    let malformed = |r| Err((true, r));
    let not_der = |r| Err((false, r));
    let Some((&first, rest)) = c.split_first() else {
        return Ok(()); // plus zero (8.5.2)
    };
    if first & 0x80 != 0 {
        // 8.5.7 binary encoding.
        let base = (first >> 4) & 3;
        if base == 3 {
            return malformed("REAL base bits 11 are reserved (8.5.7.2)");
        }
        let (exp, n) = match first & 3 {
            f @ 0..=2 => {
                let len = usize::from(f) + 1;
                if rest.len() < len {
                    return malformed("REAL exponent octets missing (8.5.7.4)");
                }
                rest.split_at(len)
            }
            _ => {
                let Some((&x, rest)) = rest.split_first() else {
                    return malformed("REAL exponent length octet missing (8.5.7.4 d)");
                };
                let x = usize::from(x);
                if x == 0 {
                    return malformed("REAL exponent length must be at least one (8.5.7.4 d)");
                }
                if rest.len() < x {
                    return malformed("REAL exponent octets missing (8.5.7.4 d)");
                }
                let (exp, n) = rest.split_at(x);
                if x > 1
                    && ((exp[0] == 0 && exp[1] & 0x80 == 0)
                        || (exp[0] == 0xff && exp[1] & 0x80 != 0))
                {
                    return malformed(
                        "REAL exponent's first nine bits all zeros or all ones (8.5.7.4 d)",
                    );
                }
                if canonical && x <= 3 {
                    return not_der(
                        "REAL exponent length octet used for a short exponent (11.3.1)",
                    );
                }
                (exp, n)
            }
        };
        if n.is_empty() {
            return malformed("REAL mantissa octets missing (8.5.7.5)");
        }
        if n.iter().all(|&b| b == 0) {
            return malformed(ZERO);
        }
        if canonical {
            if base != 0 {
                return not_der("REAL binary encoding must use base 2 (11.3.1)");
            }
            if first & 0x0c != 0 {
                return not_der("REAL scaling factor must be zero (11.3.1)");
            }
            if exp.len() > 1
                && ((exp[0] == 0 && exp[1] & 0x80 == 0) || (exp[0] == 0xff && exp[1] & 0x80 != 0))
            {
                return not_der("REAL exponent not in the fewest octets (11.3.1)");
            }
            if n[0] == 0 {
                return not_der("REAL mantissa not in the fewest octets (11.3.1)");
            }
            if n[n.len() - 1] & 1 == 0 {
                return not_der("REAL mantissa must be odd (11.3.1)");
            }
        }
        Ok(())
    } else if first & 0x40 != 0 {
        // 8.5.9 special values.
        if !rest.is_empty() {
            return malformed("REAL special value must be one contents octet (8.5.9)");
        }
        if first > 0x43 {
            return malformed("reserved REAL special value (8.5.9)");
        }
        Ok(())
    } else {
        // 8.5.8 decimal encoding.
        let form = first & 0x3f;
        if !(1..=3).contains(&form) {
            return malformed("reserved REAL decimal number representation (8.5.8)");
        }
        match iso6093(rest, form) {
            None => {
                return malformed(
                    "REAL decimal contents not in the indicated ISO 6093 form (8.5.8)",
                );
            }
            Some(Decimal { zero: true }) => return malformed(ZERO),
            Some(Decimal { zero: false }) => {}
        }
        if canonical && !(form == 3 && der_nr3_ok(rest)) {
            return not_der("REAL decimal encoding not in DER NR3 form (11.3.2)");
        }
        Ok(())
    }
}

/// X.690 8.5.2 / 8.5.3: a zero REAL has its own encodings, in BER too.
const ZERO: &str = "REAL zero must be encoded with no contents octets (plus zero, 8.5.2) or as the minus-zero special value (8.5.3)";

/// A syntactically valid ISO 6093 number.
struct Decimal {
    /// Every significand digit is zero.
    zero: bool,
}

/// ISO 6093 NR1 (`[sp]*[sign]digits`, clause 6.2), NR2 (`[sp]*[sign]`
/// digits with one decimal mark `.` or `,` and at least one digit, 7.2) and
/// NR3 (an NR2 significand, `E` or `e`, `[sign]digits`, 8.2, where a zero
/// exponent must have a plus sign, 8.3). `None` if `s` is not in `form`.
fn iso6093(s: &[u8], form: u8) -> Option<Decimal> {
    let mut p = s.iter().position(|&b| b != b' ').unwrap_or(s.len());
    if matches!(s.get(p), Some(b'+' | b'-')) {
        p += 1;
    }
    // Returns (digit count, all digits zero).
    let digits = |p: &mut usize| {
        let start = *p;
        while s.get(*p).is_some_and(u8::is_ascii_digit) {
            *p += 1;
        }
        (*p - start, s[start..*p].iter().all(|&d| d == b'0'))
    };
    let (mut n, mut zero) = digits(&mut p);
    if form == 1 {
        return (n > 0 && p == s.len()).then_some(Decimal { zero });
    }
    if !matches!(s.get(p), Some(b'.' | b',')) {
        return None;
    }
    p += 1;
    let (m, z) = digits(&mut p);
    n += m;
    zero &= z;
    if n == 0 {
        return None;
    }
    if form == 2 {
        return (p == s.len()).then_some(Decimal { zero });
    }
    if !matches!(s.get(p), Some(b'E' | b'e')) {
        return None;
    }
    p += 1;
    let sign = s.get(p).copied();
    if matches!(sign, Some(b'+' | b'-')) {
        p += 1;
    }
    let (e, exp_zero) = digits(&mut p);
    if e == 0 || p != s.len() || (exp_zero && sign != Some(b'+')) {
        return None;
    }
    Some(Decimal { zero })
}

/// X.690 11.3.2: `[-]` mantissa digits with neither the first nor the last
/// a zero, `.E`, then `+0` or an exponent with no plus sign and no leading
/// zero.
fn der_nr3_ok(s: &[u8]) -> bool {
    let s = s.strip_prefix(b"-").unwrap_or(s);
    let Some(dot) = s.iter().position(|&b| b == b'.') else {
        return false;
    };
    let (mantissa, rest) = s.split_at(dot);
    let Some(exp) = rest.strip_prefix(b".E") else {
        return false;
    };
    let mantissa_ok = mantissa
        .first()
        .is_some_and(|&d| (b'1'..=b'9').contains(&d))
        && mantissa.last().is_some_and(|&d| d != b'0')
        && mantissa.iter().all(u8::is_ascii_digit);
    let exp_digits = exp.strip_prefix(b"-").unwrap_or(exp);
    let exp_ok = exp == b"+0"
        || (exp_digits
            .first()
            .is_some_and(|&d| (b'1'..=b'9').contains(&d))
            && exp_digits.iter().all(u8::is_ascii_digit));
    mantissa_ok && exp_ok
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn f64_round_trips() {
        for v in [
            1.0,
            -1.0,
            0.1,
            1e300,
            -1e-300,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
            1.5e-310,
            core::f64::consts::PI,
        ] {
            let r = Real::from_f64(v);
            assert!(check_real(r.as_bytes(), true).is_ok(), "{v}");
            assert_eq!(r.to_f64().to_bits(), v.to_bits(), "{v}");
        }
        assert!(Real::from_f64(f64::NAN).to_f64().is_nan());
        assert_eq!(Real::from_f64(-0.0).as_bytes(), &[0x43]);
        assert!(Real::from_f64(0.0).as_bytes().is_empty());
    }

    #[test]
    fn rounding_and_saturation() {
        // 2^53 + 1 rounds to even (2^53); 2^53 + 3 rounds up.
        let r = Real::new(alloc::vec![0x80, 0x00, 0x20, 0, 0, 0, 0, 0, 1]).unwrap();
        assert_eq!(r.to_f64(), 9007199254740992.0);
        let r = Real::new(alloc::vec![0x80, 0x00, 0x20, 0, 0, 0, 0, 0, 3]).unwrap();
        assert_eq!(r.to_f64(), 9007199254740996.0);
        // Huge exponents saturate.
        let r = Real::new(alloc::vec![0x81, 0x7f, 0xff, 0x01]).unwrap();
        assert_eq!(r.to_f64(), f64::INFINITY);
        let r = Real::new(alloc::vec![0x81, 0x80, 0x00, 0x01]).unwrap();
        assert_eq!(r.to_f64(), 0.0);
        // Base 16, scale 1: 3 × 2^1 × 16^2 = 1536.
        let r = Real::new(alloc::vec![0xa4, 0x02, 0x03]).unwrap();
        assert_eq!(r.to_f64(), 1536.0);
        // Decimal NR3 with a comma.
        let r = Real::new(b"\x03 -1,5E+0".to_vec()).unwrap();
        assert_eq!(r.to_f64(), -1.5);
    }
}
