//! [`JsString`]: a JavaScript string, i.e. a sequence of UTF-16 code units.

use crate::prelude::*;
use core::fmt;

/// A JavaScript string value: an immutable-by-convention sequence of UTF-16
/// code units (ECMA-262 §6.1.4, "The String Type").
///
/// Unlike a Rust [`String`], a `JsString` may contain *lone surrogates*
/// (a high surrogate `0xD800..=0xDBFF` not followed by a low surrogate, or a
/// low surrogate `0xDC00..=0xDFFF` not preceded by a high one). JSON texts can
/// produce them through escapes such as `"\ud800"` (RFC 8259 §7 allows any
/// `\uXXXX` escape), and `JSON.stringify` must print them back as escapes.
/// Keeping code units makes every JSON string round-trip exactly.
///
/// Conversions:
///
/// | From / to | Function | Lossless? |
/// |---|---|---|
/// | `&str`, `String`, `char` | [`From`] | yes |
/// | UTF-16 code units | [`JsString::from_code_units`], [`From<Vec<u16>>`] | yes |
/// | `String` | [`JsString::to_rust_string`] / [`TryFrom`] | errors on lone surrogates |
/// | `String` | [`JsString::to_string_lossy`] | lone surrogates become U+FFFD |
/// | code units | [`JsString::as_code_units`], [`JsString::into_code_units`] | yes |
///
/// Ordering ([`Ord`]) compares code units lexicographically, which is the
/// order of JavaScript's `<` on strings (ECMA-262 §7.2.13
/// IsLessThan), not Unicode scalar order.
///
/// ```
/// use utilify_js_json::JsString;
///
/// let s = JsString::from("h\u{e9}llo \u{1F600}");
/// assert_eq!(s.len(), 8); // UTF-16 code units, like `"…".length` in JS
/// assert_eq!(s.to_rust_string().unwrap(), "h\u{e9}llo \u{1F600}");
///
/// let lone = JsString::from_code_units(&[0x61, 0xD800]);
/// assert!(!lone.is_well_formed());
/// assert_eq!(lone.to_string_lossy(), "a\u{FFFD}");
/// assert!(lone.to_rust_string().is_err());
/// ```
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JsString {
    units: Vec<u16>,
}

/// Error returned when a [`JsString`] holding a lone surrogate is converted
/// to a Rust [`String`] losslessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoneSurrogateError {
    index: usize,
    unit: u16,
}

impl LoneSurrogateError {
    /// Index (in UTF-16 code units) of the first lone surrogate.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The lone surrogate code unit itself.
    pub fn code_unit(&self) -> u16 {
        self.unit
    }
}

impl fmt::Display for LoneSurrogateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lone surrogate U+{:04X} at code unit {} cannot be represented in UTF-8",
            self.unit, self.index
        )
    }
}

impl core::error::Error for LoneSurrogateError {}

pub(crate) fn is_high_surrogate(u: u16) -> bool {
    (0xD800..=0xDBFF).contains(&u)
}

pub(crate) fn is_low_surrogate(u: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&u)
}

/// Index of the first lone surrogate in `units`, if any.
pub(crate) fn first_lone_surrogate(units: &[u16]) -> Option<usize> {
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        if is_high_surrogate(u) {
            match units.get(i + 1) {
                Some(&next) if is_low_surrogate(next) => i += 2,
                _ => return Some(i),
            }
        } else if is_low_surrogate(u) {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

impl JsString {
    /// An empty string.
    pub const fn new() -> Self {
        JsString { units: Vec::new() }
    }

    /// An empty string with room for `capacity` code units.
    pub fn with_capacity(capacity: usize) -> Self {
        JsString {
            units: Vec::with_capacity(capacity),
        }
    }

    /// Copies arbitrary UTF-16 code units (lone surrogates allowed).
    pub fn from_code_units(units: &[u16]) -> Self {
        JsString {
            units: units.to_vec(),
        }
    }

    /// The UTF-16 code units.
    pub fn as_code_units(&self) -> &[u16] {
        &self.units
    }

    /// Consumes the string, returning its UTF-16 code units.
    pub fn into_code_units(self) -> Vec<u16> {
        self.units
    }

    /// Length in UTF-16 code units (JavaScript's `length`).
    pub fn len(&self) -> usize {
        self.units.len()
    }

    /// `true` if the string has no code units.
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Appends a Rust string (encoded as UTF-16).
    pub fn push_str(&mut self, s: &str) {
        self.units.extend(s.encode_utf16());
    }

    /// Appends one character (one or two code units).
    pub fn push(&mut self, c: char) {
        let mut buf = [0u16; 2];
        self.units.extend_from_slice(c.encode_utf16(&mut buf));
    }

    /// Appends one raw code unit (may create a lone surrogate).
    pub fn push_code_unit(&mut self, unit: u16) {
        self.units.push(unit);
    }

    /// Appends raw code units.
    pub fn push_code_units(&mut self, units: &[u16]) {
        self.units.extend_from_slice(units);
    }

    /// Appends another `JsString`.
    pub fn push_js_str(&mut self, other: &JsString) {
        self.units.extend_from_slice(&other.units);
    }

    /// `true` if the string contains no lone surrogates, i.e. it is valid
    /// UTF-16 (ECMAScript's `String.prototype.isWellFormed`).
    pub fn is_well_formed(&self) -> bool {
        first_lone_surrogate(&self.units).is_none()
    }

    /// Converts to a Rust `String`, failing on the first lone surrogate.
    pub fn to_rust_string(&self) -> Result<String, LoneSurrogateError> {
        match first_lone_surrogate(&self.units) {
            Some(index) => Err(LoneSurrogateError {
                index,
                unit: self.units[index],
            }),
            None => Ok(char::decode_utf16(self.units.iter().copied())
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()),
        }
    }

    /// Converts to a Rust `String`, replacing each lone surrogate by U+FFFD
    /// (what `String.prototype.toWellFormed` and a UTF-8 encoder do).
    pub fn to_string_lossy(&self) -> String {
        char::decode_utf16(self.units.iter().copied())
            .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    }

    /// Iterates over code points: `Ok(char)` for scalar values, `Err(unit)`
    /// for lone surrogates.
    pub fn code_points(&self) -> impl Iterator<Item = Result<char, u16>> + '_ {
        char::decode_utf16(self.units.iter().copied())
            .map(|r| r.map_err(|e| e.unpaired_surrogate()))
    }

    /// Compares with a Rust string without allocating.
    pub fn eq_str(&self, s: &str) -> bool {
        self.units.iter().copied().eq(s.encode_utf16())
    }
}

impl From<&str> for JsString {
    fn from(s: &str) -> Self {
        JsString {
            units: s.encode_utf16().collect(),
        }
    }
}

impl From<String> for JsString {
    fn from(s: String) -> Self {
        JsString::from(s.as_str())
    }
}

impl From<&String> for JsString {
    fn from(s: &String) -> Self {
        JsString::from(s.as_str())
    }
}

impl From<char> for JsString {
    fn from(c: char) -> Self {
        let mut s = JsString::new();
        s.push(c);
        s
    }
}

impl From<Vec<u16>> for JsString {
    fn from(units: Vec<u16>) -> Self {
        JsString { units }
    }
}

impl From<&[u16]> for JsString {
    fn from(units: &[u16]) -> Self {
        JsString::from_code_units(units)
    }
}

impl From<&JsString> for JsString {
    fn from(s: &JsString) -> Self {
        s.clone()
    }
}

impl TryFrom<JsString> for String {
    type Error = LoneSurrogateError;
    fn try_from(s: JsString) -> Result<String, LoneSurrogateError> {
        s.to_rust_string()
    }
}

impl TryFrom<&JsString> for String {
    type Error = LoneSurrogateError;
    fn try_from(s: &JsString) -> Result<String, LoneSurrogateError> {
        s.to_rust_string()
    }
}

impl FromIterator<char> for JsString {
    fn from_iter<I: IntoIterator<Item = char>>(iter: I) -> Self {
        let mut s = JsString::new();
        for c in iter {
            s.push(c);
        }
        s
    }
}

impl FromIterator<u16> for JsString {
    fn from_iter<I: IntoIterator<Item = u16>>(iter: I) -> Self {
        JsString {
            units: iter.into_iter().collect(),
        }
    }
}

impl PartialEq<str> for JsString {
    fn eq(&self, other: &str) -> bool {
        self.eq_str(other)
    }
}

impl PartialEq<&str> for JsString {
    fn eq(&self, other: &&str) -> bool {
        self.eq_str(other)
    }
}

impl PartialEq<JsString> for str {
    fn eq(&self, other: &JsString) -> bool {
        other.eq_str(self)
    }
}

impl PartialEq<JsString> for &str {
    fn eq(&self, other: &JsString) -> bool {
        other.eq_str(self)
    }
}

impl PartialEq<String> for JsString {
    fn eq(&self, other: &String) -> bool {
        self.eq_str(other)
    }
}

impl AsRef<[u16]> for JsString {
    fn as_ref(&self) -> &[u16] {
        &self.units
    }
}

/// Lossy: lone surrogates are shown as U+FFFD.
impl fmt::Display for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for r in char::decode_utf16(self.units.iter().copied()) {
            fmt::Write::write_char(f, r.unwrap_or(char::REPLACEMENT_CHARACTER))?;
        }
        Ok(())
    }
}

/// Prints the string as a quoted JSON string literal (as `JSON.stringify`
/// would), so lone surrogates are visible as `\udXXX` escapes.
impl fmt::Debug for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::with_capacity(self.len() + 2);
        crate::stringify::quote_into(&mut out, &self.units);
        f.write_str(&out)
    }
}
