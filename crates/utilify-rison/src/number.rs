//! Rison numbers: the type, JavaScript-style formatting and parsing.

use core::fmt::{self, Write};
use core::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug)]
enum N {
    /// Non-negative integer that fits `u64`.
    Pos(u64),
    /// Negative integer that fits `i64`.
    Neg(i64),
    /// Integer outside the 64-bit ranges, within `i128::MIN..=u128::MAX`:
    /// sign and magnitude, split so the type stays 8-byte aligned.
    Wide { neg: bool, hi: u64, lo: u64 },
    /// Finite float.
    Float(f64),
}

/// A Rison number: an integer in `i128::MIN..=u128::MAX`, or a finite
/// `f64`.
///
/// Rison has one number type (the grammar's `number`, a JavaScript number
/// in the original implementation). This type keeps integers exact, so
/// `u64::MAX` and `u128::MAX` survive a round trip, and formats floats as
/// JavaScript's `Number.prototype.toString` does, minus the `+` of a
/// positive exponent (the specification forbids `e+`): `1e21`, `1.5e-7`,
/// `0.1`.
///
/// Equality is exact and numeric: two integers are equal when they are
/// the same integer; an integer and a float are equal only when the float
/// is integral and is exactly that integer (`Number::from(2) ==
/// Number::from_f64(2.0).unwrap()`); two floats compare as `f64` (so `0`
/// and `-0` are equal). The relation is transitive, so `Number` is `Eq`,
/// and `Hash` agrees with it.
///
/// A float above 2^53 is written with JavaScript's shortest digits
/// (`4.69299031493201152e17` as `469299031493201150`), which decode as
/// that exact integer, a different number. Text round trips are exact;
/// such floats do not compare equal to what their text decodes to.
///
/// ```
/// use utilify_rison::Number;
///
/// assert_eq!(Number::from(u64::MAX).to_string(), "18446744073709551615");
/// assert_eq!(Number::from(u128::MAX).to_string(), "340282366920938463463374607431768211455");
/// assert_eq!(Number::from_f64(1e21).unwrap().to_string(), "1e21");
/// assert_eq!(Number::from_f64(2.0).unwrap(), Number::from(2));
/// assert_ne!(Number::from_f64(9007199254740992.0).unwrap(), Number::from(9007199254740993u64));
/// assert!(Number::from_f64(f64::NAN).is_none());
/// ```
#[derive(Clone, Copy)]
pub struct Number(N);

const TWO_POW_127: u128 = 1 << 127;

impl Number {
    /// A float as a number; `None` for NaN and ±Infinity, which Rison
    /// cannot express.
    #[must_use]
    pub fn from_f64(f: f64) -> Option<Number> {
        if f.is_finite() {
            Some(Number(N::Float(f)))
        } else {
            None
        }
    }

    /// An integer from sign and magnitude; `None` below `i128::MIN`.
    pub(crate) fn from_parts(neg: bool, mag: u128) -> Option<Number> {
        if !neg || mag == 0 {
            return Some(match u64::try_from(mag) {
                Ok(u) => Number(N::Pos(u)),
                Err(_) => Number(N::Wide {
                    neg: false,
                    hi: (mag >> 64) as u64,
                    lo: mag as u64,
                }),
            });
        }
        if mag > TWO_POW_127 {
            return None;
        }
        // -mag as i128 (mag <= 2^127).
        let v = 0i128.wrapping_sub(mag as i128);
        Some(match i64::try_from(v) {
            Ok(i) => Number(N::Neg(i)),
            Err(_) => Number(N::Wide {
                neg: true,
                hi: (mag >> 64) as u64,
                lo: mag as u64,
            }),
        })
    }

    /// Sign and magnitude of an integer (zero is non-negative).
    fn parts(&self) -> Option<(bool, u128)> {
        match self.0 {
            N::Pos(u) => Some((false, u128::from(u))),
            N::Neg(i) => Some((true, u128::from(i.unsigned_abs()))),
            N::Wide { neg, hi, lo } => Some((neg, (u128::from(hi) << 64) | u128::from(lo))),
            N::Float(_) => None,
        }
    }

    /// Sign and magnitude of an integral float below 2^128 in magnitude
    /// (exact), for comparing with integers. (`u128::MAX as f64` is 2^128.)
    fn float_parts(f: f64) -> Option<(bool, u128)> {
        // (No `f64::fract` / `abs` in `core` at the MSRV.)
        let m = if f < 0.0 { -f } else { f };
        if m < u128::MAX as f64 {
            let mag = m as u128;
            if mag as f64 == m {
                return Some((f < 0.0 && mag != 0, mag));
            }
        }
        None
    }

    /// Whether this is an integer that fits `u64`.
    #[must_use]
    pub const fn is_u64(&self) -> bool {
        matches!(self.0, N::Pos(_))
    }

    /// Whether this is an integer that fits `i64`.
    #[must_use]
    pub const fn is_i64(&self) -> bool {
        match self.0 {
            N::Pos(u) => u <= i64::MAX as u64,
            N::Neg(_) => true,
            N::Wide { .. } | N::Float(_) => false,
        }
    }

    /// Whether this is stored as a float.
    #[must_use]
    pub const fn is_f64(&self) -> bool {
        matches!(self.0, N::Float(_))
    }

    /// The value as `u64`, if it is an integer that fits.
    #[must_use]
    pub const fn as_u64(&self) -> Option<u64> {
        match self.0 {
            N::Pos(u) => Some(u),
            _ => None,
        }
    }

    /// The value as `i64`, if it is an integer that fits.
    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self.0 {
            N::Pos(u) if u <= i64::MAX as u64 => Some(u as i64),
            N::Neg(i) => Some(i),
            _ => None,
        }
    }

    /// The value as `i128`, if it is an integer that fits.
    #[must_use]
    pub fn as_i128(&self) -> Option<i128> {
        let (neg, mag) = self.parts()?;
        if neg {
            if mag == TWO_POW_127 {
                Some(i128::MIN)
            } else {
                i128::try_from(mag).ok().map(|m| -m)
            }
        } else {
            i128::try_from(mag).ok()
        }
    }

    /// The value as `u128`, if it is a non-negative integer.
    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match self.parts()? {
            (false, mag) => Some(mag),
            (true, _) => None,
        }
    }

    /// The value as `f64` (integers above 2^53 round to nearest).
    #[must_use]
    pub fn as_f64(&self) -> f64 {
        match self.0 {
            N::Float(f) => f,
            _ => match self.parts() {
                Some((neg, mag)) => {
                    let f = mag as f64;
                    if neg { -f } else { f }
                }
                None => 0.0,
            },
        }
    }

    #[cfg(feature = "serde")]
    pub(crate) fn float(f: f64) -> Number {
        Number(N::Float(f))
    }

    /// Serde visit helper.
    #[cfg(feature = "serde")]
    pub(crate) fn visit<'de, V: serde::de::Visitor<'de>, E: serde::de::Error>(
        self,
        visitor: V,
    ) -> Result<V::Value, E> {
        match self.0 {
            N::Pos(u) => visitor.visit_u64(u),
            N::Neg(i) => visitor.visit_i64(i),
            N::Float(f) => visitor.visit_f64(f),
            N::Wide { .. } => match (self.as_i128(), self.as_u128()) {
                (Some(i), _) => visitor.visit_i128(i),
                (None, Some(u)) => visitor.visit_u128(u),
                (None, None) => visitor.visit_f64(self.as_f64()),
            },
        }
    }
}

macro_rules! from_unsigned {
    ($($t:ty),*) => {$(
        impl From<$t> for Number {
            fn from(n: $t) -> Self {
                Number(N::Pos(n as u64))
            }
        }
    )*};
}
macro_rules! from_signed {
    ($($t:ty),*) => {$(
        impl From<$t> for Number {
            fn from(n: $t) -> Self {
                if n >= 0 {
                    Number(N::Pos(n as u64))
                } else {
                    Number(N::Neg(n as i64))
                }
            }
        }
    )*};
}
from_unsigned!(u8, u16, u32, u64, usize);
from_signed!(i8, i16, i32, i64, isize);

impl From<u128> for Number {
    fn from(n: u128) -> Self {
        Number::from_parts(false, n).unwrap_or(Number(N::Pos(0)))
    }
}

impl From<i128> for Number {
    fn from(n: i128) -> Self {
        Number::from_parts(n < 0, n.unsigned_abs()).unwrap_or(Number(N::Pos(0)))
    }
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        match (self.0, other.0) {
            (N::Float(a), N::Float(b)) => a == b,
            (N::Float(f), _) => Number::float_parts(f).is_some_and(|p| Some(p) == other.parts()),
            (_, N::Float(f)) => Number::float_parts(f).is_some_and(|p| Some(p) == self.parts()),
            _ => self.parts() == other.parts(),
        }
    }
}

/// Floats are never NaN, so equality is reflexive.
impl Eq for Number {}

impl Hash for Number {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let parts = match self.0 {
            N::Float(f) => Number::float_parts(f),
            _ => self.parts(),
        };
        match (parts, self.0) {
            (Some(p), _) => {
                0u8.hash(state);
                p.hash(state);
            }
            (None, N::Float(f)) => {
                1u8.hash(state);
                f.to_bits().hash(state);
            }
            (None, _) => 2u8.hash(state),
        }
    }
}

impl fmt::Debug for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Number({self})")
    }
}

impl fmt::Display for Number {
    /// The Rison text of the number.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            N::Pos(u) => write!(f, "{u}"),
            N::Neg(i) => write!(f, "{i}"),
            N::Wide { neg, .. } => {
                let mag = self.parts().map_or(0, |p| p.1);
                if neg {
                    f.write_char('-')?;
                }
                write!(f, "{mag}")
            }
            N::Float(x) => write_f64(f, x),
        }
    }
}

/// Writes JavaScript number text without the `+` of a positive exponent.
fn write_js<W: Write + ?Sized>(w: &mut W, js: &str) -> fmt::Result {
    match js.split_once('+') {
        Some((a, b)) => {
            w.write_str(a)?;
            w.write_str(b)
        }
        None => w.write_str(js),
    }
}

/// Writes a finite `f64` as JavaScript's `Number::toString` (ECMA-262
/// §6.1.6.1.20) does, via `ryu-js` (shortest round-trip digits, ties
/// resolved as JavaScript does), without the `+` of a positive exponent.
/// `-0` is written `0`, as JavaScript does.
pub(crate) fn write_f64<W: Write + ?Sized>(w: &mut W, x: f64) -> fmt::Result {
    if x == 0.0 {
        return w.write_str("0");
    }
    let mut buf = ryu_js::Buffer::new();
    write_js(w, buf.format_finite(x))
}

/// Writes a finite `f32` by its own shortest digits (`1.1f32` is `1.1`).
#[cfg(feature = "serde")]
pub(crate) fn write_f32<W: Write + ?Sized>(w: &mut W, x: f32) -> fmt::Result {
    if x == 0.0 {
        return w.write_str("0");
    }
    let mut buf = ryu_js::Buffer::new();
    write_js(w, buf.format_finite(x))
}

/// The `f64` that an `f32` prints as (its shortest decimal digits).
pub(crate) fn f32_to_f64(x: f32) -> f64 {
    if !x.is_finite() {
        return f64::from(x);
    }
    let mut buf = ryu_js::Buffer::new();
    buf.format_finite(x).parse().unwrap_or(f64::from(x))
}

/// The span of a number token that matches the grammar.
pub(crate) struct NumberToken<'a> {
    pub(crate) text: &'a str,
    /// No fraction and no exponent.
    pub(crate) integer: bool,
}

/// Matches the grammar's `number` at the start of `b` (`int [frac] [exp]`;
/// `int = [-] (0 | digit1-9 digit*)`, `frac = . digit+`,
/// `exp = e [-] digit+`). Returns the length, and whether it is an integer.
pub(crate) fn scan_number(b: &[u8]) -> Option<(usize, bool)> {
    let mut i = 0;
    if b.first() == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            i += 1;
            while matches!(b.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
        }
        _ => return None,
    }
    let mut integer = true;
    if b.get(i) == Some(&b'.') {
        integer = false;
        i += 1;
        let d = i;
        while matches!(b.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
        if i == d {
            return None;
        }
    }
    if b.get(i) == Some(&b'e') {
        integer = false;
        i += 1;
        if b.get(i) == Some(&b'-') {
            i += 1;
        }
        let d = i;
        while matches!(b.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
        if i == d {
            return None;
        }
    }
    Some((i, integer))
}

/// Converts a grammar-valid token. `None` if a float overflows to
/// infinity (`1e999`); underflow gives 0.
pub(crate) fn token_to_number(tok: &NumberToken<'_>) -> Option<Number> {
    // Integers within 128 bits stay exact; `-0` is the float -0.
    if tok.integer && tok.text != "-0" {
        let (neg, digits) = match tok.text.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, tok.text),
        };
        if let Ok(mag) = digits.parse::<u128>() {
            if let Some(n) = Number::from_parts(neg, mag) {
                return Some(n);
            }
        }
    }
    let f: f64 = tok.text.parse().ok()?;
    Number::from_f64(f)
}
