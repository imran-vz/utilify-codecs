//! Exact conversions between IEEE 754 binary16, binary32 and binary64
//! (RFC 8949 §3.3, §4.1, Appendix D).
//!
//! Widening is always exact. Narrowing returns `None` unless the narrower
//! format holds exactly the same value; for NaN, "the same" means that the
//! sign matches and zero-padding the narrower significand on the right gives
//! the wider one (§4.1), so NaN payloads survive a round trip.
//!
//! ```
//! use utilify_cbor::float::{f16_to_f64, f64_to_f16, f64_to_f32};
//!
//! assert_eq!(f16_to_f64(0x3e00), 1.5);
//! assert_eq!(f16_to_f64(0x0001), 5.960464477539063e-8);
//! assert_eq!(f64_to_f16(65504.0), Some(0x7bff));
//! assert_eq!(f64_to_f16(65505.0), None);
//! assert_eq!(f64_to_f32(100000.0), Some(0x47c3_5000));
//! assert_eq!(f64_to_f32(1.1), None);
//! ```

const F64_EXP_MASK: u64 = 0x7ff0_0000_0000_0000;
const F64_MANT_MASK: u64 = 0x000f_ffff_ffff_ffff;

/// The binary64 value of a binary16 bit pattern.
pub fn f16_to_f64(bits: u16) -> f64 {
    let sign = ((bits as u64) & 0x8000) << 48;
    let exp = ((bits >> 10) & 0x1f) as u64;
    let mant = (bits & 0x3ff) as u64;
    let out = if exp == 0x1f {
        // Infinity or NaN: payload shifted to the top of the significand.
        F64_EXP_MASK | (mant << 42)
    } else if exp != 0 {
        ((exp + 1023 - 15) << 52) | (mant << 42)
    } else if mant == 0 {
        0
    } else {
        // Subnormal: mant * 2^-24. Normalise so the leading bit is the
        // implicit bit 10.
        let shift = mant.leading_zeros() - 53;
        let m = mant << shift;
        let e = 1023 - 14 - shift as u64;
        (e << 52) | ((m & 0x3ff) << 42)
    };
    f64::from_bits(sign | out)
}

/// The binary64 value of a binary32 bit pattern.
pub fn f32_to_f64(bits: u32) -> f64 {
    let sign = ((bits as u64) & 0x8000_0000) << 32;
    let exp = ((bits >> 23) & 0xff) as u64;
    let mant = (bits & 0x7f_ffff) as u64;
    let out = if exp == 0xff {
        F64_EXP_MASK | (mant << 29)
    } else if exp != 0 {
        ((exp + 1023 - 127) << 52) | (mant << 29)
    } else if mant == 0 {
        0
    } else {
        // Subnormal: mant * 2^-149, normalised to the implicit bit 23.
        let shift = mant.leading_zeros() - 40;
        let m = mant << shift;
        let e = 1023 - 126 - shift as u64;
        (e << 52) | ((m & 0x7f_ffff) << 29)
    };
    f64::from_bits(sign | out)
}

/// Narrows a binary64 value to `bits` significand bits and `exp_bits`
/// exponent bits, if exact. Returns the narrow bit pattern.
fn narrow(x: f64, exp_bits: u32, mant_bits: u32) -> Option<u64> {
    let b = x.to_bits();
    let sign = (b >> 63) << (exp_bits + mant_bits);
    let exp = ((b & F64_EXP_MASK) >> 52) as i64;
    let mant = b & F64_MANT_MASK;
    let drop = 52 - mant_bits;
    let max_exp = (1u64 << exp_bits) - 1;
    if exp == 0x7ff {
        // Infinity / NaN.
        if mant & ((1u64 << drop) - 1) != 0 {
            return None;
        }
        return Some(sign | (max_exp << mant_bits) | (mant >> drop));
    }
    if exp == 0 {
        // Zero, or a binary64 subnormal (far below any narrower format).
        return if mant == 0 { Some(sign) } else { None };
    }
    let bias = (1i64 << (exp_bits - 1)) - 1;
    let e = exp - 1023; // unbiased
    if e > bias {
        return None;
    }
    if e >= 1 - bias {
        if mant & ((1u64 << drop) - 1) != 0 {
            return None;
        }
        return Some(sign | (((e + bias) as u64) << mant_bits) | (mant >> drop));
    }
    // Subnormal in the narrow format: value = k * 2^(1 - bias - mant_bits).
    let shift = (1 - bias - e) as u32 + drop; // bits to drop from the full significand
    if shift > 53 {
        return None;
    }
    let full = mant | (1u64 << 52);
    if full & ((1u64 << shift) - 1) != 0 {
        return None;
    }
    Some(sign | (full >> shift))
}

/// The binary16 bit pattern with exactly the value of `x`, if there is one.
pub fn f64_to_f16(x: f64) -> Option<u16> {
    narrow(x, 5, 10).map(|b| b as u16)
}

/// The binary32 bit pattern with exactly the value of `x`, if there is one.
pub fn f64_to_f32(x: f64) -> Option<u32> {
    narrow(x, 8, 23).map(|b| b as u32)
}

/// The binary16 bit pattern with exactly the value of the binary32 value
/// `bits`, if there is one.
pub fn f32_to_f16(bits: u32) -> Option<u16> {
    f64_to_f16(f32_to_f64(bits))
}

/// The shortest encoding of `x` that preserves it (§4.1): `(2, half)`,
/// `(4, single)` or `(8, double)` with the bit pattern.
#[cfg(feature = "alloc")]
pub(crate) fn shortest(x: f64) -> (u8, u64) {
    if let Some(h) = f64_to_f16(x) {
        (2, h as u64)
    } else if let Some(s) = f64_to_f32(x) {
        (4, s as u64)
    } else {
        (8, x.to_bits())
    }
}
