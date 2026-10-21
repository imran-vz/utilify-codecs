//! `JSON.stringify` (ECMA-262 §25.5.2): serialisation of [`Value`]s.

use crate::prelude::*;
use core::fmt;

use crate::number::write_number;
use crate::object::{self, Object};
use crate::string::{JsString, is_high_surrogate, is_low_surrogate};
use crate::value::{Array, Value};

/// The `space` argument of `JSON.stringify(value, null, space)`, i.e. the
/// *gap* inserted per nesting level (ECMA-262 §25.5.2.1 steps 6–9).
///
/// * A number `n` gives `min(10, n)` spaces (after truncation towards zero;
///   `n < 1` and `NaN` give no indentation).
/// * A string gives its first 10 UTF-16 code units.
/// * An empty gap means compact output.
///
/// ```
/// use utilify_js_json::Indent;
///
/// assert_eq!(Indent::spaces(4.0).gap(), "    ");
/// assert_eq!(Indent::spaces(20.0).gap().len(), 10);
/// assert_eq!(Indent::spaces(-1.0).gap(), "");
/// assert_eq!(Indent::from("\t").gap(), "\t");
/// assert_eq!(Indent::from("abcdefghijkl").gap(), "abcdefghij");
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Indent {
    gap: JsString,
    /// Line breaks between members. Normally `!gap.is_empty()`; V8 also
    /// breaks lines for a numeric space in `(0, 1)` (see [`Indent::v8_spaces`]).
    newlines: bool,
}

impl Indent {
    /// No indentation (compact output): `JSON.stringify(value)`.
    pub const NONE: Indent = Indent {
        gap: JsString::new(),
        newlines: false,
    };

    /// A numeric `space` argument, with JavaScript semantics
    /// (`ToIntegerOrInfinity`, clamped to `0..=10`).
    pub fn spaces(n: f64) -> Indent {
        // Truncation towards zero does not change which side of 1 a number is on,
        // and `as usize` truncates.
        let count = if n.is_nan() || n < 1.0 {
            0
        } else {
            n.min(10.0) as usize
        };
        Indent {
            gap: JsString::from(" ".repeat(count)),
            newlines: count > 0,
        }
    }

    /// A numeric `space` argument as V8 (Node.js, Chrome) treats it. Same as
    /// [`Indent::spaces`] except for `0 < n < 1`: the specification gives
    /// compact output, V8 breaks lines (and writes `": "`) with an empty
    /// indent.
    ///
    /// ```
    /// use utilify_js_json::{parse, stringify_pretty, Indent};
    ///
    /// let v = parse(r#"{"a":[1]}"#).unwrap();
    /// assert_eq!(stringify_pretty(&v, Indent::spaces(0.5)), r#"{"a":[1]}"#);
    /// assert_eq!(stringify_pretty(&v, Indent::v8_spaces(0.5)), "{\n\"a\": [\n1\n]\n}");
    /// ```
    pub fn v8_spaces(n: f64) -> Indent {
        let mut indent = Indent::spaces(n);
        if n > 0.0 && n < 1.0 {
            indent.newlines = true;
        }
        indent
    }

    /// A string `space` argument: its first 10 code units are the gap.
    pub fn string(s: impl Into<JsString>) -> Indent {
        let s = s.into();
        let units = s.as_code_units();
        let gap = JsString::from_code_units(&units[..units.len().min(10)]);
        Indent {
            newlines: !gap.is_empty(),
            gap,
        }
    }

    /// The gap string.
    pub fn gap(&self) -> &JsString {
        &self.gap
    }

    /// `true` if output is indented (members on their own lines).
    pub fn is_pretty(&self) -> bool {
        self.newlines
    }
}

impl From<f64> for Indent {
    fn from(n: f64) -> Indent {
        Indent::spaces(n)
    }
}

macro_rules! indent_from_int {
    ($($t:ty),*) => {$(
        impl From<$t> for Indent {
            fn from(n: $t) -> Indent {
                Indent::spaces(n as f64)
            }
        }
    )*};
}
indent_from_int!(i32, i64, u8, u32, u64, usize);

impl From<&str> for Indent {
    fn from(s: &str) -> Indent {
        Indent::string(s)
    }
}

impl From<String> for Indent {
    fn from(s: String) -> Indent {
        Indent::string(s)
    }
}

impl From<JsString> for Indent {
    fn from(s: JsString) -> Indent {
        Indent::string(s)
    }
}

impl From<&Indent> for Indent {
    fn from(i: &Indent) -> Indent {
        i.clone()
    }
}

/// `JSON.stringify(value)`: compact JSON text.
///
/// Numbers are printed with [`number_to_string`](crate::number_to_string),
/// except that non-finite numbers become `null` and `-0` becomes `0`.
/// Strings are quoted per ECMA-262 §25.5.2.3 QuoteJSONString: `"` `\`
/// and `\b \f \n \r \t` use short escapes, other control characters and
/// lone surrogates become lowercase `\uXXXX`, everything else is literal.
/// Object keys come out in ECMAScript property order.
///
/// ```
/// use utilify_js_json::{parse, stringify};
///
/// let v = parse(r#"{"b": [1, -0, 1e-7], "a": "\ud800 ", "1": {}}"#).unwrap();
/// assert_eq!(stringify(&v), r#"{"1":{},"b":[1,0,1e-7],"a":"\ud800 "}"#.replace(' ', "\u{2028}"));
/// ```
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, &Indent::NONE, Mode::Json);
    out
}

/// `JSON.stringify(value, null, indent)`: indented JSON text.
///
/// If the gap contains a lone surrogate (only possible with a string indent
/// built from code units, or a 10-unit cut through a surrogate pair), it is
/// replaced by U+FFFD here; use [`stringify_to_js_string`] for the exact
/// UTF-16 result.
///
/// ```
/// use utilify_js_json::{parse, stringify_pretty};
///
/// let v = parse(r#"{"a":[1,2],"b":{},"c":[]}"#).unwrap();
/// assert_eq!(
///     stringify_pretty(&v, 2),
///     "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {},\n  \"c\": []\n}"
/// );
/// ```
pub fn stringify_pretty(value: &Value, indent: impl Into<Indent>) -> String {
    let indent = indent.into();
    let mut out = String::new();
    write_value(&mut out, value, &indent, Mode::Json);
    out
}

/// `JSON.stringify(value, null, indent)` as an exact JavaScript string
/// (UTF-16 code units). Identical to [`stringify_pretty`] unless the gap has
/// lone surrogates.
pub fn stringify_to_js_string(value: &Value, indent: impl Into<Indent>) -> JsString {
    let indent = indent.into();
    let mut out = JsString::new();
    write_value(&mut out, value, &indent, Mode::Json);
    out
}

/// Appends `JSON.stringify(value, null, indent)` to `out` (see
/// [`stringify_pretty`]; [`Indent::NONE`] gives compact output).
pub fn stringify_into(out: &mut String, value: &Value, indent: &Indent) {
    write_value(out, value, indent, Mode::Json);
}

/// Writes `JSON.stringify(value, null, indent)` to a [`core::fmt::Write`]
/// sink as it goes, without building the whole text first (the output is
/// the same as [`stringify_pretty`]; [`Indent::NONE`] gives compact output).
/// Memory beyond the sink is bounded: one small conversion buffer (a few
/// KiB) and one stack entry per open array or object. If the sink fails,
/// the error is returned and nothing more is written; what was already
/// written stays written.
///
/// ```
/// use utilify_js_json::{Indent, parse, stringify_to_fmt};
///
/// let v = parse(r#"{"a":[1,2]}"#).unwrap();
/// let mut out = String::new();
/// stringify_to_fmt(&mut out, &v, &Indent::NONE).unwrap();
/// assert_eq!(out, r#"{"a":[1,2]}"#);
/// ```
pub fn stringify_to_fmt<W: fmt::Write + ?Sized>(
    out: &mut W,
    value: &Value,
    indent: &Indent,
) -> fmt::Result {
    let mut sink = FmtSink {
        out,
        scratch: String::new(),
        result: Ok(()),
    };
    write_value(&mut sink, value, indent, Mode::Json);
    sink.result
}

/// Writes `JSON.stringify(value, null, indent)` as UTF-8 to a
/// [`std::io::Write`] sink as it goes (see [`stringify_to_fmt`]). The
/// writer receives many small writes; wrap it in a `BufWriter` if that
/// matters.
///
/// ```
/// use utilify_js_json::{Indent, parse, stringify_to_writer};
///
/// let v = parse("[true,null]").unwrap();
/// let mut out = Vec::new();
/// stringify_to_writer(&mut out, &v, &Indent::from(1)).unwrap();
/// assert_eq!(out, b"[\n true,\n null\n]");
/// ```
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn stringify_to_writer<W: std::io::Write + ?Sized>(
    out: &mut W,
    value: &Value,
    indent: &Indent,
) -> std::io::Result<()> {
    let mut sink = IoSink {
        out,
        scratch: String::new(),
        result: Ok(()),
    };
    write_value(&mut sink, value, indent, Mode::Json);
    sink.result
}

/// Code units converted per write by the streaming sinks, so a long string
/// never needs a temporary copy of its own size.
const CHUNK_UNITS: usize = 2048;

/// Feeds `units` to `emit` as UTF-8 in chunks of at most `CHUNK_UNITS`
/// units (plus one, so a surrogate pair is never split), converted through
/// `scratch` with the same rules as the `String` sink. Stops at the first
/// error.
fn emit_chunks<E>(
    scratch: &mut String,
    mut units: &[u16],
    mut emit: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    while !units.is_empty() {
        let mut n = units.len().min(CHUNK_UNITS);
        if n < units.len() && is_high_surrogate(units[n - 1]) && is_low_surrogate(units[n]) {
            n += 1;
        }
        let (chunk, rest) = units.split_at(n);
        scratch.clear();
        Sink::push_units(scratch, chunk);
        emit(scratch)?;
        units = rest;
    }
    Ok(())
}

/// A `fmt::Write` sink that remembers the first error and then ignores
/// further output.
struct FmtSink<'w, W: fmt::Write + ?Sized> {
    out: &'w mut W,
    scratch: String,
    result: fmt::Result,
}

impl<W: fmt::Write + ?Sized> Sink for FmtSink<'_, W> {
    fn push_ascii(&mut self, s: &str) {
        if self.result.is_ok() {
            self.result = self.out.write_str(s);
        }
    }
    fn push_units(&mut self, units: &[u16]) {
        if self.result.is_ok() {
            let out = &mut *self.out;
            self.result = emit_chunks(&mut self.scratch, units, |s| out.write_str(s));
        }
    }
}

/// An `io::Write` sink that remembers the first error.
#[cfg(feature = "std")]
struct IoSink<'w, W: std::io::Write + ?Sized> {
    out: &'w mut W,
    scratch: String,
    result: std::io::Result<()>,
}

#[cfg(feature = "std")]
impl<W: std::io::Write + ?Sized> Sink for IoSink<'_, W> {
    fn push_ascii(&mut self, s: &str) {
        if self.result.is_ok() {
            self.result = self.out.write_all(s.as_bytes());
        }
    }
    fn push_units(&mut self, units: &[u16]) {
        if self.result.is_ok() {
            let out = &mut *self.out;
            self.result = emit_chunks(&mut self.scratch, units, |s| out.write_all(s.as_bytes()));
        }
    }
}

/// Output sink: a Rust `String` or a UTF-16 `JsString`.
pub(crate) trait Sink {
    fn push_ascii(&mut self, s: &str);
    /// Code units that need no escaping (well-formed except for the gap).
    fn push_units(&mut self, units: &[u16]);
}

impl Sink for String {
    fn push_ascii(&mut self, s: &str) {
        self.push_str(s);
    }
    fn push_units(&mut self, units: &[u16]) {
        if units.iter().all(|&u| u < 0x80) {
            self.extend(units.iter().map(|&u| char::from(u as u8)));
        } else {
            self.extend(
                char::decode_utf16(units.iter().copied())
                    .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)),
            );
        }
    }
}

impl Sink for JsString {
    fn push_ascii(&mut self, s: &str) {
        self.push_str(s);
    }
    fn push_units(&mut self, units: &[u16]) {
        self.push_code_units(units);
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// QuoteJSONString (ECMA-262 §25.5.2.3).
pub(crate) fn quote<S: Sink>(out: &mut S, units: &[u16]) {
    out.push_ascii("\"");
    let mut run = 0;
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        let esc: Option<&str> = match u {
            0x08 => Some("\\b"),
            0x09 => Some("\\t"),
            0x0A => Some("\\n"),
            0x0C => Some("\\f"),
            0x0D => Some("\\r"),
            0x22 => Some("\\\""),
            0x5C => Some("\\\\"),
            _ => None,
        };
        let needs_unicode = if esc.is_some() {
            false
        } else if u < 0x20 {
            true
        } else if is_high_surrogate(u) {
            if units.get(i + 1).is_some_and(|&n| is_low_surrogate(n)) {
                i += 2;
                continue;
            }
            true
        } else {
            is_low_surrogate(u)
        };
        if esc.is_none() && !needs_unicode {
            i += 1;
            continue;
        }
        out.push_units(&units[run..i]);
        match esc {
            Some(e) => out.push_ascii(e),
            None => {
                let b = [
                    b'\\',
                    b'u',
                    HEX[usize::from(u >> 12)],
                    HEX[usize::from((u >> 8) & 0xF)],
                    HEX[usize::from((u >> 4) & 0xF)],
                    HEX[usize::from(u & 0xF)],
                ];
                out.push_ascii(core::str::from_utf8(&b).unwrap_or("\\ufffd"));
            }
        }
        i += 1;
        run = i;
    }
    out.push_units(&units[run..]);
    out.push_ascii("\"");
}

pub(crate) fn quote_into(out: &mut String, units: &[u16]) {
    quote(out, units);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// JSON.stringify output.
    Json,
    /// Debug output: shows NaN, Infinity and -0.
    Debug,
}

fn write_scalar_number<S: Sink>(out: &mut S, n: f64, mode: Mode, buf: &mut String) {
    if mode == Mode::Json && !n.is_finite() {
        out.push_ascii("null");
        return;
    }
    if mode == Mode::Debug && n == 0.0 && n.is_sign_negative() {
        out.push_ascii("-0");
        return;
    }
    buf.clear();
    write_number(buf, n);
    out.push_ascii(buf);
}

enum Frame<'a> {
    Array(core::slice::Iter<'a, Value>),
    Object(object::Iter<'a>),
}

fn push_indent<S: Sink>(out: &mut S, gap: &[u16], depth: usize) {
    out.push_ascii("\n");
    for _ in 0..depth {
        out.push_units(gap);
    }
}

/// Iterative SerializeJSONProperty / SerializeJSONObject / SerializeJSONArray
/// (ECMA-262 §25.5.2.2, §25.5.2.5, §25.5.2.6).
fn write_value<S: Sink>(out: &mut S, root: &Value, indent: &Indent, mode: Mode) {
    let gap = indent.gap.as_code_units();
    let pretty = indent.newlines;
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut numbuf = String::new();
    let mut first = true; // first element of the innermost open container
    let mut next: Option<&Value> = Some(root);
    loop {
        if let Some(v) = next.take() {
            match v {
                Value::Null => out.push_ascii("null"),
                Value::Bool(true) => out.push_ascii("true"),
                Value::Bool(false) => out.push_ascii("false"),
                Value::Number(n) => write_scalar_number(out, *n, mode, &mut numbuf),
                Value::String(s) => quote(out, s.as_code_units()),
                Value::Array(a) if a.is_empty() => out.push_ascii("[]"),
                Value::Object(o) if o.is_empty() => out.push_ascii("{}"),
                Value::Array(a) => {
                    out.push_ascii("[");
                    stack.push(Frame::Array(a.iter()));
                    first = true;
                }
                Value::Object(o) => {
                    out.push_ascii("{");
                    stack.push(Frame::Object(o.iter()));
                    first = true;
                }
            }
        }
        let depth = stack.len();
        let Some(top) = stack.last_mut() else {
            return;
        };
        let item = match top {
            Frame::Array(it) => it.next().map(|v| (None, v)),
            Frame::Object(it) => it.next().map(|(k, v)| (Some(k), v)),
        };
        match item {
            Some((key, v)) => {
                if !first {
                    out.push_ascii(",");
                }
                first = false;
                if pretty {
                    push_indent(out, gap, depth);
                }
                if let Some(k) = key {
                    quote(out, k.as_code_units());
                    out.push_ascii(if pretty { ": " } else { ":" });
                }
                next = Some(v);
            }
            None => {
                let closing = match top {
                    Frame::Array(_) => "]",
                    Frame::Object(_) => "}",
                };
                stack.pop();
                if pretty {
                    push_indent(out, gap, depth - 1);
                }
                out.push_ascii(closing);
                first = false;
            }
        }
    }
}

fn debug_indent(f: &fmt::Formatter<'_>) -> Indent {
    if f.alternate() {
        Indent::spaces(2.0)
    } else {
        Indent::NONE
    }
}

pub(crate) fn debug_value(v: &Value, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut out = String::new();
    write_value(&mut out, v, &debug_indent(f), Mode::Debug);
    f.write_str(&out)
}

/// Debug output of a container's members (`open` … `close`), reusing the
/// value writer for each member.
fn debug_members<'a>(
    f: &mut fmt::Formatter<'_>,
    open: char,
    close: char,
    members: impl Iterator<Item = (Option<&'a JsString>, &'a Value)>,
) -> fmt::Result {
    let indent = debug_indent(f);
    let pretty = indent.newlines;
    let mut out = String::new();
    out.push(open);
    let mut any = false;
    for (i, (k, v)) in members.enumerate() {
        any = true;
        if i > 0 {
            out.push(',');
        }
        if pretty {
            out.push_str("\n  ");
        }
        if let Some(k) = k {
            quote(&mut out, k.as_code_units());
            out.push_str(if pretty { ": " } else { ":" });
        }
        let mut item = String::new();
        write_value(&mut item, v, &indent, Mode::Debug);
        // Strings never contain raw newlines (they are escaped).
        out.push_str(&item.replace('\n', "\n  "));
    }
    if pretty && any {
        out.push('\n');
    }
    out.push(close);
    f.write_str(&out)
}

pub(crate) fn debug_array(a: &Array, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    debug_members(f, '[', ']', a.iter().map(|v| (None, v)))
}

pub(crate) fn debug_object(o: &Object, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    debug_members(f, '{', '}', o.iter().map(|(k, v)| (Some(k), v)))
}
