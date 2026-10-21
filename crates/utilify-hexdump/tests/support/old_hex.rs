//! The char-based strict plain-hex decoder of the first release, kept as an
//! oracle: the byte-driven decoder that replaced it (and that streams) must
//! accept the same strings and fail at the same kind, line and column.

use super::Flat;
use utilify_hexdump::hex::{Delimiter, detect_delimiter};

fn describe_prefix(d: Delimiter) -> &'static str {
    match d {
        Delimiter::Percent => "\"%\"",
        Delimiter::ZeroX | Delimiter::ZeroXComma => "\"0x\"",
        Delimiter::BackslashX => "\"\\x\"",
        _ => "a hex digit",
    }
}

fn describe_separator(d: Delimiter) -> &'static str {
    match d {
        Delimiter::Space => "\" \"",
        Delimiter::Comma | Delimiter::ZeroXComma => "\",\"",
        Delimiter::SemiColon => "\";\"",
        Delimiter::Colon => "\":\"",
        Delimiter::LineFeed => "a line break",
        Delimiter::CrLf => "\"\\r\\n\"",
        _ => "a hex digit",
    }
}

struct Cursor<'a> {
    s: &'a [char],
    i: usize,
    line: usize,
    line_start: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn peek_at(&self, k: usize) -> Option<char> {
        self.s.get(self.i + k).copied()
    }
    fn bump(&mut self) {
        if self.peek() == Some('\n') {
            self.line += 1;
            self.line_start = self.i + 1;
        }
        self.i += 1;
    }
    fn pos(&self) -> (usize, usize) {
        (self.line, self.i - self.line_start + 1)
    }
    fn starts_with(&self, lit: &str, fold_x: bool) -> bool {
        lit.chars().enumerate().all(|(k, c)| {
            matches!(self.peek_at(k), Some(f) if f == c || (fold_x && c == 'x' && f == 'X'))
        })
    }
    fn eat(&mut self, lit: &str, fold_x: bool) -> bool {
        if self.starts_with(lit, fold_x) {
            for _ in lit.chars() {
                self.bump();
            }
            true
        } else {
            false
        }
    }
    fn eat_newline(&mut self) -> bool {
        self.eat("\n", false) || self.eat("\r\n", false)
    }
}

pub fn decode(text: &str, delimiter: Option<Delimiter>) -> Result<Vec<u8>, Flat> {
    let chars: Vec<char> = text.chars().collect();
    let mut cur = Cursor {
        s: &chars,
        i: 0,
        line: 1,
        line_start: 0,
    };
    let mut out = Vec::new();
    if chars.is_empty() || text == "\n" || text == "\r\n" {
        return Ok(out);
    }
    let d = match delimiter.or_else(|| detect_delimiter(text)) {
        Some(d) => d,
        None => {
            return Err(Flat::InvalidHexDigit {
                line: 1,
                column: 1,
                found: chars.first().copied(),
            });
        }
    };
    let (prefix, sep) = (d.prefix(), d.separator());
    loop {
        if !prefix.is_empty() && !cur.eat(prefix, true) {
            let (line, column) = cur.pos();
            return Err(Flat::ExpectedDelimiter {
                line,
                column,
                expected: describe_prefix(d),
            });
        }
        let mut v = 0u8;
        for k in 0..2 {
            match cur.peek() {
                Some(c) if c.is_ascii_hexdigit() => {
                    v = v * 16 + c.to_digit(16).unwrap_or(0) as u8;
                    cur.bump();
                }
                found => {
                    let (line, column) = cur.pos();
                    let ends = found.is_none_or(|c| {
                        c == '\n' || c == '\r' || sep.starts_with(c) || prefix.starts_with(c)
                    });
                    if k == 1 && ends {
                        return Err(Flat::IncompleteByte {
                            line,
                            column: column - 1,
                        });
                    }
                    return Err(Flat::InvalidHexDigit {
                        line,
                        column,
                        found,
                    });
                }
            }
        }
        out.push(v);
        if cur.peek().is_none() {
            return Ok(out);
        }
        let (line, column) = cur.pos();
        let had_sep = !sep.is_empty() && cur.eat(sep, false);
        let had_nl = cur.eat_newline();
        let sep_is_newline = matches!(d, Delimiter::LineFeed | Delimiter::CrLf);
        if cur.peek().is_none() {
            if (had_nl && !had_sep) || (had_sep && sep_is_newline && !had_nl) {
                return Ok(out);
            }
            let (line, column) = cur.pos();
            return Err(Flat::InvalidHexDigit {
                line,
                column,
                found: None,
            });
        }
        if !had_sep && !had_nl && !sep.is_empty() {
            return Err(Flat::ExpectedDelimiter {
                line,
                column,
                expected: describe_separator(d),
            });
        }
    }
}
