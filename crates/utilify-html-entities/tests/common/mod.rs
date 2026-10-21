//! A small JSON reader for the test fixtures (no serde in this workspace).
//! Surrogate pair escapes are combined; a lone surrogate escape (`"\ud800"`)
//! is read as U+FFFD, since a Rust string can't hold one.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use utilify_html_entities::{Context, DecodeOptions, Error, ParseError, StreamDecoder};

/// Decodes `input` with the stream decoder in chunks of `chunk` bytes,
/// recovering and collecting every parse error.
pub fn stream_report(
    input: &[u8],
    context: Context,
    chunk: usize,
) -> Result<(String, Vec<ParseError>), Error> {
    let mut d = StreamDecoder::new(DecodeOptions::RECOVER.context(context));
    let mut out = String::new();
    let mut errors = Vec::new();
    for c in input.chunks(chunk.max(1)) {
        d.push_bytes_reporting(c, &mut out, &mut |e| errors.push(e))?;
    }
    d.finish_reporting(&mut out, &mut |e| errors.push(e))?;
    Ok((out, errors))
}

/// Same with `&str` chunks split at character boundaries every `chunk`
/// characters.
pub fn stream_report_str(
    input: &str,
    context: Context,
    chunk: usize,
) -> Result<(String, Vec<ParseError>), Error> {
    let mut d = StreamDecoder::new(DecodeOptions::RECOVER.context(context));
    let mut out = String::new();
    let mut errors = Vec::new();
    let bounds: Vec<usize> = input
        .char_indices()
        .map(|(i, _)| i)
        .step_by(chunk.max(1))
        .chain([input.len()])
        .collect();
    for w in bounds.windows(2) {
        d.push_reporting(&input[w[0]..w[1]], &mut out, &mut |e| errors.push(e))?;
    }
    d.finish_reporting(&mut out, &mut |e| errors.push(e))?;
    Ok((out, errors))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            other => panic!("not a string: {other:?}"),
        }
    }
    pub fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a,
            other => panic!("not an array: {other:?}"),
        }
    }
    pub fn obj(&self) -> &[(String, Json)] {
        match self {
            Json::Obj(o) => o,
            other => panic!("not an object: {other:?}"),
        }
    }
    pub fn bool(&self) -> bool {
        match self {
            Json::Bool(b) => *b,
            other => panic!("not a bool: {other:?}"),
        }
    }
    pub fn num(&self) -> f64 {
        match self {
            Json::Num(n) => *n,
            other => panic!("not a number: {other:?}"),
        }
    }
}

pub fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

pub fn load(rel: &str) -> Json {
    let text = std::fs::read_to_string(fixture(rel)).unwrap();
    parse(&text)
}

pub fn parse(text: &str) -> Json {
    let mut p = Parser {
        s: text.as_bytes(),
        i: 0,
    };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, p.s.len(), "trailing data");
    v
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(self.s[self.i], c, "at {}", self.i);
        self.i += 1;
    }
    fn value(&mut self) -> Json {
        self.ws();
        match self.s[self.i] {
            b'{' => {
                self.i += 1;
                let mut m = Vec::new();
                self.ws();
                if self.s[self.i] == b'}' {
                    self.i += 1;
                    return Json::Obj(m);
                }
                loop {
                    self.ws();
                    let k = self.string();
                    self.eat(b':');
                    let v = self.value();
                    m.push((k, v));
                    self.ws();
                    let c = self.s[self.i];
                    self.i += 1;
                    if c == b'}' {
                        return Json::Obj(m);
                    }
                    assert_eq!(c, b',');
                }
            }
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.s[self.i] == b']' {
                    self.i += 1;
                    return Json::Arr(a);
                }
                loop {
                    a.push(self.value());
                    self.ws();
                    let c = self.s[self.i];
                    self.i += 1;
                    if c == b']' {
                        return Json::Arr(a);
                    }
                    assert_eq!(c, b',');
                }
            }
            b'"' => Json::Str(self.string()),
            b't' => {
                self.i += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.i += 5;
                Json::Bool(false)
            }
            b'n' => {
                self.i += 4;
                Json::Null
            }
            _ => {
                let start = self.i;
                while self.i < self.s.len()
                    && matches!(
                        self.s[self.i],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.i += 1;
                }
                Json::Num(
                    std::str::from_utf8(&self.s[start..self.i])
                        .unwrap()
                        .parse()
                        .unwrap(),
                )
            }
        }
    }
    fn hex4(&mut self) -> u32 {
        let h = std::str::from_utf8(&self.s[self.i..self.i + 4]).unwrap();
        self.i += 4;
        u32::from_str_radix(h, 16).unwrap()
    }
    fn string(&mut self) -> String {
        assert_eq!(self.s[self.i], b'"');
        self.i += 1;
        let mut out = String::new();
        loop {
            let start = self.i;
            while self.s[self.i] != b'"' && self.s[self.i] != b'\\' {
                self.i += 1;
            }
            out.push_str(std::str::from_utf8(&self.s[start..self.i]).unwrap());
            let c = self.s[self.i];
            self.i += 1;
            if c == b'"' {
                return out;
            }
            let e = self.s[self.i];
            self.i += 1;
            match e {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{8}'),
                b'f' => out.push('\u{c}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let u = self.hex4();
                    if (0xD800..0xDC00).contains(&u) && self.s[self.i..].starts_with(b"\\u") {
                        let save = self.i;
                        self.i += 2;
                        let lo = self.hex4();
                        if (0xDC00..0xE000).contains(&lo) {
                            out.push(
                                char::from_u32(0x10000 + ((u - 0xD800) << 10) + (lo - 0xDC00))
                                    .unwrap(),
                            );
                            continue;
                        }
                        self.i = save;
                    }
                    out.push(char::from_u32(u).unwrap_or('\u{FFFD}'));
                }
                _ => panic!("bad escape"),
            }
        }
    }
}
