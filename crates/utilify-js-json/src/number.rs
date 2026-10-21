//! JavaScript number helpers: `Number::toString` and array-index keys.

use crate::prelude::*;

/// Formats a number exactly like JavaScript's `Number.prototype.toString()`
/// with radix 10 (ECMA-262 §6.1.6.1.20 `Number::toString`): shortest
/// round-tripping digits, exponent form outside `1e-6 <= |x| < 1e21`,
/// `-0` as `"0"`, and `"NaN"`, `"Infinity"`, `"-Infinity"`.
///
/// ```
/// use utilify_js_json::number_to_string;
///
/// assert_eq!(number_to_string(1.0), "1");
/// assert_eq!(number_to_string(-0.0), "0");
/// assert_eq!(number_to_string(0.1 + 0.2), "0.30000000000000004");
/// assert_eq!(number_to_string(1e21), "1e+21");
/// assert_eq!(number_to_string(1.5e-7), "1.5e-7");
/// assert_eq!(number_to_string(1e-6), "0.000001");
/// assert_eq!(number_to_string(1e-7), "1e-7");
/// assert_eq!(number_to_string(f64::NAN), "NaN");
/// assert_eq!(number_to_string(f64::NEG_INFINITY), "-Infinity");
/// ```
pub fn number_to_string(n: f64) -> String {
    let mut out = String::new();
    write_number(&mut out, n);
    out
}

/// Appends [`number_to_string`]`(n)` to `out`.
pub(crate) fn write_number(out: &mut String, n: f64) {
    // Fast path: integers below 1e15 print as plain digits in JS
    // (`-0.0 as i64` is 0, which prints "0" as required).
    if n.abs() < 1e15 && crate::number::is_small_integral(n) {
        use core::fmt::Write;
        let _ = write!(out, "{}", n as i64);
        return;
    }
    let mut buffer = ryu_js::Buffer::new();
    out.push_str(buffer.format(n));
}

/// If `units` is the canonical decimal form of an *array index*
/// (ECMA-262 §6.1.7: an integer `0 <= i < 2^32 - 1`, written without
/// leading zeros), returns it.
///
/// Ordinary objects list such keys first, in ascending numeric order
/// (ECMA-262 §10.1.11.1 OrdinaryOwnPropertyKeys); [`Object`](crate::Object)
/// follows that rule.
///
/// ```
/// use utilify_js_json::{array_index, JsString};
///
/// assert_eq!(array_index(JsString::from("0").as_code_units()), Some(0));
/// assert_eq!(array_index(JsString::from("4294967294").as_code_units()), Some(4294967294));
/// assert_eq!(array_index(JsString::from("4294967295").as_code_units()), None);
/// assert_eq!(array_index(JsString::from("01").as_code_units()), None);
/// assert_eq!(array_index(JsString::from("-1").as_code_units()), None);
/// ```
pub fn array_index(units: &[u16]) -> Option<u32> {
    if units.is_empty() || units.len() > 10 {
        return None;
    }
    if units[0] == u16::from(b'0') {
        return if units.len() == 1 { Some(0) } else { None };
    }
    let mut v: u64 = 0;
    for &u in units {
        if !(u16::from(b'0')..=u16::from(b'9')).contains(&u) {
            return None;
        }
        v = v * 10 + u64::from(u - u16::from(b'0'));
    }
    if v < u64::from(u32::MAX) {
        u32::try_from(v).ok()
    } else {
        None
    }
}

/// A validated RFC 8259 §6 number token, as ranges of its digits in the input.
pub(crate) struct Decimal {
    /// A leading `-`.
    pub(crate) negative: bool,
    /// The integer digits (`0`, or a nonzero digit followed by any digits).
    pub(crate) int: core::ops::Range<usize>,
    /// The fraction digits after `.` (empty if there is no fraction).
    pub(crate) frac: core::ops::Range<usize>,
    /// The exponent digits after `e`/`E` and its sign (empty if none).
    pub(crate) exp: core::ops::Range<usize>,
    /// The exponent sign was `-`.
    pub(crate) exp_negative: bool,
}

/// Significant digits kept before the rest is folded into a sticky digit.
///
/// The exact value of a halfway point between two adjacent doubles has at
/// most 768 significant decimal digits, so a decimal truncated to this many
/// digits, plus one nonzero digit standing for any nonzero digits cut off,
/// lies strictly between the same two such points as the full decimal does
/// and rounds to the same double.
const MAX_SIGNIFICANT_DIGITS: usize = 800;

/// Exponent magnitudes are clamped here while being read. Any exponent this
/// large is far outside the double range whatever digits it scales, since a
/// token cannot have anywhere near 10^30 digits.
const EXPONENT_CLAMP: i128 = 1_000_000_000_000_000_000_000_000_000_000;

/// Converts a number token to the nearest double (round half to even),
/// which is the value ECMAScript's `JSON.parse` gives (ECMA-262 §7.1.4.1.1
/// StringToNumber, applied to the token). `digit(i)` is the value (0–9) of
/// the digit at input index `i`; `buf` is scratch space.
///
/// The token is first normalised in one pass: leading and trailing zeros are
/// dropped, the decimal point position and the exponent are folded into a
/// single exponent, at most [`MAX_SIGNIFICANT_DIGITS`] digits are kept (plus a
/// sticky digit), and values certainly outside the double range become
/// `±Infinity` or `±0` directly. Only then is the short canonical form
/// `<digits>e<exponent>` handed to the standard library's correctly rounded
/// parser. This bounds that parser's input whatever the token looks like;
/// without it, tokens such as `1` followed by a million zeros and
/// `e-1000001` (exactly 0.1) came back wrong, because the standard parser
/// stops accumulating exponent digits once the exponent passes 65535, which
/// only matters when enough digits compensate for the exponent.
pub(crate) fn decimal_to_f64(d: &Decimal, digit: impl Fn(usize) -> u8, buf: &mut String) -> f64 {
    let signed = |x: f64| if d.negative { -x } else { x };
    buf.clear();
    // Index (over integer then fraction digits) of the first nonzero digit.
    let mut first_nonzero: Option<usize> = None;
    // Length of `buf` up to and including its last nonzero digit.
    let mut kept_len = 0;
    let mut sticky = false;
    for (index, i) in d.int.clone().chain(d.frac.clone()).enumerate() {
        let v = digit(i);
        if first_nonzero.is_none() {
            if v == 0 {
                continue;
            }
            first_nonzero = Some(index);
        }
        if buf.len() < MAX_SIGNIFICANT_DIGITS {
            buf.push(char::from(b'0' + v));
            if v != 0 {
                kept_len = buf.len();
            }
        } else if v != 0 {
            sticky = true;
            break;
        }
    }
    let Some(first_nonzero) = first_nonzero else {
        return signed(0.0);
    };
    if sticky {
        buf.push('1');
    } else {
        buf.truncate(kept_len);
    }
    let mut exp: i128 = 0;
    for i in d.exp.clone() {
        if exp < EXPONENT_CLAMP {
            exp = exp * 10 + i128::from(digit(i));
        }
    }
    if d.exp_negative {
        exp = -exp;
    }
    // value = 0.<buf> × 10^point, so 10^(point-1) <= value < 10^point.
    let int_len = i128::try_from(d.int.len()).unwrap_or(i128::MAX);
    let first = i128::try_from(first_nonzero).unwrap_or(i128::MAX);
    let point = int_len - first + exp;
    // Largest double < 1.8e308 < 10^309; smallest positive double is
    // about 4.9e-324 and anything at most half of it rounds to 0.
    // The margins are generous; the standard parser handles the rest.
    if point > 400 {
        return signed(f64::INFINITY);
    }
    if point < -400 {
        return signed(0.0);
    }
    let digits = i128::try_from(buf.len()).unwrap_or(i128::MAX);
    use core::fmt::Write;
    let _ = write!(buf, "e{}", point - digits);
    signed(buf.parse::<f64>().unwrap_or(f64::NAN))
}

/// `true` if `n` is finite and has no fractional part, for `|n| < 2^63`
/// (callers only ask about smaller magnitudes). `core` has no `f64::fract`
/// on the MSRV, hence the cast.
pub(crate) fn is_small_integral(n: f64) -> bool {
    n.abs() < 9.223_372_036_854_775e18 && (n as i64) as f64 == n
}
