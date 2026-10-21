//! Exhaustive tests of the binary16 conversions (RFC 8949 §3.3, §4.1,
//! Appendix D).
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::HashMap;

use utilify_cbor::float::{f16_to_f64, f32_to_f16, f32_to_f64, f64_to_f16, f64_to_f32};
use utilify_cbor::{Value, decode, encode};

/// RFC 8949 Appendix D, Figure 3 (the C decoder), transcribed.
fn appendix_d(half: u16) -> f64 {
    let exp = (half >> 10) & 0x1f;
    let mant = (half & 0x3ff) as f64;
    let val = if exp == 0 {
        mant * 2f64.powi(-24)
    } else if exp != 31 {
        (mant + 1024.0) * 2f64.powi(exp as i32 - 25)
    } else if mant == 0.0 {
        f64::INFINITY
    } else {
        f64::NAN
    };
    if half & 0x8000 != 0 { -val } else { val }
}

#[test]
fn every_half_widens_like_appendix_d() {
    for h in 0..=u16::MAX {
        let f = f16_to_f64(h);
        let r = appendix_d(h);
        if r.is_nan() {
            assert!(f.is_nan(), "{h:04x}");
            // The payload is the binary16 significand, zero-padded (§4.1).
            let expect = ((h as u64 & 0x8000) << 48) | (0x7ff << 52) | ((h as u64 & 0x3ff) << 42);
            assert_eq!(f.to_bits(), expect, "{h:04x}");
        } else {
            assert_eq!(f.to_bits(), r.to_bits(), "{h:04x}");
        }
    }
}

#[test]
fn every_half_narrows_back_exactly() {
    for h in 0..=u16::MAX {
        let f = f16_to_f64(h);
        assert_eq!(f64_to_f16(f), Some(h), "{h:04x}");
        // Through binary32 as well.
        let s = f64_to_f32(f).expect("every binary16 value is a binary32 value");
        assert_eq!(f32_to_f64(s).to_bits(), f.to_bits(), "{h:04x}");
        assert_eq!(f32_to_f16(s), Some(h), "{h:04x}");
        // And the encoder picks binary16 for it.
        let enc = encode(&Value::Float(f));
        assert_eq!(enc, [0xf9, (h >> 8) as u8, h as u8], "{h:04x}");
        assert_eq!(decode(&enc).unwrap(), Value::Float(f));
    }
}

#[test]
fn neighbours_of_halves_are_not_halves() {
    let halves: HashMap<u64, u16> = (0..=u16::MAX)
        .map(|h| (f16_to_f64(h).to_bits(), h))
        .collect();
    assert_eq!(halves.len(), 65536);
    for h in 0..=u16::MAX {
        let f = f16_to_f64(h);
        if f.is_nan() {
            // Any nonzero bit below the binary16 significand breaks exactness.
            for bit in 0..42 {
                assert_eq!(
                    f64_to_f16(f64::from_bits(f.to_bits() | 1 << bit)),
                    None,
                    "{h:04x} bit {bit}"
                );
            }
            continue;
        }
        for d in [1u64, 2, 1 << 20, 1 << 41] {
            for b in [f.to_bits().wrapping_add(d), f.to_bits().wrapping_sub(d)] {
                let got = f64_to_f16(f64::from_bits(b));
                assert_eq!(got, halves.get(&b).copied(), "{h:04x} ± {d}");
            }
        }
    }
}

#[test]
fn narrowing_agrees_with_a_lookup_table() {
    let halves: HashMap<u64, u16> = (0..=u16::MAX)
        .map(|h| (f16_to_f64(h).to_bits(), h))
        .collect();
    // xorshift64*
    let mut s: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        s.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };
    for _ in 0..2_000_000 {
        let r = next();
        // Half the time, a value near the binary16 grid.
        let bits = if r & 1 == 0 {
            let h = (r >> 1) as u16;
            let base = f16_to_f64(h).to_bits();
            base ^ ((r >> 17) & ((1 << ((r >> 40) % 44)) - 1))
        } else {
            r
        };
        assert_eq!(
            f64_to_f16(f64::from_bits(bits)),
            halves.get(&bits).copied(),
            "{bits:016x}"
        );
    }
}

#[test]
fn single_precision_agrees_with_casts() {
    let mut s: u64 = 0x1234_5678_9abc_def1;
    let mut next = || {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        s.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };
    for i in 0..2_000_000u64 {
        let r = next();
        let b = r as u32;
        let f = f32::from_bits(b);
        let w = f32_to_f64(b);
        if f.is_nan() {
            assert!(w.is_nan());
            assert_eq!(
                w.to_bits(),
                ((b as u64 & 0x8000_0000) << 32) | (0x7ff << 52) | ((b as u64 & 0x7f_ffff) << 29)
            );
        } else {
            assert_eq!(w.to_bits(), (f as f64).to_bits(), "{b:08x}");
        }
        assert_eq!(f64_to_f32(w), Some(b), "{b:08x}");
        // A random double is a single exactly when the cast round-trips.
        let x = f64::from_bits(if i % 2 == 0 {
            r
        } else {
            w.to_bits() ^ (r >> 40 & 0xfff)
        });
        if !x.is_nan() {
            let exact = (x as f32) as f64 == x
                && !(x == 0.0 && (x as f32).is_sign_negative() != x.is_sign_negative());
            assert_eq!(f64_to_f32(x).is_some(), exact, "{:016x}", x.to_bits());
            if let Some(s) = f64_to_f32(x) {
                assert_eq!(f32::from_bits(s).to_bits(), (x as f32).to_bits());
            }
        }
    }
}
