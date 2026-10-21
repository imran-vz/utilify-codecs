//! Number tokens convert to the correctly rounded double (round half to
//! even), checked against an exact big-rational model. This is the value
//! ECMAScript's `JSON.parse` gives (ECMA-262 §7.1.4.1.1 StringToNumber,
//! IEEE 754 roundTiesToEven), for every token shape: long zero runs on either
//! side of the point, huge compensating exponents, values at the overflow,
//! underflow and subnormal boundaries, and exact halfway cases.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use num_bigint::BigUint;
use proptest::prelude::*;
use utilify_js_json::{Error, JsString, ParseOptions, Value, parse};

/// Exact model: the double nearest to the decimal `token` (ties to even).
fn model(token: &str) -> f64 {
    let (negative, rest) = match token.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, token),
    };
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(i) => (&rest[..i], rest[i + 1..].parse::<i128>().unwrap()),
        None => (rest, 0),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    // value = digits × 10^exp10, exactly.
    let all = format!("{int}{frac}");
    let mut exp10 = exp - frac.len() as i128;
    let trimmed = all.trim_start_matches('0');
    let trimmed2 = trimmed.trim_end_matches('0');
    exp10 += (trimmed.len() - trimmed2.len()) as i128;
    let x = if trimmed2.is_empty() {
        0.0
    } else {
        // 10^(len-1+exp10) <= value < 10^(len+exp10).
        let magnitude = trimmed2.len() as i128 + exp10;
        if magnitude > 310 {
            f64::INFINITY
        } else if magnitude < -330 {
            0.0
        } else {
            nearest(
                BigUint::parse_bytes(trimmed2.as_bytes(), 10).unwrap(),
                exp10 as i32,
            )
        }
    };
    if negative { -x } else { x }
}

/// The double nearest to `n × 10^e` (n > 0), by exact integer arithmetic.
fn nearest(n: BigUint, e: i32) -> f64 {
    let ten = BigUint::from(10u8);
    let (num, den) = if e >= 0 {
        (n * ten.pow(e as u32), BigUint::from(1u8))
    } else {
        (n, ten.pow((-e) as u32))
    };
    // Choose k so the quotient num / (den × 2^k) has 53 or 54 bits.
    let mut k = num.bits() as i64 - den.bits() as i64 - 53;
    k = k.max(-1074);
    let quotient = |k: i64| -> (BigUint, BigUint, BigUint) {
        let (a, b) = if k >= 0 {
            (num.clone(), &den << (k as u64))
        } else {
            (&num << ((-k) as u64), den.clone())
        };
        (&a / &b, &a % &b, b)
    };
    let (mut q, mut r, mut b) = quotient(k);
    while q.bits() > 53 {
        k += 1;
        (q, r, b) = quotient(k);
    }
    let twice = &r << 1u8;
    let odd = q.bit(0);
    if twice > b || (twice == b && odd) {
        q += 1u8;
    }
    let mut q = u64::try_from(&q).unwrap();
    if q == 1 << 53 {
        q >>= 1;
        k += 1;
    }
    if q < 1 << 52 {
        assert_eq!(k, -1074);
        return f64::from_bits(q); // subnormal (or 2^52 × 2^-1074 = min normal)
    }
    let biased = k + 52 + 1023;
    if biased >= 2047 {
        return f64::INFINITY;
    }
    f64::from_bits(((biased as u64) << 52) | (q - (1 << 52)))
}

fn check(token: &str) {
    let want = model(token);
    let lenient = ParseOptions::JSON_PARSE.max_depth(usize::MAX);
    for got in [
        lenient.parse(token),
        lenient.parse_bytes(token.as_bytes()),
        lenient.parse_utf16(JsString::from(token).as_code_units()),
    ] {
        match got {
            Ok(Value::Number(x)) => assert_eq!(
                x.to_bits(),
                want.to_bits(),
                "{}: got {x:e}, want {want:e}",
                short(token)
            ),
            other => panic!("{}: {other:?}", short(token)),
        }
    }
    let strict = parse(token);
    if want.is_infinite() {
        assert!(
            matches!(strict, Err(Error::NumberOutOfRange { .. })),
            "{}: {strict:?}",
            short(token)
        );
    } else {
        assert_eq!(strict.unwrap(), Value::Number(want), "{}", short(token));
    }
}

fn short(t: &str) -> String {
    if t.len() <= 120 {
        t.to_owned()
    } else {
        format!("{}…{} ({} bytes)", &t[..60], &t[t.len() - 60..], t.len())
    }
}

#[test]
fn model_sanity() {
    assert_eq!(model("0.1"), 0.1);
    assert_eq!(model("1.7976931348623157e308"), f64::MAX);
    assert_eq!(model("1.7976931348623158e308"), f64::MAX);
    assert_eq!(model("1.7976931348623159e308"), f64::INFINITY);
    assert_eq!(model("5e-324"), 5e-324);
    assert_eq!(model("2.4703282292062327e-324"), 0.0); // just below half the min subnormal
    assert_eq!(model("2.4703282292062328e-324"), 5e-324);
    assert_eq!(model("2.2250738585072011e-308"), 2.225_073_858_507_201e-308);
    assert_eq!(model("9007199254740993"), 9_007_199_254_740_992.0); // tie to even
    assert_eq!(model("-0.0"), -0.0);
}

/// Regression: these came out wrong before tokens were normalised, because
/// the standard library parser stops reading exponent digits once the
/// exponent passes 65535 (observable from |exponent| >= 655360).
#[test]
fn long_digit_runs_with_compensating_exponents() {
    let a = format!("1{}e-1000001", "0".repeat(1_000_000));
    let b = format!("0.{}1e1000000", "0".repeat(999_999));
    let c = format!("1{}e-700000", "0".repeat(69_999)); // really 1e-630001, i.e. 0
    let d = format!("0.{}1e655360", "0".repeat(655_359));
    let e = format!("-1{}e-655360", "0".repeat(655_359));
    let f = format!("1.{}5e-1000000", "0".repeat(1_000_300)); // 1e-1000000
    for (token, want) in [
        (&a, 0.1),
        (&b, 1.0),
        (&c, 0.0),
        (&d, 1.0),
        (&e, -0.1),
        (&f, 0.0),
    ] {
        for opts in [ParseOptions::STRICT, ParseOptions::JSON_PARSE] {
            assert_eq!(
                opts.parse(token).unwrap(),
                Value::Number(want),
                "{}",
                short(token)
            );
            let u = JsString::from(token.as_str());
            assert_eq!(
                opts.parse_utf16(u.as_code_units()).unwrap(),
                Value::Number(want)
            );
            assert_eq!(
                opts.parse_bytes(token.as_bytes()).unwrap(),
                Value::Number(want)
            );
        }
    }
    // Overflow and underflow with long runs still follow the options.
    let big = format!("1{}e-999700", "0".repeat(1_000_000)); // 10^1000000 × 10^-999700 = 1e300
    assert_eq!(parse(&big).unwrap(), Value::Number(1e300));
    let inf = format!("-1{}e-999000", "0".repeat(1_000_000)); // -1e1000
    assert!(matches!(parse(&inf), Err(Error::NumberOutOfRange { .. })));
    assert_eq!(
        ParseOptions::JSON_PARSE.parse(&inf).unwrap(),
        Value::Number(f64::NEG_INFINITY)
    );
    let zero = format!("-0.{}1e-999000", "0".repeat(1_000_000));
    let z = parse(&zero).unwrap().as_f64().unwrap();
    assert!(z == 0.0 && z.is_sign_negative());
    // Exponents far beyond any clamp.
    assert_eq!(
        parse(&format!("1e-{}", "9".repeat(100))).unwrap(),
        Value::Number(0.0)
    );
    assert!(parse(&format!("1e{}", "9".repeat(100))).is_err());
    assert_eq!(
        parse(&format!("0.{}1e{}", "0".repeat(10), "0".repeat(50) + "11")).unwrap(),
        Value::Number(1.0)
    );
}

/// More than 800 significant digits: the cut-off digits must still break
/// ties (sticky digit), and trailing zeros must not.
#[test]
fn many_significant_digits_near_a_tie() {
    // 2^53 + 1 is a tie between 2^53 and 2^53 + 2 (rounds down to even).
    let tie = "9007199254740993";
    check(tie);
    check(&format!("{tie}.{}", "0".repeat(2000)));
    check(&format!("{tie}.{}1", "0".repeat(2000)));
    check(&format!("{tie}{}e-3000", "0".repeat(3000)));
    check(&format!("{tie}{}1e-3001", "0".repeat(2999)));
}

/// The exact decimal expansion of `m × 2^e`.
fn exact_decimal(m: u64, e: i32) -> (String, i32) {
    // m × 2^e = m × 5^-e × 10^e for e < 0.
    if e >= 0 {
        ((BigUint::from(m) << (e as u64)).to_string(), 0)
    } else {
        (
            (BigUint::from(m) * BigUint::from(5u8).pow((-e) as u32)).to_string(),
            e,
        )
    }
}

/// Decimal tokens close to the double `bits` or to the halfway point above it.
fn near_double(bits: u64, halfway: bool, nudge: i8, zeros: usize, shift: i32) -> String {
    let x = f64::from_bits(bits);
    let raw_exp = ((bits >> 52) & 0x7FF) as i32;
    let frac = bits & ((1 << 52) - 1);
    let (m, e) = if raw_exp == 0 {
        (frac, -1074)
    } else {
        (frac | (1 << 52), raw_exp - 1075)
    };
    let (m, e) = if halfway { (2 * m + 1, e - 1) } else { (m, e) };
    let (mut digits, mut exp10) = exact_decimal(m, e);
    match nudge {
        // a hair above
        1 => {
            digits.push_str(&"0".repeat(zeros));
            digits.push('1');
            exp10 -= zeros as i32 + 1;
        }
        // a hair below: d…d(x-1)999…
        -1 if digits.ends_with(|c: char| c != '0') => {
            let last = digits.pop().unwrap() as u8 - 1;
            digits.push(char::from(last));
            digits.push_str(&"9".repeat(zeros.max(1)));
            exp10 -= zeros.max(1) as i32;
        }
        _ => {
            // exact, padded with zeros
            digits.push_str(&"0".repeat(zeros));
            exp10 -= zeros as i32;
        }
    }
    let _ = x;
    // Write as 0.<leading zeros><digits>e<n> or <digits><zeros>.e<n>, shifted.
    let lead = "0".repeat(shift.unsigned_abs() as usize);
    if digits.starts_with('0') {
        // A zero mantissa (bits 0): `0000…` would be a leading-zero token,
        // so always use the fraction form.
        format!(
            "0.{lead}{digits}e{}",
            exp10 + digits.len() as i32 + lead.len() as i32
        )
    } else if shift >= 0 {
        format!("0.{lead}{digits}e{}", exp10 + digits.len() as i32 + shift)
    } else {
        format!("{digits}{lead}e{}", exp10 + shift)
    }
}

fn boundary_bits() -> impl Strategy<Value = u64> {
    let max = f64::MAX.to_bits();
    let min_normal = f64::MIN_POSITIVE.to_bits();
    prop_oneof![
        (0u64..64).prop_map(|b| b),                        // smallest subnormals
        (0u64..64).prop_map(move |d| min_normal - 32 + d), // subnormal/normal edge
        (0u64..64).prop_map(move |d| max - d),             // largest doubles
        (0u64..64).prop_map(|d| (1u64 << 52) * 1023 - 32 + d), // around 1.0
        any::<u64>().prop_map(move |b| b % (max + 1)),     // any finite
    ]
}

fn zero_run() -> impl Strategy<Value = usize> {
    prop_oneof![3 => 0usize..8, 2 => 0usize..1200, 1 => 2000usize..6000]
}

fn digit_run() -> impl Strategy<Value = String> {
    prop::collection::vec(0u8..10, 1..40)
        .prop_map(|v| v.iter().map(|d| char::from(b'0' + d)).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Doubles at the edges of the range, the halfway points above them,
    /// and decimals a hair either side, with zero padding and shifts.
    #[test]
    fn boundaries_and_halfway_points(
        bits in boundary_bits(),
        halfway in any::<bool>(),
        nudge in -1i8..=1,
        zeros in zero_run(),
        shift in -1500i32..1500,
        negative in any::<bool>(),
    ) {
        let t = near_double(bits, halfway, nudge, zeros, shift);
        check(&if negative { format!("-{t}") } else { t });
    }

    /// Random tokens with long zero runs around the significant digits and
    /// exponents that (nearly) compensate for them.
    #[test]
    fn zero_runs_and_compensating_exponents(
        negative in any::<bool>(),
        int_digits in digit_run(),
        int_zeros in zero_run(),
        frac_lead in zero_run(),
        frac_digits in prop::option::of(digit_run()),
        frac_trail in zero_run(),
        target in -340i64..320,
        exp_form in 0u8..4,
    ) {
        let int_digits = int_digits.trim_start_matches('0');
        let int = if int_digits.is_empty() { "0".to_owned() } else { format!("{int_digits}{}", "0".repeat(int_zeros)) };
        let frac = match &frac_digits {
            Some(d) => format!(".{}{d}{}", "0".repeat(frac_lead), "0".repeat(frac_trail)),
            None if frac_trail > 0 => format!(".{}", "0".repeat(frac_trail)),
            None => String::new(),
        };
        // Aim the value's magnitude at 10^target.
        let int_len = if int == "0" { -(frac_lead as i64) } else { int.len() as i64 };
        let exp = target - int_len;
        let e = match exp_form { 0 => "e", 1 => "E", 2 => "e+", _ => "E+" };
        let exp_text = if exp < 0 { format!("e-{}", -exp) } else { format!("{e}{exp}") };
        let sign = if negative { "-" } else { "" };
        check(&format!("{sign}{int}{frac}{exp_text}"));
    }

    /// Short tokens of every shape, including no fraction or exponent.
    #[test]
    fn short_tokens(
        negative in any::<bool>(),
        int in prop_oneof![Just("0".to_owned()), "[1-9][0-9]{0,25}"],
        frac in prop::option::of("[0-9]{1,25}"),
        exp in prop::option::of(-400i32..400),
    ) {
        let mut t = format!("{}{int}", if negative { "-" } else { "" });
        if let Some(f) = frac { t.push('.'); t.push_str(&f); }
        if let Some(e) = exp { t.push_str(&format!("e{e}")); }
        check(&t);
    }
}
