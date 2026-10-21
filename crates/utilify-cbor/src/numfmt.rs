//! ECMAScript `Number::toString` (ECMA-262 §6.1.6.1.20) for finite values,
//! the number syntax RFC 8949 Appendix A uses in diagnostic notation.

use alloc::string::String;
use core::fmt::Write;

/// Appends the ECMAScript string of the finite number `x` to `out`.
pub(crate) fn push_js_number(out: &mut String, x: f64) {
    if x == 0.0 {
        out.push('0');
        return;
    }
    if x < 0.0 {
        out.push('-');
    }
    // Rust's `{:e}` gives the shortest digits that round-trip, as
    // ECMA-262 requires: "d[.ddd]e[-]x".
    let mut sci = String::new();
    let _ = write!(sci, "{:e}", if x < 0.0 { -x } else { x });
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let e: i32 = exp.parse().unwrap_or(0);
    break_tie(&mut digits, if x < 0.0 { -x } else { x });
    let k = digits.len() as i32;
    let n = e + 1;
    if k <= n && n <= 21 {
        out.push_str(&digits);
        for _ in 0..n - k {
            out.push('0');
        }
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        for _ in 0..-n {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let _ = write!(
            out,
            "e{}{}",
            if n - 1 < 0 { '-' } else { '+' },
            (n - 1).abs()
        );
    }
}

/// ECMA-262 asks for the shortest digits closest to the value and, when
/// the value lies exactly halfway between two such candidates, the one
/// with an even last digit. Rust's shortest formatting does not specify
/// ties, so check for one: the exact decimal expansion of `x` then has one
/// more digit than `digits`, a 5.
fn break_tie(digits: &mut String, x: f64) {
    let k = digits.len();
    let mut probe = String::new();
    let _ = write!(probe, "{:.*e}", k, x);
    let (m, _) = probe.split_once('e').unwrap_or((&probe, ""));
    if !m.ends_with('5') {
        return;
    }
    // The exact expansion (a binary64 value has at most 767 significant
    // decimal digits).
    let mut exact = String::new();
    let _ = write!(exact, "{:.770e}", x);
    let (m, _) = exact.split_once('e').unwrap_or((&exact, ""));
    let exact_digits: String = m.chars().filter(|c| *c != '.').collect();
    let exact_digits = exact_digits.trim_end_matches('0');
    if exact_digits.len() != k + 1 || !exact_digits.ends_with('5') {
        return;
    }
    // Halfway between `low` (the first k digits) and `low + 1`: take the
    // even one, if it round-trips.
    let low = &exact_digits[..k];
    let last = low.as_bytes()[k - 1] - b'0';
    let mut out: alloc::vec::Vec<u8> = low.bytes().collect();
    if last % 2 == 1 {
        // Increment (last digit odd, so no carry past it).
        out[k - 1] += 1;
    }
    let Ok(candidate) = core::str::from_utf8(&out) else {
        return;
    };
    // Only if it round-trips (near a power of two, one side may not).
    let mut sci = String::new();
    let _ = write!(sci, "{:e}", x);
    let exp = sci.split_once('e').map_or("0", |(_, e)| e);
    let mut text = String::new();
    let _ = write!(text, "{}.{}e{}", &candidate[..1], &candidate[1..], exp);
    if text.parse::<f64>().ok() == Some(x) {
        *digits = String::from(candidate);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;

    fn js(x: f64) -> String {
        let mut s = String::new();
        push_js_number(&mut s, x);
        s
    }

    #[test]
    fn ecmascript_examples() {
        for (x, s) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (1.5, "1.5"),
            (-4.1, "-4.1"),
            (100000.0, "100000"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e300, "1e+300"),
            (1.0e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (0.0000015, "0.0000015"),
            (5.960464477539063e-8, "5.960464477539063e-8"),
            (0.00006103515625, "0.00006103515625"),
            (65504.0, "65504"),
            (3.4028234663852886e38, "3.4028234663852886e+38"),
            (f64::MAX, "1.7976931348623157e+308"),
            (f64::from_bits(1), "5e-324"),
            (0.1, "0.1"),
            (1.1, "1.1"),
        ] {
            assert_eq!(js(x), s, "{x:e}");
        }
    }

    #[cfg(feature = "utilify-js-json")]
    #[test]
    fn agrees_with_utilify_js_json() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..200_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let x = f64::from_bits(state);
            if x.is_finite() {
                assert_eq!(js(x), utilify_js_json::number_to_string(x), "{x:e}");
            }
        }
    }
}
