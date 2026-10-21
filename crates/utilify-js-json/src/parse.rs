//! JSON text → [`Value`] (RFC 8259 / ECMA-404), with a `JSON.parse` mode.

use crate::error::{Error, Position, SyntaxErrorKind};
use crate::number::{Decimal, decimal_to_f64};
use crate::object::Object;
use crate::prelude::*;
use crate::string::{JsString, first_lone_surrogate, is_high_surrogate, is_low_surrogate};
use crate::value::{Array, Value};

/// The default [`ParseOptions::max_depth`].
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// How to parse JSON text.
///
/// Two presets cover the common cases; builder methods adjust single rules:
///
/// * [`ParseOptions::STRICT`] (the default, used by [`parse`]): exactly
///   the RFC 8259 grammar. Rejects a byte order mark, numbers too large for
///   a double, invalid UTF-8 and (for UTF-16 input) unpaired surrogates in
///   the raw text.
/// * [`ParseOptions::JSON_PARSE`] (used by [`json_parse`]): JavaScript's
///   `JSON.parse` as implemented by V8 (Node.js 24): huge numbers become
///   `Infinity`, raw lone surrogates are accepted inside strings of UTF-16
///   input, and syntax errors carry V8's exact message.
///
/// Both presets share the grammar, so they accept and reject the same texts
/// apart from those differences. Parsing never uses recursion; nesting is
/// limited by [`ParseOptions::max_depth`] (default 1024).
///
/// ```
/// use utilify_js_json::{ParseOptions, Value};
///
/// let err = ParseOptions::JSON_PARSE.parse("[1, 2,]").unwrap_err();
/// assert_eq!(err.to_string(), r#"Unexpected token ']', "[1, 2,]" is not valid JSON"#);
///
/// let v = ParseOptions::JSON_PARSE.parse("1e400").unwrap();
/// assert_eq!(v, Value::Number(f64::INFINITY));
/// assert!(ParseOptions::STRICT.parse("1e400").is_err());
///
/// let shallow = ParseOptions::strict().max_depth(2);
/// assert!(shallow.parse("[[1]]").is_ok());
/// assert!(shallow.parse("[[[1]]]").is_err());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParseOptions {
    max_depth: usize,
    allow_bom: bool,
    allow_infinity: bool,
    allow_lone_surrogates: bool,
    reject_lone_surrogate_escapes: bool,
    js_messages: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions::STRICT
    }
}

impl ParseOptions {
    /// RFC 8259 strict parsing (the default).
    pub const STRICT: ParseOptions = ParseOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        allow_bom: false,
        allow_infinity: false,
        allow_lone_surrogates: false,
        reject_lone_surrogate_escapes: false,
        js_messages: false,
    };

    /// `JSON.parse` compatibility (V8 / Node.js 24), including error messages.
    pub const JSON_PARSE: ParseOptions = ParseOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        allow_bom: false,
        allow_infinity: true,
        allow_lone_surrogates: true,
        reject_lone_surrogate_escapes: false,
        js_messages: true,
    };

    /// Same as [`ParseOptions::STRICT`].
    #[must_use]
    pub const fn strict() -> Self {
        ParseOptions::STRICT
    }

    /// Same as [`ParseOptions::JSON_PARSE`].
    #[must_use]
    pub const fn json_parse() -> Self {
        ParseOptions::JSON_PARSE
    }

    /// Maximum nesting of arrays and objects (`[]` has depth 1, a scalar 0).
    /// Exceeding it is [`Error::DepthLimitExceeded`]. Parsing, dropping and
    /// serialising are iterative, so large limits are safe for the stack;
    /// the limit bounds work on hostile input. `usize::MAX` disables it.
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Skip one leading U+FEFF byte order mark (RFC 8259 §8.1 allows
    /// parsers to ignore it). Off in both presets (`JSON.parse` rejects it).
    #[must_use]
    pub const fn allow_bom(mut self, yes: bool) -> Self {
        self.allow_bom = yes;
        self
    }

    /// Accept numbers whose magnitude overflows a double, giving `±Infinity`
    /// (what `JSON.parse` does). When off, they are
    /// [`Error::NumberOutOfRange`]. Underflow always rounds to `0`/`-0`.
    #[must_use]
    pub const fn allow_infinity(mut self, yes: bool) -> Self {
        self.allow_infinity = yes;
        self
    }

    /// For UTF-16 input: accept unpaired surrogate code units in the raw text
    /// (they can then only appear inside strings, as in `JSON.parse`). When
    /// off, they are [`Error::InvalidUnicode`]. UTF-8 input cannot contain
    /// them.
    #[must_use]
    pub const fn allow_lone_surrogates(mut self, yes: bool) -> Self {
        self.allow_lone_surrogates = yes;
        self
    }

    /// Reject `\uXXXX` escapes that leave an unpaired surrogate in a string
    /// (RFC 8259 §8.2 warns these are unpredictable). An escaped surrogate is
    /// paired if the decoded string has its other half next to it, whether
    /// that half was escaped or (in UTF-16 input) a raw code unit. Raw lone
    /// surrogates are governed by
    /// [`allow_lone_surrogates`](Self::allow_lone_surrogates) instead. Off in
    /// both presets: the grammar allows them and [`JsString`] stores them
    /// exactly.
    #[must_use]
    pub const fn reject_lone_surrogate_escapes(mut self, yes: bool) -> Self {
        self.reject_lone_surrogate_escapes = yes;
        self
    }

    /// Attach V8's `JSON.parse` message to syntax errors (see
    /// [`Error::js_message`]); `Display` then shows it.
    #[must_use]
    pub const fn js_messages(mut self, yes: bool) -> Self {
        self.js_messages = yes;
        self
    }

    /// The configured depth limit.
    #[must_use]
    pub const fn depth_limit(&self) -> usize {
        self.max_depth
    }

    /// Whether a leading byte order mark is skipped.
    #[must_use]
    pub const fn allows_bom(&self) -> bool {
        self.allow_bom
    }

    /// Whether overflowing numbers become `±Infinity`.
    #[must_use]
    pub const fn allows_infinity(&self) -> bool {
        self.allow_infinity
    }

    /// Whether raw lone surrogates are accepted in UTF-16 input.
    #[must_use]
    pub const fn allows_lone_surrogates(&self) -> bool {
        self.allow_lone_surrogates
    }

    /// Whether lone surrogate escapes are rejected.
    #[must_use]
    pub const fn rejects_lone_surrogate_escapes(&self) -> bool {
        self.reject_lone_surrogate_escapes
    }

    /// Whether V8 messages are attached to syntax errors.
    #[must_use]
    pub const fn has_js_messages(&self) -> bool {
        self.js_messages
    }

    /// Parses JSON text given as a Rust string.
    ///
    /// Error positions count bytes. With JS messages on, positions inside the
    /// message count UTF-16 code units, as in JavaScript.
    pub fn parse(&self, text: &str) -> Result<Value, Error> {
        let mut start = 0;
        if self.allow_bom && text.starts_with('\u{FEFF}') {
            start = 3;
        }
        Parser {
            src: Utf8Src(text),
            pos: start,
            opts: self,
            num_buf: String::new(),
        }
        .run()
    }

    /// Parses JSON text given as bytes, which must be UTF-8 (RFC 8259 §8.1).
    pub fn parse_bytes(&self, bytes: &[u8]) -> Result<Value, Error> {
        match core::str::from_utf8(bytes) {
            Ok(text) => self.parse(text),
            Err(e) => {
                let valid = &bytes[..e.valid_up_to()];
                let (line, column) = line_col(valid.len(), |i| valid.get(i).map(|&b| u32::from(b)));
                Err(Error::InvalidUnicode {
                    position: Position {
                        offset: e.valid_up_to(),
                        line,
                        column,
                    },
                })
            }
        }
    }

    /// Parses JSON text given as UTF-16 code units (a JavaScript string).
    /// Error positions count code units.
    pub fn parse_utf16(&self, units: &[u16]) -> Result<Value, Error> {
        if !self.allow_lone_surrogates {
            if let Some(i) = first_lone_surrogate(units) {
                let (line, column) = line_col(i, |k| units.get(k).map(|&u| u32::from(u)));
                return Err(Error::InvalidUnicode {
                    position: Position {
                        offset: i,
                        line,
                        column,
                    },
                });
            }
        }
        let mut start = 0;
        if self.allow_bom && units.first() == Some(&0xFEFF) {
            start = 1;
        }
        Parser {
            src: Utf16Src(units),
            pos: start,
            opts: self,
            num_buf: String::new(),
        }
        .run()
    }

    /// Parses a [`JsString`] (see [`ParseOptions::parse_utf16`]).
    pub fn parse_js_string(&self, text: &JsString) -> Result<Value, Error> {
        self.parse_utf16(text.as_code_units())
    }
}

/// Parses JSON text strictly per RFC 8259 ([`ParseOptions::STRICT`]).
///
/// ```
/// let v = utilify_js_json::parse(r#"{"a": [true, null, -1.5e2]}"#).unwrap();
/// assert_eq!(v.to_string(), r#"{"a":[true,null,-150]}"#);
/// assert!(utilify_js_json::parse("[1,]").is_err());
/// ```
pub fn parse(text: &str) -> Result<Value, Error> {
    ParseOptions::STRICT.parse(text)
}

/// Parses UTF-8 bytes strictly per RFC 8259 ([`ParseOptions::STRICT`]).
pub fn parse_bytes(bytes: &[u8]) -> Result<Value, Error> {
    ParseOptions::STRICT.parse_bytes(bytes)
}

/// Parses UTF-16 code units strictly per RFC 8259 ([`ParseOptions::STRICT`]).
pub fn parse_utf16(units: &[u16]) -> Result<Value, Error> {
    ParseOptions::STRICT.parse_utf16(units)
}

/// Parses like JavaScript's `JSON.parse(text)` ([`ParseOptions::JSON_PARSE`]).
///
/// ```
/// let err = utilify_js_json::json_parse("{\"a\":1,}").unwrap_err();
/// assert_eq!(
///     err.to_string(),
///     "Expected double-quoted property name in JSON at position 7 (line 1 column 8)"
/// );
/// ```
pub fn json_parse(text: &str) -> Result<Value, Error> {
    ParseOptions::JSON_PARSE.parse(text)
}

/// A number token's value as `JSON.parse` reads it (overflow to
/// `±Infinity`), or `None` if `text` is not exactly one number. Any length:
/// the conversion is linear in the token.
#[cfg(feature = "serde_json")]
pub(crate) fn number_from_text(text: &str) -> Option<f64> {
    let token = text.as_bytes();
    if !matches!(token.first(), Some(b'-' | b'0'..=b'9')) {
        return None;
    }
    match ParseOptions::JSON_PARSE.js_messages(false).parse(text) {
        Ok(Value::Number(n)) if !text.ends_with(|c: char| c.is_ascii_whitespace()) => Some(n),
        _ => None,
    }
}

/// Line and column (1-based, in units) of `offset`; a line break is LF, CR
/// or CR LF.
fn line_col(offset: usize, at: impl Fn(usize) -> Option<u32>) -> (usize, usize) {
    let mut line = 1;
    let mut line_start = 0;
    let mut i = 0;
    while i < offset {
        match at(i) {
            Some(0x0A) => {
                line += 1;
                line_start = i + 1;
            }
            Some(0x0D) => {
                if i + 1 < offset && at(i + 1) == Some(0x0A) {
                    i += 1;
                }
                line += 1;
                line_start = i + 1;
            }
            None => break,
            _ => {}
        }
        i += 1;
    }
    (line, offset - line_start + 1)
}

/// The input text, as UTF-8 or UTF-16.
trait Source {
    fn len(&self) -> usize;
    /// The unit at `i` (byte or code unit), widened.
    fn at(&self, i: usize) -> Option<u32>;
    /// Appends the text `a..b` (containing no quote, backslash or control
    /// character) to `out` as UTF-16.
    fn push_run(&self, a: usize, b: usize, out: &mut Vec<u16>);
    /// The character starting at `i` (U+FFFD for a lone surrogate).
    fn char_at(&self, i: usize) -> char;
    /// What a V8 message needs about the error at unit `i`, without copying
    /// the input.
    fn js_view(&self, i: usize) -> JsView;
}

struct Utf8Src<'a>(&'a str);
struct Utf16Src<'a>(&'a [u16]);

impl Source for Utf8Src<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
    #[inline]
    fn at(&self, i: usize) -> Option<u32> {
        self.0.as_bytes().get(i).map(|&b| u32::from(b))
    }
    fn push_run(&self, a: usize, b: usize, out: &mut Vec<u16>) {
        let bytes = &self.0.as_bytes()[a..b];
        if bytes.is_ascii() {
            out.extend(bytes.iter().map(|&b| u16::from(b)));
        } else if let Some(s) = self.0.get(a..b) {
            out.extend(s.encode_utf16());
        }
    }
    fn char_at(&self, i: usize) -> char {
        self.0
            .get(i..)
            .and_then(|s| s.chars().next())
            .unwrap_or(char::REPLACEMENT_CHARACTER)
    }
    fn js_view(&self, i: usize) -> JsView {
        let text = self.0;
        let mut i = i.min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        let (before, after) = text.split_at(i);
        let p = before.encode_utf16().count();
        let len = p + after.encode_utf16().count();
        // Line breaks are ASCII, so lines can be found on bytes; the column
        // counts UTF-16 units from the line start.
        let (line, byte_col) = line_col(i, |k| text.as_bytes().get(k).map(|&b| u32::from(b)));
        let line_start = i - (byte_col - 1);
        let column = text
            .get(line_start..i)
            .map_or(0, |l| l.encode_utf16().count())
            + 1;
        let (start, end) = window(p, len);
        // Units start..p: the last `p - start` units before the error (a
        // pair may be cut in half, as V8's slice would).
        let mut back: Vec<u16> = Vec::new();
        for c in before.chars().rev() {
            if back.len() >= p - start {
                break;
            }
            let mut buf = [0u16; 2];
            back.extend(c.encode_utf16(&mut buf).iter().rev());
        }
        back.truncate(p - start);
        back.reverse();
        let mut units = back;
        let want = end - start;
        for c in after.chars() {
            if units.len() >= want {
                break;
            }
            let mut buf = [0u16; 2];
            units.extend_from_slice(c.encode_utf16(&mut buf));
        }
        units.truncate(want);
        JsView {
            len,
            p,
            start,
            units,
            line,
            column,
        }
    }
}

impl Source for Utf16Src<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
    #[inline]
    fn at(&self, i: usize) -> Option<u32> {
        self.0.get(i).map(|&u| u32::from(u))
    }
    fn push_run(&self, a: usize, b: usize, out: &mut Vec<u16>) {
        out.extend_from_slice(&self.0[a..b]);
    }
    fn char_at(&self, i: usize) -> char {
        char::decode_utf16(self.0.get(i..).unwrap_or(&[]).iter().copied())
            .next()
            .and_then(Result::ok)
            .unwrap_or(char::REPLACEMENT_CHARACTER)
    }
    fn js_view(&self, i: usize) -> JsView {
        let len = self.0.len();
        let p = i.min(len);
        let (start, end) = window(p, len);
        let (line, column) = line_col(p, |k| self.0.get(k).map(|&u| u32::from(u)));
        JsView {
            len,
            p,
            start,
            units: self.0[start..end].to_vec(),
            line,
            column,
        }
    }
}

enum Frame {
    Array(Vec<Value>),
    Object(Object, JsString),
}

struct Parser<'o, S> {
    src: S,
    pos: usize,
    opts: &'o ParseOptions,
    /// Scratch space for [`decimal_to_f64`].
    num_buf: String,
}

const SPECIAL_WHOLE_INPUTS: [&str; 4] = ["Infinity", "undefined", "NaN", "[object Object]"];

/// Inputs up to this many UTF-16 units are quoted whole in V8 messages.
const MAX_WHOLE: usize = 20;
/// Otherwise V8 quotes this many units either side of the error.
const CONTEXT: usize = 10;

/// The part of the input a V8 message quotes, in UTF-16 units:
/// `start..end` around `p`.
fn window(p: usize, len: usize) -> (usize, usize) {
    if len <= MAX_WHOLE {
        (0, len)
    } else {
        (p.saturating_sub(CONTEXT), (p + CONTEXT).min(len))
    }
}

/// What a V8 message needs: the input's UTF-16 length, the error's UTF-16
/// offset `p`, line and column (in UTF-16 units) and the quoted units
/// `units` (which start at offset `start`). At most `2 * CONTEXT` (or
/// `MAX_WHOLE`) units are copied, whatever the input size.
struct JsView {
    len: usize,
    p: usize,
    start: usize,
    units: Vec<u16>,
    line: usize,
    column: usize,
}

impl JsView {
    fn unit(&self, k: usize) -> Option<u16> {
        k.checked_sub(self.start)
            .and_then(|r| self.units.get(r))
            .copied()
    }
}

/// V8's message for a syntax error (observed black-box from Node.js 24; see
/// the reference fixtures).
fn v8_message(kind: SyntaxErrorKind, v: &JsView) -> JsString {
    let mut m = JsString::new();
    let p = v.p;
    let unit = v.unit(p);
    let token_like = match kind {
        SyntaxErrorKind::UnexpectedCharacter(_) => true,
        // V8 classifies the character after a backslash with a Latin-1
        // table; anything above U+00FF is reported as an unexpected token.
        SyntaxErrorKind::InvalidEscape => unit.is_some_and(|c| c > 0xFF),
        _ => false,
    };
    let text = match (token_like, unit) {
        (_, None) if kind == SyntaxErrorKind::UnexpectedEnd => {
            m.push_str(kind.v8_text());
            return m;
        }
        (true, Some(0x22)) => "Unexpected string",
        (true, Some(0x2D | 0x30..=0x39)) => "Unexpected number",
        (true, Some(t)) => {
            // `units` is the whole input when it is short.
            if v.len <= MAX_WHOLE
                && SPECIAL_WHOLE_INPUTS
                    .iter()
                    .any(|s| s.encode_utf16().eq(v.units.iter().copied()))
            {
                m.push_str("\"");
                m.push_code_units(&v.units);
                m.push_str("\" is not valid JSON");
                return m;
            }
            m.push_str("Unexpected token '");
            m.push_code_unit(t);
            m.push_str("', ");
            if v.len > MAX_WHOLE && p >= CONTEXT {
                m.push_str("...");
            }
            m.push_str("\"");
            m.push_code_units(&v.units);
            m.push_str("\"");
            if v.len > MAX_WHOLE && v.start + v.units.len() < v.len {
                m.push_str("...");
            }
            m.push_str(" is not valid JSON");
            return m;
        }
        _ => kind.v8_text(),
    };
    let in_json = if kind == SyntaxErrorKind::TrailingCharacters {
        ""
    } else {
        " in JSON"
    };
    m.push_str(&format!(
        "{text}{in_json} at position {p} (line {} column {})",
        v.line, v.column
    ));
    m
}

fn is_ws(c: u32) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0A | 0x0D)
}

fn is_digit(c: Option<u32>) -> bool {
    matches!(c, Some(0x30..=0x39))
}

fn hex_val(c: u32) -> Option<u16> {
    match c {
        0x30..=0x39 => Some((c - 0x30) as u16),
        0x41..=0x46 => Some((c - 0x41 + 10) as u16),
        0x61..=0x66 => Some((c - 0x61 + 10) as u16),
        _ => None,
    }
}

impl<S: Source> Parser<'_, S> {
    fn position(&self, offset: usize) -> Position {
        let (line, column) = line_col(offset, |i| self.src.at(i));
        Position {
            offset,
            line,
            column,
        }
    }

    fn syntax(&self, kind: SyntaxErrorKind, offset: usize) -> Error {
        let js_message = if self.opts.js_messages {
            Some(v8_message(kind, &self.src.js_view(offset)))
        } else {
            None
        };
        Error::Syntax {
            kind,
            position: self.position(offset),
            js_message,
        }
    }

    fn unexpected_here(&self) -> Error {
        match self.src.at(self.pos) {
            None => self.syntax(SyntaxErrorKind::UnexpectedEnd, self.pos),
            Some(_) => self.syntax(
                SyntaxErrorKind::UnexpectedCharacter(self.src.char_at(self.pos)),
                self.pos,
            ),
        }
    }

    #[inline]
    fn peek(&self) -> Option<u32> {
        self.src.at(self.pos)
    }

    #[inline]
    fn skip_ws(&mut self) {
        while let Some(c) = self.src.at(self.pos) {
            if is_ws(c) {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn enter(&self, depth: usize) -> Result<(), Error> {
        if depth >= self.opts.max_depth {
            Err(Error::DepthLimitExceeded {
                limit: self.opts.max_depth,
                position: self.position(self.pos),
            })
        } else {
            Ok(())
        }
    }

    /// After the name of a member: `ws : ws`. Leaves `pos` at the value.
    fn colon(&mut self) -> Result<(), Error> {
        self.skip_ws();
        if self.peek() != Some(u32::from(b':')) {
            return Err(self.syntax(SyntaxErrorKind::ExpectedColon, self.pos));
        }
        self.pos += 1;
        Ok(())
    }

    fn run(mut self) -> Result<Value, Error> {
        let mut stack: Vec<Frame> = Vec::new();
        'value: loop {
            self.skip_ws();
            let mut value = match self.peek() {
                None => return Err(self.syntax(SyntaxErrorKind::UnexpectedEnd, self.pos)),
                Some(0x5B) => {
                    // '['
                    self.enter(stack.len())?;
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(0x5D) {
                        self.pos += 1;
                        Value::Array(Array::new())
                    } else {
                        stack.push(Frame::Array(Vec::new()));
                        continue 'value;
                    }
                }
                Some(0x7B) => {
                    // '{'
                    self.enter(stack.len())?;
                    self.pos += 1;
                    self.skip_ws();
                    match self.peek() {
                        Some(0x7D) => {
                            self.pos += 1;
                            Value::Object(Object::new())
                        }
                        Some(0x22) => {
                            let key = self.string()?;
                            self.colon()?;
                            stack.push(Frame::Object(Object::new(), key));
                            continue 'value;
                        }
                        _ => {
                            return Err(
                                self.syntax(SyntaxErrorKind::ExpectedPropertyNameOrBrace, self.pos)
                            );
                        }
                    }
                }
                Some(0x22) => Value::String(self.string()?),
                Some(0x2D | 0x30..=0x39) => Value::Number(self.number()?),
                Some(0x74) => {
                    self.literal(b"true")?;
                    Value::Bool(true)
                }
                Some(0x66) => {
                    self.literal(b"false")?;
                    Value::Bool(false)
                }
                Some(0x6E) => {
                    self.literal(b"null")?;
                    Value::Null
                }
                Some(_) => return Err(self.unexpected_here()),
            };
            // A value is complete: attach it to the innermost container and
            // close containers as far as the input says.
            loop {
                match stack.last_mut() {
                    None => {
                        self.skip_ws();
                        if self.pos < self.src.len() {
                            return Err(self.syntax(SyntaxErrorKind::TrailingCharacters, self.pos));
                        }
                        return Ok(value);
                    }
                    Some(Frame::Array(items)) => {
                        items.push(value);
                        self.skip_ws();
                        match self.peek() {
                            Some(0x2C) => {
                                self.pos += 1;
                                continue 'value;
                            }
                            Some(0x5D) => {
                                self.pos += 1;
                                value = match stack.pop() {
                                    Some(Frame::Array(items)) => Value::Array(Array::from(items)),
                                    _ => Value::Null,
                                };
                            }
                            _ => {
                                return Err(
                                    self.syntax(SyntaxErrorKind::ExpectedCommaOrBracket, self.pos)
                                );
                            }
                        }
                    }
                    Some(Frame::Object(obj, key)) => {
                        obj.insert(core::mem::take(key), value);
                        self.skip_ws();
                        match self.peek() {
                            Some(0x2C) => {
                                self.pos += 1;
                                self.skip_ws();
                                if self.peek() != Some(0x22) {
                                    return Err(self
                                        .syntax(SyntaxErrorKind::ExpectedPropertyName, self.pos));
                                }
                                *key = self.string()?;
                                self.colon()?;
                                continue 'value;
                            }
                            Some(0x7D) => {
                                self.pos += 1;
                                value = match stack.pop() {
                                    Some(Frame::Object(obj, _)) => Value::Object(obj),
                                    _ => Value::Null,
                                };
                            }
                            _ => {
                                return Err(
                                    self.syntax(SyntaxErrorKind::ExpectedCommaOrBrace, self.pos)
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn literal(&mut self, word: &[u8]) -> Result<(), Error> {
        for &b in word {
            match self.peek() {
                Some(c) if c == u32::from(b) => self.pos += 1,
                _ => return Err(self.unexpected_here()),
            }
        }
        Ok(())
    }

    /// number = [ minus ] int [ frac ] [ exp ]  (RFC 8259 §6)
    fn number(&mut self) -> Result<f64, Error> {
        let start = self.pos;
        let negative = self.peek() == Some(0x2D);
        if negative {
            self.pos += 1;
        }
        match self.peek() {
            Some(0x30) => {
                self.pos += 1;
                if is_digit(self.peek()) {
                    return Err(self.syntax(SyntaxErrorKind::LeadingZero, self.pos));
                }
            }
            Some(0x31..=0x39) => {
                while is_digit(self.peek()) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.syntax(SyntaxErrorKind::MissingIntegerDigits, self.pos)),
        }
        let int_end = self.pos;
        let mut frac = int_end..int_end;
        if self.peek() == Some(0x2E) {
            self.pos += 1;
            if !is_digit(self.peek()) {
                return Err(self.syntax(SyntaxErrorKind::MissingFractionDigits, self.pos));
            }
            let frac_start = self.pos;
            while is_digit(self.peek()) {
                self.pos += 1;
            }
            frac = frac_start..self.pos;
        }
        let mut exp = self.pos..self.pos;
        let mut exp_negative = false;
        let has_exp = matches!(self.peek(), Some(0x65 | 0x45));
        if has_exp {
            self.pos += 1;
            if matches!(self.peek(), Some(0x2B | 0x2D)) {
                exp_negative = self.peek() == Some(0x2D);
                self.pos += 1;
            }
            if !is_digit(self.peek()) {
                return Err(self.syntax(SyntaxErrorKind::MissingExponentDigits, self.pos));
            }
            let exp_start = self.pos;
            while is_digit(self.peek()) {
                self.pos += 1;
            }
            exp = exp_start..self.pos;
        }
        let digits_start = if negative { start + 1 } else { start };
        if frac.is_empty() && !has_exp && int_end - digits_start <= 15 {
            let mut v: i64 = 0;
            for i in digits_start..int_end {
                v = v * 10 + i64::from(self.src.at(i).unwrap_or(0x30) - 0x30);
            }
            let f = v as f64;
            return Ok(if negative { -f } else { f });
        }
        let src = &self.src;
        let n = decimal_to_f64(
            &Decimal {
                negative,
                int: digits_start..int_end,
                frac,
                exp,
                exp_negative,
            },
            // Every unit in these ranges is an ASCII digit (validated above).
            |i| src.at(i).map_or(0, |u| (u as u8).wrapping_sub(b'0')),
            &mut self.num_buf,
        );
        if n.is_infinite() && !self.opts.allow_infinity {
            return Err(Error::NumberOutOfRange {
                position: self.position(start),
            });
        }
        Ok(n)
    }

    /// string = quotation-mark *char quotation-mark  (RFC 8259 §7).
    /// `pos` is at the opening quote.
    fn string(&mut self) -> Result<JsString, Error> {
        self.pos += 1;
        let mut out: Vec<u16> = Vec::new();
        let check = self.opts.reject_lone_surrogate_escapes;
        // For `reject_lone_surrogate_escapes`: (index in `out`, backslash
        // offset) of every escaped surrogate. They are judged against the
        // decoded string once it is complete, so an escape paired with an
        // adjacent raw surrogate (UTF-16 input) counts as paired.
        let mut escaped_surrogates: Vec<(usize, usize)> = Vec::new();
        loop {
            let run_start = self.pos;
            while let Some(c) = self.src.at(self.pos) {
                if c == 0x22 || c == 0x5C || c < 0x20 {
                    break;
                }
                self.pos += 1;
            }
            if self.pos > run_start {
                self.src.push_run(run_start, self.pos, &mut out);
            }
            match self.peek() {
                None => return Err(self.syntax(SyntaxErrorKind::UnterminatedString, self.pos)),
                Some(0x22) => {
                    if let Some(&(_, backslash)) = escaped_surrogates
                        .iter()
                        .find(|&&(i, _)| is_lone_surrogate_at(&out, i))
                    {
                        return Err(Error::LoneSurrogateEscape {
                            position: self.position(backslash),
                        });
                    }
                    self.pos += 1;
                    return Ok(JsString::from(out));
                }
                Some(0x5C) => {
                    let backslash = self.pos;
                    self.pos += 1;
                    let unit = match self.peek() {
                        None => return Err(self.syntax(SyntaxErrorKind::UnexpectedEnd, self.pos)),
                        Some(0x22) => 0x22,
                        Some(0x5C) => 0x5C,
                        Some(0x2F) => 0x2F,
                        Some(0x62) => 0x08,
                        Some(0x66) => 0x0C,
                        Some(0x6E) => 0x0A,
                        Some(0x72) => 0x0D,
                        Some(0x74) => 0x09,
                        Some(0x75) => {
                            let mut v: u16 = 0;
                            for _ in 0..4 {
                                self.pos += 1;
                                match self.peek().and_then(hex_val) {
                                    Some(h) => v = (v << 4) | h,
                                    None => {
                                        return Err(self.syntax(
                                            SyntaxErrorKind::InvalidUnicodeEscape,
                                            self.pos,
                                        ));
                                    }
                                }
                            }
                            v
                        }
                        Some(_) => {
                            return Err(self.syntax(SyntaxErrorKind::InvalidEscape, self.pos));
                        }
                    };
                    self.pos += 1;
                    if check && (is_high_surrogate(unit) || is_low_surrogate(unit)) {
                        escaped_surrogates.push((out.len(), backslash));
                    }
                    out.push(unit);
                }
                Some(_) => return Err(self.syntax(SyntaxErrorKind::ControlCharacter, self.pos)),
            }
        }
    }
}

/// Whether the surrogate code unit at `units[i]` is unpaired: a high
/// surrogate not followed by a low one, or a low surrogate not preceded by a
/// high one (the well-formedness rule of Unicode §3.9, D91).
fn is_lone_surrogate_at(units: &[u16], i: usize) -> bool {
    let Some(&u) = units.get(i) else {
        return false;
    };
    if is_high_surrogate(u) {
        !units.get(i + 1).is_some_and(|&n| is_low_surrogate(n))
    } else {
        i.checked_sub(1)
            .and_then(|p| units.get(p))
            .is_none_or(|&p| !is_high_surrogate(p))
    }
}
