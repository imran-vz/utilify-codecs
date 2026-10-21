//! Number formatting.
//!
//! Digits come from `core::fmt`'s `{:e}` formatting, which produces the
//! shortest digit string that reads back as the same value; the layout
//! follows ECMA-262 `Number::toString` (§6.1.6.1.20) so that JSON numbers
//! look as JavaScript prints them.

use alloc::string::String;
use core::fmt::Write;

use crate::options::Schema;

/// Shortest round-trip digits and decimal exponent of a finite, non-zero,
/// positive value: `value = 0.d1 d2 ... dk × 10^n`.
fn digits(sci: &str) -> (String, i32) {
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let e: i32 = exp.parse().unwrap_or(0);
    (digits, e + 1)
}

/// ECMA-262 `Number::toString(x)` layout of `digits` with point position `n`.
fn layout(out: &mut String, digits: &str, n: i32) {
    let k = digits.len() as i32;
    if k <= n && n <= 21 {
        out.push_str(digits);
        out.extend(core::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(core::iter::repeat_n('0', (-n) as usize));
        out.push_str(digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let e = n - 1;
        let _ = write!(
            out,
            "e{}{}",
            if e < 0 { '-' } else { '+' },
            e.unsigned_abs()
        );
    }
}

/// `.nan`, `.inf`, `-.inf`, `-0.0`, or `None` for other values.
fn special(x: f64) -> Option<&'static str> {
    if x.is_nan() {
        Some(".nan")
    } else if x.is_infinite() {
        Some(if x > 0.0 { ".inf" } else { "-.inf" })
    } else if x == 0.0 && x.is_sign_negative() {
        Some("-0.0")
    } else {
        None
    }
}

/// The shortest digits of a positive finite value, in `{:e}` form. Among
/// the shortest digit strings that read back as the value, ECMA-262 takes
/// the one closest to it, and the even one on a tie; `{:e}` alone may
/// round a tie up (`925271014359377.25` gives `…377.3`, JavaScript prints
/// `…377.2`). Formatting with that many digits rounds the exact value
/// half to even, which is the closest candidate; it is used when it still
/// reads back as the value.
macro_rules! shortest {
    ($x:expr, $t:ty) => {{
        let x: $t = $x;
        let sci = alloc::format!("{:e}", x);
        let k = sci
            .split('e')
            .next()
            .map_or(1, |m| m.bytes().filter(u8::is_ascii_digit).count());
        let closest = alloc::format!("{:.*e}", k.saturating_sub(1), x);
        if closest.parse::<$t>() == Ok(x) {
            closest
        } else {
            sci
        }
    }};
}

/// `x` the way ECMAScript's `Number.prototype.toString` writes it (finite
/// values only; `0` for zero).
fn js(out: &mut String, sci: &str, negative: bool, zero: bool) {
    if zero {
        out.push('0');
        return;
    }
    if negative {
        out.push('-');
    }
    let (d, n) = digits(sci);
    // `{:.Ne}` keeps trailing zeros (`1.0e0`): drop them.
    let d = d.trim_end_matches('0');
    layout(out, if d.is_empty() { "0" } else { d }, n);
}

/// A JSON number ([`ScalarValue::Number`](crate::ScalarValue::Number)).
pub(crate) fn json_number(x: f64, schema: Schema) -> String {
    if let Some(s) = special(x) {
        return s.into();
    }
    let mut out = String::new();
    js(&mut out, &shortest!(x.abs(), f64), x < 0.0, x == 0.0);
    if schema == Schema::Yaml11Safe && !out.contains('.') {
        if let Some(e) = out.find('e') {
            out.insert_str(e, ".0");
        }
    }
    out
}

/// Makes a finite float text read as a float: it needs a `.` (the YAML 1.1
/// float pattern requires one; the core schema would read `1` as an int).
fn ensure_point(mut out: String) -> String {
    if !out.contains('.') {
        match out.find('e') {
            Some(e) => out.insert_str(e, ".0"),
            None => out.push_str(".0"),
        }
    }
    out
}

/// A typed float ([`ScalarValue::Float`](crate::ScalarValue::Float)).
pub(crate) fn float64(x: f64) -> String {
    if let Some(s) = special(x) {
        return s.into();
    }
    let mut out = String::new();
    js(&mut out, &shortest!(x.abs(), f64), x < 0.0, x == 0.0);
    ensure_point(out)
}

/// A typed `f32`, with the shortest digits that read back as that `f32`.
pub(crate) fn float32(x: f32) -> String {
    if let Some(s) = special(f64::from(x)) {
        return s.into();
    }
    let mut out = String::new();
    js(&mut out, &shortest!(x.abs(), f32), x < 0.0, x == 0.0);
    ensure_point(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecmascript_layout() {
        for (x, s) in [
            (1.0, "1"),
            (-1.5, "-1.5"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (5e-324, "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
            (0.0, "0"),
            // A tie between two shortest candidates goes to the even one.
            (f64::from_bits(14054129405883452042), "-925271014359377.2"), // -925271014359377.25
        ] {
            assert_eq!(json_number(x, Schema::Core), s, "{x}");
        }
        assert_eq!(json_number(1e21, Schema::Yaml11Safe), "1.0e+21");
        assert_eq!(json_number(-0.0, Schema::Core), "-0.0");
    }

    #[test]
    fn typed_floats() {
        for (x, s) in [
            (1.0, "1.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1e21, "1.0e+21"),
            (2.5e30, "2.5e+30"),
            (1e-7, "1.0e-7"),
            (0.5, "0.5"),
            (f64::NAN, ".nan"),
            (f64::NEG_INFINITY, "-.inf"),
        ] {
            assert_eq!(float64(x), s, "{x}");
        }
        assert_eq!(float32(0.1), "0.1");
        assert_eq!(float32(16777216.0), "16777216.0");
        assert_eq!(float32(f32::INFINITY), ".inf");
    }
}
