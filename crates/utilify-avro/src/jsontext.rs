//! A strict JSON reader (RFC 8259) for schema documents and for the JSON
//! encoding of values, and a compact writer for the same tree.
//!
//! The tree keeps what Avro needs and general-purpose JSON libraries tend to
//! lose: number tokens exactly as written (`long` defaults and values are
//! 64-bit, `fixed` sizes and `decimal` attributes are exact), the source
//! span of every object member value (so a field default's text can be kept
//! verbatim), and whether a string held a lone surrogate escape (an Avro
//! `string` is Unicode text, so such a string is not a valid value).
//!
//! Parsing, writing and dropping are iterative, with an explicit depth
//! limit: nothing recurses on the call stack per nesting level.

use core::fmt;

use crate::prelude::*;

/// A JSON value.
#[derive(Default)]
pub(crate) enum Json {
    #[default]
    Null,
    Bool(bool),
    /// The number token, exactly as written (RFC 8259 § 6 syntax).
    Number(Box<str>),
    String(JStr),
    Array(Vec<Json>),
    Object(JObject),
}

/// A JSON string. `lossy` when a lone surrogate escape (`\ud800`) was
/// replaced by U+FFFD.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct JStr {
    pub(crate) s: String,
    pub(crate) lossy: bool,
}

/// Object members in first-occurrence order; a repeated key keeps its first
/// position and its last value (as `JSON.parse` does). Objects with more
/// than [`INDEXED`] members get a key index, so lookups stay O(key length).
#[derive(Default)]
pub(crate) struct JObject {
    pub(crate) members: Vec<Member>,
    index: Option<Map<String, usize>>,
}

pub(crate) struct Member {
    pub(crate) key: JStr,
    pub(crate) value: Json,
    /// Byte range of the value in the source text (0..0 when built).
    pub(crate) span: (usize, usize),
}

const INDEXED: usize = 8;

impl JObject {
    /// Inserts or replaces (keeping the first position).
    pub(crate) fn insert(&mut self, key: JStr, value: Json, span: (usize, usize)) {
        if let Some(i) = self.position(&key.s) {
            let m = &mut self.members[i];
            m.value = value;
            m.span = span;
            m.key.lossy = key.lossy;
            return;
        }
        let i = self.members.len();
        if let Some(ix) = &mut self.index {
            ix.insert(key.s.clone(), i);
        } else if i == INDEXED {
            let mut ix: Map<String, usize> = Map::new();
            for (j, m) in self.members.iter().enumerate() {
                ix.insert(m.key.s.clone(), j);
            }
            ix.insert(key.s.clone(), i);
            self.index = Some(ix);
        }
        self.members.push(Member { key, value, span });
    }

    fn position(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(ix) => ix.get(key).copied(),
            None => self.members.iter().position(|m| m.key.s == key),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        self.position(key).map(|i| &self.members[i].value)
    }

    pub(crate) fn member(&self, key: &str) -> Option<&Member> {
        self.position(key).map(|i| &self.members[i])
    }

    pub(crate) fn len(&self) -> usize {
        self.members.len()
    }

    pub(crate) fn iter(&self) -> core::slice::Iter<'_, Member> {
        self.members.iter()
    }
}

impl Json {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) if !s.lossy => Some(&s.s),
            _ => None,
        }
    }

    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Json::Null => "null",
            Json::Bool(_) => "a boolean",
            Json::Number(_) => "a number",
            Json::String(_) => "a string",
            Json::Array(_) => "an array",
            Json::Object(_) => "an object",
        }
    }

    fn take_children(&mut self, out: &mut Vec<Json>) {
        match self {
            Json::Array(v) => out.append(v),
            Json::Object(o) => {
                o.index = None;
                out.extend(o.members.drain(..).map(|m| m.value));
            }
            _ => {}
        }
    }
}

impl Drop for Json {
    fn drop(&mut self) {
        let nested = match self {
            Json::Array(v) => !v.is_empty(),
            Json::Object(o) => !o.members.is_empty(),
            _ => false,
        };
        if !nested {
            return;
        }
        let mut stack = Vec::new();
        self.take_children(&mut stack);
        while let Some(mut j) = stack.pop() {
            j.take_children(&mut stack);
        }
    }
}

/// A JSON syntax error: where, and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyntaxError {
    pub(crate) offset: usize,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) message: String,
    /// The nesting limit was hit (not a syntax error as such).
    pub(crate) depth: bool,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at line {} column {}",
            self.message, self.line, self.column
        )
    }
}

/// Line and column (both 1-based; the column counts characters) of a byte
/// offset. O(offset).
pub(crate) fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let mut cut = offset;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let before = &text[..cut];
    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |p| p + 1);
    (line, before[start..].chars().count() + 1)
}

fn syntax(text: &str, offset: usize, message: impl Into<String>) -> SyntaxError {
    let (line, column) = line_column(text, offset);
    SyntaxError {
        offset,
        line,
        column,
        message: message.into(),
        depth: false,
    }
}

enum Open {
    Array(Vec<Json>),
    /// The object, and the key (with the value's start) of the member being parsed.
    Object(JObject, JStr, usize),
}

/// Parses one JSON text (RFC 8259 § 2: optional whitespace around exactly
/// one value). At most `max_depth` arrays and objects may be open at once.
///
/// Cost: O(text) time; the tree takes memory linear in the text; nothing
/// recurses.
pub(crate) fn parse(text: &str, max_depth: usize) -> Result<Json, SyntaxError> {
    let mut p = Lexer {
        text,
        b: text.as_bytes(),
        i: 0,
    };
    let v = p.value(max_depth)?;
    p.ws();
    if p.i != p.b.len() {
        return Err(syntax(text, p.i, "unexpected data after the JSON value"));
    }
    Ok(v)
}

/// Parses consecutive JSON texts separated by whitespace (as in JSON Lines
/// or concatenated JSON), returning each value and the offset just after
/// it, or `None` at the end of the input.
pub(crate) fn parse_next(
    text: &str,
    start: usize,
    max_depth: usize,
) -> Result<Option<(Json, usize)>, SyntaxError> {
    let mut p = Lexer {
        text,
        b: text.as_bytes(),
        i: start,
    };
    p.ws();
    if p.i == p.b.len() {
        return Ok(None);
    }
    let v = p.value(max_depth)?;
    Ok(Some((v, p.i)))
}

struct Lexer<'t> {
    text: &'t str,
    b: &'t [u8],
    i: usize,
}

impl Lexer<'_> {
    fn ws(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.b.get(self.i) {
            self.i += 1;
        }
    }

    fn err(&self, message: impl Into<String>) -> SyntaxError {
        syntax(self.text, self.i, message)
    }

    fn eof_or(&self, what: &str) -> SyntaxError {
        if self.i >= self.b.len() {
            self.err("unexpected end of JSON input")
        } else {
            self.err(what)
        }
    }

    fn value(&mut self, max_depth: usize) -> Result<Json, SyntaxError> {
        let mut stack: Vec<Open> = Vec::new();
        loop {
            self.ws();
            // An object member's value starts here, after its key and colon.
            if let Some(Open::Object(_, _, vstart)) = stack.last_mut() {
                *vstart = self.i;
            }
            // One value, or the start of a container.
            let mut done = match self.b.get(self.i) {
                Some(b'{') | Some(b'[') => {
                    if stack.len() >= max_depth {
                        let mut e = self.err("JSON nesting depth limit exceeded");
                        e.depth = true;
                        return Err(e);
                    }
                    let is_obj = self.b[self.i] == b'{';
                    self.i += 1;
                    self.ws();
                    let close = if is_obj { b'}' } else { b']' };
                    if self.b.get(self.i) == Some(&close) {
                        self.i += 1;
                        if is_obj {
                            Json::Object(JObject::default())
                        } else {
                            Json::Array(Vec::new())
                        }
                    } else if is_obj {
                        let key = self.key()?;
                        stack.push(Open::Object(JObject::default(), key, 0));
                        continue;
                    } else {
                        stack.push(Open::Array(Vec::new()));
                        continue;
                    }
                }
                Some(b'"') => Json::String(self.string()?),
                Some(b't') => self.literal("true", Json::Bool(true))?,
                Some(b'f') => self.literal("false", Json::Bool(false))?,
                Some(b'n') => self.literal("null", Json::Null)?,
                Some(b'-' | b'0'..=b'9') => Json::Number(self.number()?.into()),
                _ => return Err(self.eof_or("expected a JSON value")),
            };
            // Attach finished values to their containers.
            loop {
                let end = self.i;
                let Some(top) = stack.last_mut() else {
                    return Ok(done);
                };
                match top {
                    Open::Array(items) => items.push(done),
                    Open::Object(o, key, vstart) => {
                        let k = core::mem::take(key);
                        o.insert(k, done, (*vstart, end));
                    }
                }
                self.ws();
                match self.b.get(self.i) {
                    Some(b',') => {
                        self.i += 1;
                        if let Some(Open::Object(..)) = stack.last() {
                            let k = self.key()?;
                            if let Some(Open::Object(_, key, _)) = stack.last_mut() {
                                *key = k;
                            }
                        }
                        break;
                    }
                    Some(b'}') if matches!(stack.last(), Some(Open::Object(..))) => {
                        self.i += 1;
                        let Some(Open::Object(o, ..)) = stack.pop() else {
                            return Err(self.err("internal JSON parser error"));
                        };
                        done = Json::Object(o);
                    }
                    Some(b']') if matches!(stack.last(), Some(Open::Array(..))) => {
                        self.i += 1;
                        let Some(Open::Array(v)) = stack.pop() else {
                            return Err(self.err("internal JSON parser error"));
                        };
                        done = Json::Array(v);
                    }
                    _ => return Err(self.eof_or("expected ',' or the end of the container")),
                }
            }
        }
    }

    /// `"key"` and `:`; leaves `i` after the colon. The value start of the
    /// first member is recorded by the caller.
    fn key(&mut self) -> Result<JStr, SyntaxError> {
        self.ws();
        if self.b.get(self.i) != Some(&b'"') {
            return Err(self.eof_or("expected a string key"));
        }
        let k = self.string()?;
        self.ws();
        if self.b.get(self.i) != Some(&b':') {
            return Err(self.eof_or("expected ':'"));
        }
        self.i += 1;
        Ok(k)
    }

    fn literal(&mut self, word: &str, v: Json) -> Result<Json, SyntaxError> {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(self.eof_or("invalid literal"))
        }
    }

    /// A number token (RFC 8259 § 6).
    fn number(&mut self) -> Result<&str, SyntaxError> {
        let start = self.i;
        let digits = |l: &mut Self| {
            let s = l.i;
            while l.b.get(l.i).is_some_and(u8::is_ascii_digit) {
                l.i += 1;
            }
            l.i - s
        };
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        match self.b.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return Err(self.eof_or("invalid number")),
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            if digits(self) == 0 {
                return Err(self.eof_or("invalid number: digits expected after '.'"));
            }
        }
        if let Some(b'e' | b'E') = self.b.get(self.i) {
            self.i += 1;
            if let Some(b'+' | b'-') = self.b.get(self.i) {
                self.i += 1;
            }
            if digits(self) == 0 {
                return Err(self.eof_or("invalid number: digits expected in the exponent"));
            }
        }
        Ok(&self.text[start..self.i])
    }

    fn hex4(&mut self) -> Result<u16, SyntaxError> {
        let h = self
            .b
            .get(self.i..self.i + 4)
            .ok_or_else(|| self.eof_or("invalid \\u escape"))?;
        let mut v = 0u16;
        for &c in h {
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return Err(self.err("invalid \\u escape")),
            };
            v = (v << 4) | u16::from(d);
        }
        self.i += 4;
        Ok(v)
    }

    /// A string starting at `"`.
    fn string(&mut self) -> Result<JStr, SyntaxError> {
        self.i += 1;
        let mut out = String::new();
        let mut lossy = false;
        loop {
            // Copy the run of plain characters.
            let run = self.i;
            while let Some(&c) = self.b.get(self.i) {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.i += 1;
            }
            out.push_str(&self.text[run..self.i]);
            match self.b.get(self.i) {
                Some(b'"') => {
                    self.i += 1;
                    return Ok(JStr { s: out, lossy });
                }
                Some(b'\\') => {
                    self.i += 1;
                    let Some(&e) = self.b.get(self.i) else {
                        return Err(self.err("unexpected end of JSON input"));
                    };
                    self.i += 1;
                    let c = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let u = self.hex4()?;
                            match u {
                                0xD800..=0xDBFF => {
                                    // A high surrogate: a pair if a low one follows.
                                    let pair = self.b.get(self.i..self.i + 2) == Some(b"\\u");
                                    let mut low = None;
                                    if pair {
                                        let save = self.i;
                                        self.i += 2;
                                        let l = self.hex4()?;
                                        if (0xDC00..=0xDFFF).contains(&l) {
                                            low = Some(l);
                                        } else {
                                            self.i = save;
                                        }
                                    }
                                    match low {
                                        Some(l) => {
                                            let cp = 0x10000
                                                + ((u32::from(u) - 0xD800) << 10)
                                                + (u32::from(l) - 0xDC00);
                                            char::from_u32(cp).unwrap_or('\u{fffd}')
                                        }
                                        None => {
                                            lossy = true;
                                            '\u{fffd}'
                                        }
                                    }
                                }
                                0xDC00..=0xDFFF => {
                                    lossy = true;
                                    '\u{fffd}'
                                }
                                _ => char::from_u32(u32::from(u)).unwrap_or('\u{fffd}'),
                            }
                        }
                        _ => {
                            self.i -= 1;
                            return Err(self.err("invalid escape"));
                        }
                    };
                    out.push(c);
                }
                Some(_) => return Err(self.err("control character in string")),
                None => return Err(self.err("unexpected end of JSON input")),
            }
        }
    }
}

/// Appends `s` as a JSON string (escaping as `JSON.stringify` does).
pub(crate) fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        write_escaped(out, c);
    }
    out.push('"');
}

/// The length of `c` inside a JSON string, as `JSON.stringify` escapes it.
pub(crate) fn escaped_len(c: char) -> usize {
    match c {
        '\u{8}' | '\t' | '\n' | '\u{c}' | '\r' | '"' | '\\' => 2,
        '\0'..='\u{1f}' => 6,
        _ => c.len_utf8(),
    }
}

pub(crate) fn write_escaped(out: &mut String, c: char) {
    match c {
        '\u{8}' => out.push_str("\\b"),
        '\t' => out.push_str("\\t"),
        '\n' => out.push_str("\\n"),
        '\u{c}' => out.push_str("\\f"),
        '\r' => out.push_str("\\r"),
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '\0'..='\u{1f}' => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            out.push_str("\\u00");
            out.push(char::from(HEX[(c as usize) >> 4]));
            out.push(char::from(HEX[(c as usize) & 15]));
        }
        _ => out.push(c),
    }
}

/// Compact JSON text of a tree (iterative). Lossy strings are written as
/// they are stored (with U+FFFD).
///
/// Cost: linear in the output.
pub(crate) fn stringify(v: &Json) -> String {
    enum F<'a> {
        Arr(core::slice::Iter<'a, Json>, bool),
        Obj(core::slice::Iter<'a, Member>, bool),
    }
    let mut out = String::new();
    let mut stack: Vec<F<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        if let Some(v) = next.take() {
            match v {
                Json::Null => out.push_str("null"),
                Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                Json::Number(n) => out.push_str(n),
                Json::String(s) => write_string(&mut out, &s.s),
                Json::Array(a) => {
                    out.push('[');
                    stack.push(F::Arr(a.iter(), true));
                }
                Json::Object(o) => {
                    out.push('{');
                    stack.push(F::Obj(o.iter(), true));
                }
            }
        }
        let Some(top) = stack.last_mut() else {
            return out;
        };
        match top {
            F::Arr(it, first) => match it.next() {
                Some(x) => {
                    if !core::mem::replace(first, false) {
                        out.push(',');
                    }
                    next = Some(x);
                }
                None => {
                    stack.pop();
                    out.push(']');
                }
            },
            F::Obj(it, first) => match it.next() {
                Some(m) => {
                    if !core::mem::replace(first, false) {
                        out.push(',');
                    }
                    write_string(&mut out, &m.key.s);
                    out.push(':');
                    next = Some(&m.value);
                }
                None => {
                    stack.pop();
                    out.push('}');
                }
            },
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_strictly() {
        for bad in [
            "",
            "[1,]",
            "{\"a\":1,}",
            "01",
            "1.",
            ".5",
            "1e",
            "+1",
            "\"\\x\"",
            "nul",
            "[1 2]",
            "{\"a\" 1}",
            "\"a\nb\"",
            "[] []",
            "{1:2}",
            "-",
            "\"\\u12\"",
        ] {
            assert!(parse(bad, 10).is_err(), "{bad:?}");
        }
        let text = r#" {"a": [1, -0.5e+3, true, null], "a": "x", "b": {}} "#;
        let v = parse(text, 10).unwrap();
        assert_eq!(stringify(&v), r#"{"a":"x","b":{}}"#);
        let Json::Object(o) = &v else { panic!() };
        let m = o.member("a").unwrap();
        assert_eq!(&text[m.span.0..m.span.1], "\"x\"");
        let m = o.member("b").unwrap();
        assert_eq!(&text[m.span.0..m.span.1], "{}");
    }

    #[test]
    fn strings_and_surrogates() {
        let v = parse(r#""a\u00e9\ud83d\ude00\n""#, 1).unwrap();
        let Json::String(s) = &v else { panic!() };
        assert_eq!(s.s, "a\u{e9}\u{1f600}\n");
        assert!(!s.lossy);
        let v = parse(r#""\ud800x""#, 1).unwrap();
        let Json::String(s) = &v else { panic!() };
        assert!(s.lossy);
        assert_eq!(s.s, "\u{fffd}x");
        let v = parse(r#""\ud800\u0041""#, 1).unwrap();
        let Json::String(s) = &v else { panic!() };
        assert_eq!(s.s, "\u{fffd}A");
    }

    #[test]
    fn depth_limit_and_deep_drop() {
        let deep = "[".repeat(10) + &"]".repeat(10);
        assert!(parse(&deep, 10).is_ok());
        let e = parse(&deep, 9).err().unwrap();
        assert!(e.depth);
        let deep = "[".repeat(200_000) + &"]".repeat(200_000);
        let v = std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || {
                let v = parse(&deep, usize::MAX).unwrap();
                let s = stringify(&v);
                drop(v);
                s.len()
            })
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(v, 400_000);
    }

    #[test]
    fn positions() {
        let e = parse("{\n  \"a\": x}", 4).err().unwrap();
        assert_eq!((e.line, e.column, e.offset), (2, 8, 9));
        assert_eq!(line_column("aé\nb", 5), (2, 2));
    }

    #[test]
    fn wide_objects_index() {
        let text = format!(
            "{{{}}}",
            (0..100)
                .map(|i| format!("\"k{i}\":{i}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        let v = parse(&text, 2).unwrap();
        let Json::Object(o) = &v else { panic!() };
        assert!(matches!(o.get("k77"), Some(Json::Number(n)) if &**n == "77"));
        assert!(o.get("k100").is_none());
    }

    #[test]
    fn consecutive_values() {
        let text = "1 {\"a\":2}\n[3]  ";
        let mut at = 0;
        let mut seen = Vec::new();
        while let Some((v, next)) = parse_next(text, at, 4).unwrap() {
            seen.push(stringify(&v));
            at = next;
        }
        assert_eq!(seen, ["1", "{\"a\":2}", "[3]"]);
    }
}
