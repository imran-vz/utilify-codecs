//! Exact integers from JSON number tokens (RFC 8259 § 6). JSON numbers
//! are often read as `f64`, which cannot tell `9223372036854775807` from
//! `2^63`; `int` and `long` defaults and values, `fixed` sizes and
//! `decimal` attributes are checked against the token instead.

/// The exact value of a JSON number token (RFC 8259 § 6 syntax) if it is
/// an integer in `min..=max`: `1.0`, `1e2` and `0.001e3` are integers,
/// `1.00000000000000000001` is not. Works on the token's digits and
/// exponent without expanding them, in time linear in the token.
pub(crate) fn exact_integer(token: &str, min: i64, max: i64) -> Option<i64> {
    let (neg, body) = match token.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, token),
    };
    let (mantissa, exp) = match body.find(['e', 'E']) {
        Some(p) => (&body[..p], Some(&body[p + 1..])),
        None => (body, None),
    };
    let (int, frac) = match mantissa.find('.') {
        Some(p) => (&mantissa[..p], &mantissa[p + 1..]),
        None => (mantissa, ""),
    };
    let all_digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    if int.is_empty() || !all_digits(int) || !all_digits(frac) {
        return None;
    }
    // The exponent, saturating far beyond any token length (so saturation
    // never changes the answer).
    const CAP: i128 = 1 << 100;
    let exp = exp.unwrap_or("0");
    let (eneg, edigits) = match exp.as_bytes().first() {
        Some(b'-') => (true, &exp[1..]),
        Some(b'+') => (false, &exp[1..]),
        _ => (false, exp),
    };
    if edigits.is_empty() || !all_digits(edigits) {
        return None;
    }
    let mut e: i128 = 0;
    for c in edigits.bytes() {
        e = (e * 10 + i128::from(c - b'0')).min(CAP);
    }
    if eneg {
        e = -e;
    }
    // value = D × 10^(e - frac.len()), D = the digits of int then frac.
    // Significant digits: strip leading and trailing zeros of D.
    let digits = || int.bytes().chain(frac.bytes());
    let total = int.len() + frac.len();
    let Some(lead) = digits().position(|d| d != b'0') else {
        return (min <= 0 && 0 <= max).then_some(0); // zero
    };
    let trail = digits().rev().position(|d| d != b'0').unwrap_or(0);
    let sig_len = total - lead - trail;
    // value = S × 10^scale with S = the significant digits.
    let scale = e - frac.len() as i128 + trail as i128;
    if scale < 0 {
        return None; // a fraction remains: S does not end in 0
    }
    // |value| ≥ 10^(sig_len - 1 + scale); i64 values have at most 19 digits.
    if sig_len as i128 + scale > 19 {
        return None;
    }
    let mut magnitude: i128 = 0;
    for d in digits().skip(lead).take(sig_len) {
        magnitude = magnitude * 10 + i128::from(d - b'0');
    }
    for _ in 0..scale {
        magnitude *= 10;
    }
    let value = if neg { -magnitude } else { magnitude };
    if i128::from(min) <= value && value <= i128::from(max) {
        i64::try_from(value).ok()
    } else {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn integers() {
        let long = |t: &str| exact_integer(t, i64::MIN, i64::MAX).is_some();
        assert!(long("9223372036854775807"));
        assert!(!long("9223372036854775808"));
        assert!(long("-9223372036854775808"));
        assert!(!long("-9223372036854775809"));
        assert!(!long("1.00000000000000000001"));
        assert!(long("1.0"));
        assert!(long("1e2"));
        assert!(!long("15E-1"));
        assert!(long("1.5e1"));
        assert!(long("0"));
        assert!(long("-0.0e5"));
        assert!(long("100e-2"));
        assert!(!long("1e19"));
        assert!(long("9.223372036854775807e18"));
        assert!(!long("1e999999999999999999999"));
        assert!(!long("1e-999999999999999999999"));
        assert!(long("0e999999999999999999999"));
        let int = |t: &str| exact_integer(t, i32::MIN.into(), i32::MAX.into()).is_some();
        assert!(int("2147483647"));
        assert!(!int("2147483648"));
        assert!(int("-2147483648"));
    }

    #[test]
    fn huge_exponents_and_zero_runs() {
        let long = |t: &str| exact_integer(t, i64::MIN, i64::MAX);
        // Review finding: these equal 1 and 10 exactly.
        let one = format!("0.{}1e1000000", "0".repeat(999_999));
        assert_eq!(long(&one), Some(1));
        let one = format!("0.{}1e1000001", "0".repeat(1_000_000));
        assert_eq!(long(&one), Some(1));
        let ten = format!("0.{}1e1000001", "0".repeat(999_999));
        assert_eq!(long(&ten), Some(10));
        let tenth = format!("1{}e-1000001", "0".repeat(1_000_000));
        assert_eq!(long(&tenth), None);
        let big = format!("1{}e-1000000", "0".repeat(1_000_000));
        assert_eq!(long(&big), Some(1));
        assert_eq!(long("1e99999999999999999999999999999999999999999"), None);
        assert_eq!(long("0e99999999999999999999999999999999999999999"), Some(0));
        assert_eq!(long("-0.0"), Some(0));
        assert_eq!(long("12e-1"), None);
        assert_eq!(long("-9.223372036854775808e18"), Some(i64::MIN));
        assert_eq!(exact_integer("16", 0, 15), None);
        assert_eq!(exact_integer("-1", 0, 15), None);
        for bad in ["", "-", "1e", "1e+", ".5", "1.e2x", "x"] {
            assert_eq!(long(bad), None, "{bad}");
        }
    }

    /// The exact value by big-integer arithmetic.
    fn model(neg: bool, int: &str, frac: &str, exp: i64, min: i64, max: i64) -> Option<i64> {
        use num_bigint::BigInt;
        let d: BigInt = format!("{int}{frac}").parse().unwrap();
        let d = if neg { -d } else { d };
        let k = i128::from(exp) - frac.len() as i128;
        let zero = BigInt::from(0);
        let v = if d == zero {
            zero
        } else if k >= 0 {
            if k > 40 {
                return None; // |v| >= 10^k > 2^63
            }
            d * BigInt::from(10).pow(k as u32)
        } else {
            let digits = int.len() + frac.len();
            if -k > digits as i128 {
                return None; // 10^-k > |d|: not divisible
            }
            let p = BigInt::from(10).pow((-k) as u32);
            if &d % &p != zero {
                return None;
            }
            d / p
        };
        let v = i64::try_from(v).ok()?;
        (min <= v && v <= max).then_some(v)
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(3000))]
        #[test]
        fn exact_integer_matches_a_big_integer_model(
            neg: bool,
            int in "(0|[1-9][0-9]{0,20})",
            lead_zeros in 0usize..2000,
            frac_digits in "[0-9]{0,6}",
            trail_zeros in 0usize..2000,
            has_frac: bool,
            exp_kind in 0u8..4,
            exp_small in -60i64..60,
            big_exp in proptest::bool::ANY,
            upper in proptest::bool::ANY,
            range in 0u8..3,
        ) {
            let frac = if has_frac {
                format!("{}{}{}", "0".repeat(lead_zeros), frac_digits, "0".repeat(trail_zeros))
            } else {
                String::new()
            };
            // Exponents near the fraction length cancel it out.
            let exp: i64 = match exp_kind {
                0 => 0,
                1 => exp_small,
                2 => frac.len() as i64 + exp_small,
                _ => if big_exp { 1_000_000 } else { -1_000_000 },
            };
            let mut token = String::new();
            if neg {
                token.push('-');
            }
            token.push_str(&int);
            if has_frac {
                token.push('.');
                token.push_str(&frac);
            }
            if exp_kind != 0 {
                token.push(if upper { 'E' } else { 'e' });
                token.push_str(&exp.to_string());
            }
            let (min, max) = match range {
                0 => (i64::MIN, i64::MAX),
                1 => (i64::from(i32::MIN), i64::from(i32::MAX)),
                _ => (0, i64::from(i32::MAX)),
            };
            // A frac of only digits but empty with has_frac is "1." (not
            // JSON); the function may answer either way, so skip it.
            proptest::prop_assume!(!has_frac || !frac.is_empty());
            proptest::prop_assert_eq!(
                exact_integer(&token, min, max),
                model(neg, &int, &frac, exp, min, max),
                "{}", token
            );
        }
    }
}
