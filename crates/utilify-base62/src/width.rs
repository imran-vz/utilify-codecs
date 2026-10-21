//! Exact fixed widths: `w(n) = min { w : 62^w ≥ 256^n }`.
//!
//! For `n ≥ 1`, `62^w = 256^n` is impossible (31 divides 62), so
//! `w(n) = ⌊n·K⌋ + 1` with `K = log_62(256) = 8 / log2(62)`.
//!
//! `⌊n·K⌋` is computed in constant time from `K_LO = ⌊K · 2^190⌋`:
//! `0 ≤ n·K − n·K_LO/2^190 < n·2^-190 < 2^-126` for `n < 2^64`. The
//! continued fraction of `K` shows that no `n < 2^64` comes within
//! `2^-66` of an integer: the best approximations are the convergent
//! denominators, and the last one below `2^64`, `q = 5_795_314_259_739_611_067`
//! (the next is `43_808_819_690_104_084_673 > 2^64`), has
//! `|q·K − p| ≈ 2.138 · 10^-20 ≈ 2^-65.34 > 2^-66`. Since the truncation error is
//! below that margin, truncating never crosses an integer and the floor is
//! exact for every `u64` (checked against 400-digit arithmetic by
//! `tools/base62/gen-fixtures.py`, including every convergent denominator).

/// `⌊K · 2^190⌋` as three 64-bit limbs, most significant first, for
/// `K = 8 / log2(62) = 1.3435902316563355…`.
const K_LIMBS: [u64; 3] = [
    0x55fd_61e2_0c18_fc82,
    0xba79_bcbb_c08e_fa5e,
    0x1a15_4147_befd_77de,
];

/// `⌊n · K⌋`, exact for every `n` (see the module documentation).
fn floor_nk(n: u64) -> u128 {
    let n = u128::from(n);
    let [k2, k1, k0] = K_LIMBS.map(u128::from);
    // n · K_LO = t2 · 2^128 + (lower 128 bits); each step fits in u128:
    // (2^64 − 1)^2 + 2^64 < 2^128.
    let t0 = n * k0;
    let t1 = n * k1 + (t0 >> 64);
    let t2 = n * k2 + (t1 >> 64);
    // ⌊n · K_LO / 2^190⌋ = ⌊t2 / 2^62⌋: the lower bits add less than one
    // unit of t2.
    t2 >> 62
}

/// Number of symbols for `n` bytes under `FixedWidth`, or `None` if it does
/// not fit in `usize`.
pub(crate) fn width(n: usize) -> Option<usize> {
    if n == 0 {
        return Some(0);
    }
    let n = u64::try_from(n).ok()?;
    usize::try_from(floor_nk(n) + 1).ok()
}

/// The byte length `n` with `width(n) == symbols`, if there is one.
#[cfg(feature = "alloc")]
pub(crate) fn byte_len(symbols: usize) -> Option<usize> {
    if symbols == 0 {
        return Some(0);
    }
    // n·K < d < n·K + 1 gives d/K − 1/K < n < d/K, so n = ⌊d/K⌋ when n
    // exists. `d · 0.744…` truncated is ⌊d/K⌋ or one less; both candidates
    // are checked with the exact `width`.
    let d = u64::try_from(symbols).ok()?;
    let estimate = usize::try_from(floor_nk_inverse(d)).ok()?;
    [estimate, estimate.wrapping_add(1)]
        .into_iter()
        .find(|&n| n >= 1 && width(n) == Some(symbols))
}

/// `⌊d · ⌊2^126 / K⌋ / 2^126⌋`, which is `⌊d/K⌋` or `⌊d/K⌋ − 1`.
#[cfg(feature = "alloc")]
fn floor_nk_inverse(d: u64) -> u128 {
    /// `⌊2^126 / K⌋` (`1/K = log_256(62) = 0.7442708…`).
    const INV_K_LO: u128 = 0x2fa2_31ac_d89a_9caa_8868_f1fc_07de_38a2;
    let lo = INV_K_LO & u128::from(u64::MAX);
    let hi = INV_K_LO >> 64;
    let a = u128::from(d) * lo;
    let b = u128::from(d) * hi;
    // b < 2^126 and a >> 64 < 2^64, so the sum fits.
    (b + (a >> 64)) >> 62
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_widths() {
        let expected = [0, 2, 3, 5, 6, 7, 9, 10, 11, 13, 14];
        for (n, &w) in expected.iter().enumerate() {
            assert_eq!(width(n), Some(w), "n = {n}");
        }
        assert_eq!(width(16), Some(22));
        assert_eq!(width(20), Some(27));
    }

    /// The closest approach of n·K to an integer below 2^64: the convergent
    /// denominator q with q·K = p − 2.14e-20, so ⌊q·K⌋ = p − 1.
    #[test]
    fn hardest_convergent() {
        let q: u64 = 5_795_314_259_739_611_067;
        // p = round(q·K) = 7_786_527_628_764_808_736 (gen-fixtures.py).
        assert_eq!(floor_nk(q), 7_786_527_628_764_808_735);
        assert_eq!(floor_nk(u64::MAX), 24_784_865_143_300_551_177);
    }

    #[cfg(feature = "alloc")]
    #[test]
    fn inverse_is_consistent() {
        let mut last = 0;
        for n in 1..20_000usize {
            let w = width(n).unwrap_or_default();
            assert!(w > last);
            for d in last + 1..w {
                assert_eq!(byte_len(d), None);
            }
            assert_eq!(byte_len(w), Some(n));
            last = w;
        }
    }

    #[cfg(feature = "alloc")]
    #[test]
    fn extremes_are_constant_time() {
        let _ = width(usize::MAX);
        let _ = byte_len(usize::MAX);
        let _ = byte_len(usize::MAX / 2);
    }
}
