//! Parsing diagnostic notation (RFC 8949 §8, §8.1, with the RFC 8610
//! Appendix G extensions).

use alloc::string::String;
use alloc::vec::Vec;

use crate::decode::DEFAULT_MAX_DEPTH;
use crate::encode::EncodeOptions;
use crate::error::{Error, ErrorKind};
use crate::value::{Array, Map, Simple, TaggedValue, Value};

/// Options for parsing diagnostic notation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseOptions {
    max_depth: usize,
    max_integer_digits: usize,
}

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions::new()
    }
}

impl ParseOptions {
    /// Nesting limit [`DEFAULT_MAX_DEPTH`]; integer literals of at most
    /// 1000 digits.
    pub const fn new() -> Self {
        ParseOptions {
            max_depth: DEFAULT_MAX_DEPTH,
            max_integer_digits: 1000,
        }
    }

    /// Nesting limit for arrays, maps, tags and `<< >>`. Parsing never
    /// recurses, so this bounds work, not stack use.
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Limit on the digits of an integer literal (bignum conversion is
    /// quadratic in the number of digits).
    pub const fn max_integer_digits(mut self, digits: usize) -> Self {
        self.max_integer_digits = digits;
        self
    }
}

/// Parses one data item in diagnostic notation.
///
/// Accepts what [`Value`]'s `Display` prints, the notation of RFC 8949
/// §8 and §8.1 (including the `_` indefinite-length indicator; encoding
/// indicators `_0`..`_3` are accepted and ignored, as the data model does
/// not keep argument widths), and the RFC 8610 Appendix G extensions: byte
/// strings `h'..'` (with spaces), `b64'..'` (either alphabet, padding
/// optional), `b32'..'`, `h32'..'`, `'text'`, embedded CBOR `<< .. >>`,
/// and `/ comments /`. Integers beyond the basic range become bignums.
///
/// ```
/// use utilify_cbor::{diag, encode, Value};
///
/// let v = diag::parse(r#"{_ "a": 1, "b": [_ 2, 3]}"#)?;
/// assert_eq!(encode(&v), [0xbf, 0x61, 0x61, 0x01, 0x61, 0x62, 0x9f, 0x02, 0x03, 0xff, 0xff]);
/// let v: Value = "<< 1, h'02' >>".parse()?;
/// assert_eq!(v, Value::Bytes(vec![0x01, 0x41, 0x02]));
/// assert_eq!(diag::parse("18446744073709551616")?.to_string(), "2(h'010000000000000000')");
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
///
/// Comments (G.6) are allowed in prefixed byte strings. In `b64''`, `/` is
/// both a comment delimiter and a base64 digit: the literal is read both
/// ways, the one valid reading is used, and a literal that is valid both
/// ways with different results is rejected (use base64url, whose `_`
/// replaces `/`, or move the comment out of the literal). Padding must be
/// exactly what completes the last group, and base64 and base64url
/// characters are not mixed (RFC 4648).
///
/// ```
/// use utilify_cbor::diag;
///
/// // Only the comment reading is valid base64.
/// assert_eq!(diag::parse("b64'AQ /two bytes/ I='")?.to_string(), "h'0102'");
/// // Only the data reading is (the second '/' never closes a comment).
/// assert_eq!(diag::parse("b64'a/8='")?.to_string(), "h'6bff'");
/// // Valid both ways, with different bytes: rejected.
/// assert!(diag::parse("b64'AB/CD/EF'").is_err());
/// // Concatenation (G.4): text may contain byte string notation.
/// assert_eq!(diag::parse(r#""Hello" h'20' "world""#)?.to_string(), r#""Hello world""#);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn parse(text: &str) -> Result<Value, Error> {
    parse_with(text, &ParseOptions::new())
}

/// [`parse`] with options.
pub fn parse_with(text: &str, opts: &ParseOptions) -> Result<Value, Error> {
    let mut p = Parser::new(text, opts);
    let v = p.value()?;
    p.ws()?;
    if p.pos != p.s.len() {
        return Err(p.err("unexpected text after the data item"));
    }
    Ok(v)
}

/// Parses a CBOR sequence in diagnostic notation: items separated by
/// commas (RFC 8742 §4.2), possibly none.
pub fn parse_sequence(text: &str, opts: &ParseOptions) -> Result<Vec<Value>, Error> {
    let mut p = Parser::new(text, opts);
    let mut out = Vec::new();
    p.ws()?;
    if p.pos == p.s.len() {
        return Ok(out);
    }
    loop {
        out.push(p.value()?);
        p.ws()?;
        if p.pos == p.s.len() {
            return Ok(out);
        }
        p.expect(b',')?;
    }
}

impl core::str::FromStr for Value {
    type Err = Error;

    /// [`diag::parse`](crate::diag::parse).
    fn from_str(s: &str) -> Result<Value, Error> {
        parse(s)
    }
}

enum Frame {
    Array {
        items: Array,
        indefinite: bool,
    },
    Map {
        map: Map,
        key: Option<Value>,
        indefinite: bool,
    },
    Tag(u64),
    Embedded(Vec<Value>),
}

struct Parser<'a> {
    s: &'a [u8],
    text: &'a str,
    pos: usize,
    opts: &'a ParseOptions,
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// `mag = mag * base + digit` on a big-endian magnitude.
fn mul_add(mag: &mut Vec<u8>, base: u32, digit: u32) {
    let mut carry = digit;
    for b in mag.iter_mut().rev() {
        let x = (*b as u32) * base + carry;
        *b = x as u8;
        carry = x >> 8;
    }
    while carry > 0 {
        mag.insert(0, carry as u8);
        carry >>= 8;
    }
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, opts: &'a ParseOptions) -> Self {
        Parser {
            s: text.as_bytes(),
            text,
            pos: 0,
            opts,
        }
    }

    fn err_at(&self, reason: &'static str, at: usize) -> Error {
        let before = &self.text[..self.text.floor_char_boundary_compat(at)];
        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        Error::at(ErrorKind::Syntax { reason }, at).with_line_column(line, col)
    }

    fn err(&self, reason: &'static str) -> Error {
        self.err_at(reason, self.pos)
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn starts(&self, lit: &str) -> bool {
        self.s[self.pos..].starts_with(lit.as_bytes())
    }

    /// Skips whitespace and `/ comments /`.
    fn ws(&mut self) -> Result<(), Error> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.pos += 1,
                Some(b'/') => {
                    let start = self.pos;
                    self.pos += 1;
                    match self.s[self.pos..].iter().position(|&c| c == b'/') {
                        Some(n) => self.pos += n + 1,
                        None => return Err(self.err_at("unterminated comment", start)),
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), Error> {
        self.ws()?;
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(match c {
                b',' => "expected ','",
                b':' => "expected ':'",
                b')' => "expected ')'",
                _ => "unexpected character",
            }))
        }
    }

    /// Skips an encoding indicator `_0`..`_7` (§8.1).
    fn indicator(&mut self) {
        if self.peek() == Some(b'_')
            && self
                .s
                .get(self.pos + 1)
                .is_some_and(|c| (b'0'..=b'7').contains(c))
        {
            self.pos += 2;
        }
    }

    fn push(&self, stack: &mut Vec<Frame>, f: Frame, at: usize) -> Result<(), Error> {
        if stack.len() >= self.opts.max_depth {
            return Err(Error::at(
                ErrorKind::DepthLimitExceeded {
                    limit: self.opts.max_depth,
                },
                at,
            ));
        }
        stack.push(f);
        Ok(())
    }

    /// Parses one item, without recursion.
    fn value(&mut self) -> Result<Value, Error> {
        let mut stack: Vec<Frame> = Vec::new();
        let r = self.value_inner(&mut stack);
        // Drop partial values iteratively.
        let mut junk = Array::new();
        for f in stack {
            match f {
                Frame::Array { items, .. } => junk.push(Value::Array(items)),
                Frame::Map { map, key, .. } => {
                    junk.push(Value::Map(map));
                    if let Some(k) = key {
                        junk.push(k);
                    }
                }
                Frame::Embedded(items) => junk.push(Value::Array(Array::from(items))),
                Frame::Tag(_) => {}
            }
        }
        drop(junk);
        r
    }

    fn value_inner(&mut self, stack: &mut Vec<Frame>) -> Result<Value, Error> {
        'item: loop {
            self.ws()?;
            let at = self.pos;
            let Some(c) = self.peek() else {
                return Err(self.err("expected a data item"));
            };
            let mut done = match c {
                b'[' | b'{' => {
                    self.pos += 1;
                    // `[_ ` is indefinite; `[_0 ` .. `[_7 ` an encoding
                    // indicator for the length (§8.1), ignored.
                    let digit = self
                        .s
                        .get(self.pos + 1)
                        .is_some_and(|c| (b'0'..=b'7').contains(c));
                    let indefinite = self.peek() == Some(b'_') && !digit;
                    if indefinite {
                        self.pos += 1;
                    } else {
                        self.indicator();
                    }
                    self.ws()?;
                    let close = if c == b'[' { b']' } else { b'}' };
                    if self.peek() == Some(close) {
                        // An empty container is a nesting level too.
                        self.push(stack, Frame::Tag(0), at)?;
                        stack.pop();
                        self.pos += 1;
                        match (c, indefinite) {
                            (b'[', false) => Value::Array(Array::new()),
                            (b'[', true) => Value::IndefiniteArray(Array::new()),
                            (_, false) => Value::Map(Map::new()),
                            _ => Value::IndefiniteMap(Map::new()),
                        }
                    } else {
                        let f = if c == b'[' {
                            Frame::Array {
                                items: Array::new(),
                                indefinite,
                            }
                        } else {
                            Frame::Map {
                                map: Map::new(),
                                key: None,
                                indefinite,
                            }
                        };
                        self.push(stack, f, at)?;
                        continue 'item;
                    }
                }
                b'<' if self.starts("<<") => {
                    self.pos += 2;
                    self.ws()?;
                    if self.starts(">>") {
                        self.push(stack, Frame::Tag(0), at)?;
                        stack.pop();
                        self.pos += 2;
                        Value::Bytes(Vec::new())
                    } else {
                        self.push(stack, Frame::Embedded(Vec::new()), at)?;
                        continue 'item;
                    }
                }
                b'(' => {
                    self.pos += 1;
                    if self.peek() != Some(b'_') {
                        return Err(self.err("expected '(_' for an indefinite-length string"));
                    }
                    self.pos += 1;
                    self.chunks()?
                }
                b'"' | b'\'' => self.strings()?,
                b'h' | b'b' if self.is_prefixed_bytes() => self.strings()?,
                b'-' | b'0'..=b'9' => {
                    let v = self.number()?;
                    self.ws()?;
                    if self.peek() == Some(b'(') {
                        let Value::Unsigned(n) = v else {
                            return Err(self.err_at("a tag number must be an unsigned integer", at));
                        };
                        self.pos += 1;
                        self.push(stack, Frame::Tag(n), at)?;
                        continue 'item;
                    }
                    v
                }
                c if c.is_ascii_alphabetic() => self.word()?,
                _ => return Err(self.err("expected a data item")),
            };
            // Attach `done` to its parents.
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(done);
                };
                match top {
                    Frame::Tag(n) => {
                        let n = *n;
                        self.expect(b')')?;
                        stack.pop();
                        done = Value::Tag(TaggedValue::new(n, done));
                    }
                    Frame::Array { items, indefinite } => {
                        items.push(done);
                        let indefinite = *indefinite;
                        self.ws()?;
                        match self.peek() {
                            Some(b',') => {
                                self.pos += 1;
                                continue 'item;
                            }
                            Some(b']') => {
                                self.pos += 1;
                                let Some(Frame::Array { items, .. }) = stack.pop() else {
                                    return Err(self.err("internal error"));
                                };
                                done = if indefinite {
                                    Value::IndefiniteArray(items)
                                } else {
                                    Value::Array(items)
                                };
                            }
                            _ => return Err(self.err("expected ',' or ']'")),
                        }
                    }
                    Frame::Map {
                        map,
                        key,
                        indefinite,
                    } => {
                        if key.is_none() {
                            *key = Some(done);
                            self.expect(b':')?;
                            continue 'item;
                        }
                        let k = key.take().unwrap_or(Value::Null);
                        map.push(k, done);
                        let indefinite = *indefinite;
                        self.ws()?;
                        match self.peek() {
                            Some(b',') => {
                                self.pos += 1;
                                continue 'item;
                            }
                            Some(b'}') => {
                                self.pos += 1;
                                let Some(Frame::Map { map, .. }) = stack.pop() else {
                                    return Err(self.err("internal error"));
                                };
                                done = if indefinite {
                                    Value::IndefiniteMap(map)
                                } else {
                                    Value::Map(map)
                                };
                            }
                            _ => return Err(self.err("expected ',' or '}'")),
                        }
                    }
                    Frame::Embedded(items) => {
                        items.push(done);
                        self.ws()?;
                        if self.peek() == Some(b',') {
                            self.pos += 1;
                            continue 'item;
                        }
                        if !self.starts(">>") {
                            return Err(self.err("expected ',' or '>>'"));
                        }
                        self.pos += 2;
                        let Some(Frame::Embedded(items)) = stack.pop() else {
                            return Err(self.err("internal error"));
                        };
                        let mut bytes = Vec::new();
                        for v in &items {
                            EncodeOptions::PREFERRED.encode_into(v, &mut bytes);
                        }
                        drop(Array::from(items));
                        done = Value::Bytes(bytes);
                    }
                }
            }
        }
    }

    /// A string literal, or adjacent literals concatenated (RFC 8610
    /// Appendix G.4). The result has the type of the first part: a text
    /// string (byte string parts may encode characters, and the whole must
    /// be valid UTF-8) or a byte string (all parts byte strings).
    fn strings(&mut self) -> Result<Value, Error> {
        let at = self.pos;
        let first = self.string_literal()?;
        let first = self.empty_indefinite(first);
        let (text, mut acc) = match first {
            Value::Text(t) => (true, t.into_bytes()),
            Value::Bytes(b) => (false, b),
            other => return Ok(other),
        };
        let mut parts = 1;
        loop {
            let save = self.pos;
            self.ws()?;
            let more = matches!(self.peek(), Some(b'"' | b'\''))
                || (matches!(self.peek(), Some(b'h' | b'b')) && self.is_prefixed_bytes());
            if !more {
                self.pos = save;
                break;
            }
            let part_at = self.pos;
            match self.string_literal()? {
                Value::Text(t) if text => acc.extend_from_slice(t.as_bytes()),
                // G.4: byte string notation may encode characters inside
                // a text concatenation, not the other way round.
                Value::Text(_) => {
                    return Err(self.err_at(
                        "a byte string concatenation cannot contain text strings",
                        part_at,
                    ));
                }
                Value::Bytes(b) => acc.extend_from_slice(&b),
                _ => return Err(self.err_at("cannot concatenate these strings", part_at)),
            }
            self.indicator();
            parts += 1;
        }
        if !text {
            return Ok(Value::Bytes(acc));
        }
        match String::from_utf8(acc) {
            Ok(t) => Ok(Value::Text(t)),
            Err(_) if parts > 1 => Err(self.err_at("concatenated text is not valid UTF-8", at)),
            Err(_) => Err(self.err_at("invalid text", at)),
        }
    }

    /// An escape after `\` (JSON escapes, plus `\'`).
    fn escape(&mut self) -> Result<char, Error> {
        let e = self.s.get(self.pos + 1).copied();
        self.pos += 2;
        Ok(match e {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                let hi = self.hex4()?;
                let cp = if (0xd800..0xdc00).contains(&hi) {
                    if !self.starts("\\u") {
                        return Err(self.err("unpaired surrogate"));
                    }
                    self.pos += 2;
                    let lo = self.hex4()?;
                    if !(0xdc00..0xe000).contains(&lo) {
                        return Err(self.err("unpaired surrogate"));
                    }
                    0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                } else {
                    hi
                };
                char::from_u32(cp).ok_or_else(|| self.err("unpaired surrogate"))?
            }
            _ => return Err(self.err_at("invalid escape", self.pos - 2)),
        })
    }

    /// `''_` and `""_`: empty indefinite-length strings.
    fn empty_indefinite(&mut self, v: Value) -> Value {
        if self.peek() == Some(b'_') && !self.s.get(self.pos + 1).is_some_and(u8::is_ascii_digit) {
            match &v {
                Value::Bytes(b) if b.is_empty() => {
                    self.pos += 1;
                    return Value::IndefiniteBytes(Vec::new());
                }
                Value::Text(t) if t.is_empty() => {
                    self.pos += 1;
                    return Value::IndefiniteText(Vec::new());
                }
                _ => {}
            }
        }
        self.indicator();
        v
    }

    fn is_prefixed_bytes(&self) -> bool {
        ["h'", "b64'", "b32'", "h32'"]
            .iter()
            .any(|p| self.starts(p))
    }

    /// `(_ chunk, chunk, ...)`.
    fn chunks(&mut self) -> Result<Value, Error> {
        let mut bytes: Vec<Vec<u8>> = Vec::new();
        let mut texts: Vec<String> = Vec::new();
        self.ws()?;
        if self.peek() == Some(b')') {
            return Err(self.err("use ''_ or \"\"_ for an empty indefinite-length string"));
        }
        loop {
            self.ws()?;
            let at = self.pos;
            match self.string_literal()? {
                Value::Bytes(b) if texts.is_empty() => bytes.push(b),
                Value::Text(t) if bytes.is_empty() => texts.push(t),
                _ => {
                    return Err(
                        self.err_at("chunks must all be byte strings or all text strings", at)
                    );
                }
            }
            self.indicator();
            self.ws()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b')') => {
                    self.pos += 1;
                    return Ok(if texts.is_empty() {
                        Value::IndefiniteBytes(bytes)
                    } else {
                        Value::IndefiniteText(texts)
                    });
                }
                _ => return Err(self.err("expected ',' or ')'")),
            }
        }
    }

    /// A text string `"..."`, or a byte string `'...'`, `h'..'`,
    /// `b64'..'`, `b32'..'`, `h32'..'`.
    fn string_literal(&mut self) -> Result<Value, Error> {
        let at = self.pos;
        if self.peek() == Some(b'"') {
            return self.text_string().map(Value::Text);
        }
        let prefix_len = self.s[self.pos..]
            .iter()
            .position(|&c| c == b'\'')
            .unwrap_or(0);
        let prefix = &self.text[self.pos..self.pos + prefix_len];
        if !matches!(prefix, "" | "h" | "b64" | "b32" | "h32") {
            return Err(self.err("expected a string"));
        }
        self.pos += prefix_len + 1;
        let start = self.pos;
        if prefix.is_empty() {
            // 'text' as a byte string, with the escapes of text strings.
            let mut out = Vec::new();
            loop {
                match self.peek() {
                    None => return Err(self.err_at("unterminated string", at)),
                    Some(b'\'') => {
                        self.pos += 1;
                        return Ok(Value::Bytes(out));
                    }
                    Some(b'\\') => {
                        let c = self.escape()?;
                        let mut b = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
                    }
                    Some(c) => {
                        out.push(c);
                        self.pos += 1;
                    }
                }
            }
        }
        let bad = |p: &Self| p.err_at("invalid byte string literal", at);
        let body = &self.s[start..];
        if prefix != "b64" {
            // Whitespace and `/ comments /` (which may hold quotes) are
            // ignored (RFC 8610 Appendix G.6).
            let (end, bytes) = decode_prefixed(body, prefix, true).map_err(|e| match e {
                Bad::Unterminated => self.err_at("unterminated string", at),
                Bad::Comment => self.err_at("unterminated comment in a byte string", at),
                Bad::Data => bad(self),
            })?;
            self.pos = start + end + 1;
            return Ok(Value::Bytes(bytes));
        }
        // base64: '/' both starts comments (G.6) and is a base64 digit
        // (G.2). Use whichever reading is valid; reject the literal when
        // both are and they differ.
        let as_comments = decode_prefixed(body, prefix, true);
        let as_data = decode_prefixed(body, prefix, false);
        let (end, bytes) = match (as_comments, as_data) {
            (Ok(a), Ok(b)) if a != b => {
                return Err(self.err_at(
                    "ambiguous b64 literal: '/' can start a comment or be base64 data (use base64url, or remove the comment)",
                    at,
                ));
            }
            (Ok(a), _) | (Err(_), Ok(a)) => a,
            (Err(Bad::Unterminated), Err(_)) | (Err(_), Err(Bad::Unterminated)) => {
                return Err(self.err_at("unterminated string", at));
            }
            (Err(_), Err(_)) => return Err(bad(self)),
        };
        self.pos = start + end + 1;
        Ok(Value::Bytes(bytes))
    }

    fn text_string(&mut self) -> Result<String, Error> {
        let at = self.pos;
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.err_at("unterminated string", at));
            };
            match c {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    let ch = self.escape()?;
                    out.push(ch);
                }
                _ => {
                    // Copy a run of plain characters (valid UTF-8: the
                    // input is a `str`, and the run ends at ASCII).
                    let start = self.pos;
                    while self.peek().is_some_and(|c| c != b'"' && c != b'\\') {
                        self.pos += 1;
                    }
                    out.push_str(&self.text[start..self.pos]);
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let mut v = 0u32;
        for _ in 0..4 {
            let d = self
                .peek()
                .and_then(hex_val)
                .ok_or_else(|| self.err("invalid \\u escape"))?;
            v = v * 16 + d as u32;
            self.pos += 1;
        }
        Ok(v)
    }

    /// A hexadecimal float (`0x1.8p1`, RFC 8610 Appendix G.5): hex digits
    /// with an optional fraction and a binary exponent, rounded to the
    /// nearest binary64 (ties to even) whatever the number of digits.
    fn hex_float(&mut self, digits_start: usize, negative: bool, at: usize) -> Result<f64, Error> {
        let mut digits: alloc::vec::Vec<u8> = self.s[digits_start..self.pos]
            .iter()
            .map(|&c| hex_val(c).unwrap_or(0))
            .collect();
        let mut frac = 0i64;
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while let Some(d) = self.peek().and_then(hex_val) {
                digits.push(d);
                frac += 1;
                self.pos += 1;
            }
        }
        if !matches!(self.peek(), Some(b'p' | b'P')) {
            return Err(self.err_at("a hexadecimal float needs a 'p' exponent", at));
        }
        self.pos += 1;
        let esign = match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                -1
            }
            Some(b'+') => {
                self.pos += 1;
                1
            }
            _ => 1,
        };
        let estart = self.pos;
        // Saturating: far beyond any binary64 exponent, and compensation
        // for the digits (below) is applied before the result is
        // classified.
        let mut exp: i64 = 0;
        while let Some(c) = self.peek().filter(u8::is_ascii_digit) {
            exp = exp
                .saturating_mul(10)
                .saturating_add((c - b'0') as i64)
                .min(1 << 60);
            self.pos += 1;
        }
        if self.pos == estart {
            return Err(self.err_at("invalid number", at));
        }
        // Up to 16 significant digits (64 bits) exactly; any further
        // nonzero digit only affects rounding (a sticky bit).
        let significant: &[u8] = {
            let z = digits.iter().take_while(|&&d| d == 0).count();
            &digits[z..]
        };
        let kept = significant.len().min(16);
        let m = significant[..kept]
            .iter()
            .fold(0u64, |a, &d| (a << 4) | d as u64);
        let sticky = significant[kept..].iter().any(|&d| d != 0);
        let dropped = (significant.len() - kept) as i64;
        let e = (esign * exp)
            .saturating_sub(frac.saturating_mul(4))
            .saturating_add(dropped.saturating_mul(4));
        let f = scale(m, e, sticky);
        Ok(if negative { -f } else { f })
    }

    fn word(&mut self) -> Result<Value, Error> {
        let at = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric()) {
            self.pos += 1;
        }
        let w = &self.text[at..self.pos];
        let v = match w {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            "undefined" => Value::Undefined,
            "NaN" => Value::Float(f64::NAN),
            "Infinity" => Value::Float(f64::INFINITY),
            "simple" => {
                self.expect(b'(')
                    .map_err(|_| self.err("expected 'simple('"))?;
                self.ws()?;
                let n = match self.number()? {
                    Value::Unsigned(n) if n <= 255 => n as u8,
                    _ => return Err(self.err_at("invalid simple value", at)),
                };
                self.expect(b')')?;
                return match n {
                    20 => Ok(Value::Bool(false)),
                    21 => Ok(Value::Bool(true)),
                    22 => Ok(Value::Null),
                    23 => Ok(Value::Undefined),
                    _ => Simple::new(n).map(Value::Simple).ok_or_else(|| {
                        self.err_at("simple values 24..=31 are not well-formed", at)
                    }),
                };
            }
            _ => return Err(self.err_at("unknown word", at)),
        };
        self.indicator();
        Ok(v)
    }

    /// An integer (decimal, `0x`, `0o`, `0b`; beyond the basic range a
    /// bignum) or a float.
    fn number(&mut self) -> Result<Value, Error> {
        let at = self.pos;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.pos += 1;
        }
        if self.starts("Infinity") {
            self.pos += 8;
            self.indicator();
            return Ok(Value::Float(if negative {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }));
        }
        let (base, skip) = match (self.peek(), self.s.get(self.pos + 1).copied()) {
            (Some(b'0'), Some(b'x' | b'X')) => (16, 2),
            (Some(b'0'), Some(b'o' | b'O')) => (8, 2),
            (Some(b'0'), Some(b'b' | b'B')) => (2, 2),
            _ => (10, 0),
        };
        self.pos += skip;
        let digits_start = self.pos;
        while self
            .peek()
            .is_some_and(|c| hex_val(c).is_some_and(|d| (d as u32) < base))
        {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(self.err_at("invalid number", at));
        }
        if base == 16 && matches!(self.peek(), Some(b'.' | b'p' | b'P')) {
            let f = self.hex_float(digits_start, negative, at)?;
            self.indicator();
            return Ok(Value::Float(f));
        }
        if base == 10 && matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            if self.peek() == Some(b'.') {
                self.pos += 1;
                let f = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
                if self.pos == f {
                    return Err(self.err_at("invalid number", at));
                }
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                let e = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
                if self.pos == e {
                    return Err(self.err_at("invalid number", at));
                }
            }
            let f: f64 = self.text[at..self.pos]
                .parse()
                .map_err(|_| self.err_at("invalid number", at))?;
            self.indicator();
            return Ok(Value::Float(f));
        }
        let digits = &self.s[digits_start..self.pos];
        if digits.len() > self.opts.max_integer_digits {
            return Err(self.err_at("integer literal too long", at));
        }
        let mut mag: Vec<u8> = Vec::new();
        for &d in digits {
            mul_add(&mut mag, base, hex_val(d).unwrap_or(0) as u32);
        }
        self.indicator();
        if negative && mag.iter().all(|&b| b == 0) {
            // -0 is the integer 0.
            return Ok(Value::Unsigned(0));
        }
        Ok(Value::from_big_integer(negative, &mag))
    }
}

/// `(m + ε) * 2^e` as the nearest binary64 (ties to even), where `ε` is
/// in `(0, 1)` when `sticky` (nonzero digits below `m`) and 0 otherwise.
fn scale(m: u64, e: i64, sticky: bool) -> f64 {
    if m == 0 {
        return 0.0;
    }
    // Normalise so bit 63 is the leading bit.
    let lz = m.leading_zeros() as i64;
    let m = (m as u128) << lz;
    let e = e.saturating_sub(lz);
    let exp = e.saturating_add(63); // unbiased exponent of the value
    if exp > 1023 {
        return f64::INFINITY;
    }
    // Bits to drop: 11 for a normal result, more for a subnormal one.
    let drop = if exp >= -1022 {
        11
    } else {
        11i64.saturating_add((-1022i64).saturating_sub(exp))
    };
    if drop > 65 {
        return 0.0;
    }
    let drop = drop as u32;
    let kept = m >> drop;
    let rest = m & ((1u128 << drop) - 1);
    let half = 1u128 << (drop - 1);
    let up = rest > half || (rest == half && (sticky || kept & 1 == 1));
    let kept = kept + up as u128;
    if exp >= -1022 {
        // kept is in [2^52, 2^53]; 2^53 carries into the exponent.
        let (kept, exp) = if kept == 1 << 53 {
            (kept >> 1, exp + 1)
        } else {
            (kept, exp)
        };
        if exp > 1023 {
            return f64::INFINITY;
        }
        return f64::from_bits((((exp + 1023) as u64) << 52) | (kept as u64 & ((1 << 52) - 1)));
    }
    // Subnormal (rounding up to 2^52 gives the smallest normal, as bits).
    f64::from_bits(kept as u64)
}

/// Why a prefixed byte string literal failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bad {
    Unterminated,
    Comment,
    Data,
}

/// Decodes the body of a prefixed byte string (after the opening quote) as
/// it is scanned, without reserving from its length: returns the offset of
/// the closing quote and the bytes. Whitespace is ignored, and `/ comments
/// /` with `comments` (otherwise '/' is data).
fn decode_prefixed(body: &[u8], prefix: &str, comments: bool) -> Result<(usize, Vec<u8>), Bad> {
    let (bits, val): (u32, fn(u8) -> Option<u8>) = match prefix {
        "h" => (4, |c| hex_val(c)),
        "b64" => (6, |c| match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }),
        "b32" => (5, |c| match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a'),
            b'2'..=b'7' => Some(c - b'2' + 26),
            _ => None,
        }),
        _ => (5, |c| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'A'..=b'V' => Some(c - b'A' + 10),
            b'a'..=b'v' => Some(c - b'a' + 10),
            _ => None,
        }),
    };
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut n: u32 = 0;
    let mut padding = false;
    let (mut chars, mut pads) = (0usize, 0usize);
    let mut alphabets = 0u8;
    let mut in_comment = false;
    let mut data_error = false;
    for (i, &c) in body.iter().enumerate() {
        if in_comment {
            if c == b'/' {
                in_comment = false;
            }
            continue;
        }
        if comments && c == b'/' {
            in_comment = true;
            continue;
        }
        if c == b'\'' {
            if data_error {
                return Err(Bad::Data);
            }
            // Padding is optional, but when present it is exactly what
            // completes the last group (RFC 4648 §§4-7).
            let needed = if bits == 6 {
                (4 - chars % 4) % 4
            } else {
                [0, 6, 6, 4, 4, 3, 1, 1][chars % 8]
            };
            let padded = pads == 0 || pads == needed;
            let complete = if bits == 4 {
                n == 0
            } else {
                acc == 0 && n < bits && padded
            };
            return if complete {
                Ok((i, out))
            } else {
                Err(Bad::Data)
            };
        }
        if c.is_ascii_whitespace() || data_error {
            continue;
        }
        if c == b'=' && bits != 4 {
            padding = true;
            pads += 1;
            continue;
        }
        // base64 and base64url are not mixed in one literal.
        if bits == 6 {
            match c {
                b'+' | b'/' => alphabets |= 1,
                b'-' | b'_' => alphabets |= 2,
                _ => {}
            }
            if alphabets == 3 {
                data_error = true;
                continue;
            }
        }
        match val(c) {
            Some(v) if !padding => {
                chars += 1;
                acc = (acc << bits) | v as u32;
                n += bits;
                if n >= 8 {
                    n -= 8;
                    out.push((acc >> n) as u8);
                    acc &= (1 << n) - 1;
                }
            }
            // Keep scanning for the closing quote, then fail.
            _ => data_error = true,
        }
    }
    Err(if in_comment {
        Bad::Comment
    } else {
        Bad::Unterminated
    })
}

trait FloorBoundary {
    fn floor_char_boundary_compat(&self, i: usize) -> usize;
}

impl FloorBoundary for str {
    fn floor_char_boundary_compat(&self, i: usize) -> usize {
        let mut i = i.min(self.len());
        while !self.is_char_boundary(i) {
            i -= 1;
        }
        i
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn literals() {
        for (text, printed) in [
            ("0", "0"),
            ("-1", "-1"),
            ("0x10", "16"),
            ("0b101", "5"),
            ("-18446744073709551616", "-18446744073709551616"),
            ("-18446744073709551617", "3(h'010000000000000000')"),
            ("1.5_1", "1.5"),
            ("-0.0", "-0.0"),
            ("1e300", "1.0e+300"),
            ("-Infinity", "-Infinity"),
            ("h'01 02' / comment / ", "h'0102'"),
            ("b64'AQI'", "h'0102'"),
            ("b64'_-8='", "h'ffef'"),
            ("b32'AEBA'", "h'0102'"),
            ("h32'0410'", "h'0102'"),
            ("'a\\'b'", "h'612762'"),
            ("\"\\ud83d\\ude00\\n\"", "\"\u{1f600}\\n\""),
            ("''_", "''_"),
            ("\"\"_", "\"\"_"),
            ("(_ h'01', h'02')", "(_ h'01', h'02')"),
            ("simple(16)", "simple(16)"),
            ("simple(21)", "true"),
            ("[_ ]", "[_ ]"),
            ("{_ 1: [], 2: {}}", "{_ 1: [], 2: {}}"),
            ("32(\"x\")", "32(\"x\")"),
            ("<<>>", "h''"),
            ("<<1, [2]>>", "h'018102'"),
            // RFC 8949 §8.1 encoding indicators, also on lengths.
            ("[_0 1]", "[1]"),
            ("{_1 1: 2}", "{1: 2}"),
            ("\"a\"_0", "\"a\""),
            // RFC 8610 Appendix G.4: concatenated strings.
            ("\"a\" \"b\"", "\"ab\""),
            ("h'00' h'01'", "h'0001'"),
            ("[\"a\" /x/ \"b\", 1]", "[\"ab\", 1]"),
            // Appendix G.5: hexadecimal floats.
            ("0x1.8p1", "3.0"),
            ("-0x1p-2", "-0.25"),
            ("0x1p-1074", "5.0e-324"),
            ("0x1p1024", "Infinity"),
            ("0xa.8p0", "10.5"),
            ("0x1.0000000000001p0", "1.0000000000000002"),
            ("0x1.fffffffffffffp1023", "1.7976931348623157e+308"),
            ("0x1.fffffffffffff8p1023", "Infinity"),
            ("0x1.00000000000008p0", "1.0"),
            ("0x1.000000000000080000001p0", "1.0000000000000002"),
            ("0x1.00000000000018p0", "1.0000000000000004"),
            ("0x0.0000000000001p-1022", "5.0e-324"),
            ("0x0.00000000000008p-1022", "0.0"),
            ("0x0.000000000000080001p-1022", "5.0e-324"),
            // G.4: the type of the first part.
            ("\"Hello\" h'20' \"world\"", "\"Hello world\""),
            // Escapes in byte strings, comments in hex.
            ("'a\\n\\u00fc'", "h'610ac3bc'"),
            ("h'00 /c/ 01'", "h'0001'"),
            ("h'00 /a'b/ 01'", "h'0001'"),
            // b64: '/' as a comment where only that reading is valid, as
            // data where only that one is.
            ("b64'AQ /comment/ I='", "h'0102'"),
            ("b64'AA=='", "h'00'"),
            ("b64'AQI='", "h'0102'"),
            ("b32'AA======'", "h'00'"),
            ("h32'00======'", "h'00'"),
            ("b64'-_8='", "h'fbff'"),
            ("b64'AQ /it's/ I='", "h'0102'"),
            ("b64'a/8='", "h'6bff'"),
            // G.4 vectors.
            ("'Hello ' h'776f726c64'", "h'48656c6c6f20776f726c64'"),
            (
                "'' h'48656c6c6f20776f726c64' '' b64''",
                "h'48656c6c6f20776f726c64'",
            ),
            ("\"Hello \" \"world\"", "\"Hello world\""),
            ("b64'a/8='", "h'6bff'"),
        ] {
            assert_eq!(parse(text).unwrap().to_string(), printed, "{text}");
        }
    }

    #[test]
    fn errors() {
        for (text, line, col) in [
            ("[1,", 1, 4),
            ("[1 2]", 1, 4),
            ("{1}", 1, 3),
            ("\"\\ud800\"", 1, 8),
            ("h'0'", 1, 1),
            ("b64'AR'", 1, 1),
            ("simple(24)", 1, 1),
            ("(_ h'01', \"a\")", 1, 11),
            ("1\n  foo", 2, 3),
            ("-1(2)", 1, 1),
            ("1 2", 1, 3),
            ("0x1.8", 1, 1),
            ("\"\" h'ff' \"\"", 1, 1),
            ("h'00 /c 01'", 1, 1),
            ("h'01' \"x\"", 1, 7),
            ("'a' h'62' \"c\"", 1, 11),
            // Both readings valid and different.
            ("b64'AB/CD/EF'", 1, 1),
            // Exact padding (RFC 4648), one alphabet.
            ("b64'AA======'", 1, 1),
            ("b64'AQI====='", 1, 1),
            ("b64'AQ='", 1, 1),
            ("b32'AA=============='", 1, 1),
            ("h32'00=============='", 1, 1),
            ("b64'+_8='", 1, 1),
            ("/ x", 1, 1),
        ] {
            let e = parse(text).unwrap_err();
            assert!(matches!(e.kind(), ErrorKind::Syntax { .. }), "{text}: {e}");
            assert_eq!(e.line_column(), Some((line, col)), "{text}: {e}");
        }
        let deep = "[".repeat(2000);
        assert!(matches!(
            parse(&deep).unwrap_err().kind(),
            ErrorKind::DepthLimitExceeded { limit: 1024 }
        ));
    }
}
