//! Test support: fixture loading (a small JSON reader; the fixtures are
//! plain JSON), a flattened view of errors, byte offsets of positions, the
//! first release's plain-hex decoder as an oracle, and proptest strategies.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

pub mod old_hex;
pub mod strategies;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.get(key),
            _ => None,
        }
    }
    pub fn at(&self, key: &str) -> &Json {
        self.get(key).unwrap_or_else(|| panic!("missing key {key}"))
    }
    pub fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            other => panic!("expected string, got {other:?}"),
        }
    }
    pub fn bool(&self) -> bool {
        match self {
            Json::Bool(b) => *b,
            other => panic!("expected bool, got {other:?}"),
        }
    }
    pub fn num(&self) -> f64 {
        match self {
            Json::Num(n) => *n,
            other => panic!("expected number, got {other:?}"),
        }
    }
    pub fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a,
            other => panic!("expected array, got {other:?}"),
        }
    }
    pub fn strs(&self) -> Vec<&str> {
        self.arr().iter().map(Json::str).collect()
    }
}

pub fn load(name: &str) -> Json {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut p = Parser {
        s: text.as_bytes(),
        i: 0,
    };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, p.s.len(), "trailing data in {name}");
    v
}

pub fn cases(name: &str) -> Vec<Json> {
    load(name).at("cases").arr().to_vec()
}

pub fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

pub fn tohex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }
    fn lit(&mut self, l: &str) {
        assert!(
            self.s[self.i..].starts_with(l.as_bytes()),
            "bad literal at {}",
            self.i
        );
        self.i += l.len();
    }
    fn value(&mut self) -> Json {
        self.ws();
        match self.s[self.i] {
            b'n' => {
                self.lit("null");
                Json::Null
            }
            b't' => {
                self.lit("true");
                Json::Bool(true)
            }
            b'f' => {
                self.lit("false");
                Json::Bool(false)
            }
            b'"' => Json::Str(self.string()),
            b'[' => {
                self.i += 1;
                let mut v = Vec::new();
                loop {
                    self.ws();
                    if self.s[self.i] == b']' {
                        self.i += 1;
                        break;
                    }
                    v.push(self.value());
                    self.ws();
                    if self.s[self.i] == b',' {
                        self.i += 1;
                    }
                }
                Json::Arr(v)
            }
            b'{' => {
                self.i += 1;
                let mut m = BTreeMap::new();
                loop {
                    self.ws();
                    if self.s[self.i] == b'}' {
                        self.i += 1;
                        break;
                    }
                    let k = self.string();
                    self.ws();
                    self.lit(":");
                    let v = self.value();
                    m.insert(k, v);
                    self.ws();
                    if self.s[self.i] == b',' {
                        self.i += 1;
                    }
                }
                Json::Obj(m)
            }
            _ => {
                let st = self.i;
                while self.i < self.s.len()
                    && matches!(
                        self.s[self.i],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.i += 1;
                }
                Json::Num(
                    std::str::from_utf8(&self.s[st..self.i])
                        .unwrap()
                        .parse()
                        .unwrap(),
                )
            }
        }
    }
    fn hex4(&mut self) -> u32 {
        let v = u32::from_str_radix(
            std::str::from_utf8(&self.s[self.i..self.i + 4]).unwrap(),
            16,
        )
        .unwrap();
        self.i += 4;
        v
    }
    fn string(&mut self) -> String {
        self.lit("\"");
        let mut out = String::new();
        loop {
            let c = self.s[self.i];
            match c {
                b'"' => {
                    self.i += 1;
                    return out;
                }
                b'\\' => {
                    self.i += 1;
                    let e = self.s[self.i];
                    self.i += 1;
                    match e {
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'u' => {
                            let mut u = self.hex4();
                            if (0xd800..0xdc00).contains(&u) {
                                self.lit("\\u");
                                let lo = self.hex4();
                                u = 0x10000 + ((u - 0xd800) << 10) + (lo - 0xdc00);
                            }
                            out.push(char::from_u32(u).unwrap());
                        }
                        other => out.push(other as char),
                    }
                }
                _ => {
                    let st = self.i;
                    while !matches!(self.s[self.i], b'"' | b'\\') {
                        self.i += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.s[st..self.i]).unwrap());
                }
            }
        }
    }
}

/// An error flattened to its kind and position, in one enum, so tests can
/// state the expected kind, line and column in a single pattern. (The byte
/// offset is checked separately, in `errors.rs`.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flat {
    InvalidHexDigit {
        line: usize,
        column: usize,
        found: Option<char>,
    },
    UnexpectedChar {
        line: usize,
        column: usize,
        expected: Option<char>,
        found: Option<char>,
    },
    InvalidOffset {
        line: usize,
        column: usize,
    },
    OffsetMismatch {
        line: usize,
        column: usize,
        expected: u64,
        found: u64,
    },
    MisplacedSqueeze {
        line: usize,
    },
    SqueezeMisaligned {
        line: usize,
        column: usize,
        from: u64,
        found: u64,
    },
    UnterminatedSqueeze {
        line: usize,
    },
    DataAfterShortLine {
        line: usize,
    },
    TrailingData {
        line: usize,
    },
    FinalOffsetMismatch {
        line: usize,
        column: usize,
        expected: u64,
        found: u64,
    },
    MissingFinalOffset {
        line: usize,
    },
    EmptyLine {
        line: usize,
    },
    IncompleteByte {
        line: usize,
        column: usize,
    },
    ExpectedDelimiter {
        line: usize,
        column: usize,
        expected: &'static str,
    },
    TooLarge {
        line: usize,
    },
    UnrecognizedFormat,
    AmbiguousFormat,
    Other(String),
}

pub fn flat(e: &utilify_hexdump::Error) -> Flat {
    use utilify_hexdump::ErrorKind as K;
    let (line, column) = (e.line().unwrap_or(0), e.column().unwrap_or(0));
    let whole_line = |f: Flat| {
        assert_eq!(column, 1, "{e:?}");
        f
    };
    match e.kind() {
        K::InvalidHexDigit { found } => Flat::InvalidHexDigit {
            line,
            column,
            found,
        },
        K::UnexpectedChar { expected, found } => Flat::UnexpectedChar {
            line,
            column,
            expected,
            found,
        },
        K::InvalidOffset => Flat::InvalidOffset { line, column },
        K::OffsetMismatch { expected, found } => Flat::OffsetMismatch {
            line,
            column,
            expected,
            found,
        },
        K::MisplacedSqueeze => whole_line(Flat::MisplacedSqueeze { line }),
        K::SqueezeMisaligned { from, found } => Flat::SqueezeMisaligned {
            line,
            column,
            from,
            found,
        },
        K::UnterminatedSqueeze => whole_line(Flat::UnterminatedSqueeze { line }),
        K::DataAfterShortLine => whole_line(Flat::DataAfterShortLine { line }),
        K::TrailingData => whole_line(Flat::TrailingData { line }),
        K::FinalOffsetMismatch { expected, found } => Flat::FinalOffsetMismatch {
            line,
            column,
            expected,
            found,
        },
        K::MissingFinalOffset => whole_line(Flat::MissingFinalOffset { line }),
        K::EmptyLine => whole_line(Flat::EmptyLine { line }),
        K::IncompleteByte => Flat::IncompleteByte { line, column },
        K::ExpectedDelimiter { expected } => Flat::ExpectedDelimiter {
            line,
            column,
            expected,
        },
        K::TooLarge => whole_line(Flat::TooLarge { line }),
        K::UnrecognizedFormat => Flat::UnrecognizedFormat,
        K::AmbiguousFormat => Flat::AmbiguousFormat,
        _ => Flat::Other(e.to_string()),
    }
}

/// `.flat()` on an error or a result.
pub trait Flatten {
    type Out;
    fn flat(&self) -> Self::Out;
}

impl Flatten for utilify_hexdump::Error {
    type Out = Flat;
    fn flat(&self) -> Flat {
        flat(self)
    }
}

impl<T: Clone> Flatten for Result<T, utilify_hexdump::Error> {
    type Out = Result<T, Flat>;
    fn flat(&self) -> Result<T, Flat> {
        self.clone().map_err(|e| flat(&e))
    }
}

/// The byte offset of 1-based (`line`, `column`) in `text`: past the end of
/// a line (without its `\n`) is its end; a line past the last is the end
/// of the text.
pub fn offset_of(text: &str, line: usize, column: usize) -> u64 {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let Some(&start) = starts.get(line - 1) else {
        return text.len() as u64;
    };
    let rest = &text[start..];
    let body = &rest[..rest.find('\n').unwrap_or(rest.len())];
    let k = body
        .char_indices()
        .nth(column - 1)
        .map_or(body.len(), |(i, _)| i);
    (start + k) as u64
}

/// Checks that an error's byte offset agrees with its line and column.
pub fn check_offset(text: &str, e: &utilify_hexdump::Error) {
    if let Some(p) = e.position() {
        assert_eq!(
            p.offset,
            offset_of(text, p.line, p.column),
            "{e:?} in {text:?}"
        );
    }
}
