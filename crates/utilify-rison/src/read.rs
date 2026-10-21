//! Lexing shared by the `Value` decoder and the serde `Deserializer`:
//! scalars (ids, strings, numbers) and error construction. Every syntax
//! character is ASCII, so scanning works on bytes and slices stay on
//! character boundaries.

use alloc::borrow::Cow;
use alloc::string::String;

use crate::char_class::{is_idchar, is_idstart};
use crate::number::{NumberToken, scan_number, token_to_number};
use crate::{Error, ErrorKind, Expected, Number};

pub(crate) struct Scanner<'a> {
    pub(crate) text: &'a str,
    pub(crate) pos: usize,
}

impl<'a> Scanner<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Scanner { text, pos: 0 }
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    pub(crate) fn peek_at(&self, ahead: usize) -> Option<u8> {
        self.text.as_bytes().get(self.pos + ahead).copied()
    }

    pub(crate) fn at_end(&self) -> bool {
        self.pos >= self.text.len()
    }

    pub(crate) fn char_at(&self, pos: usize) -> char {
        self.text
            .get(pos..)
            .and_then(|s| s.chars().next())
            .unwrap_or('\0')
    }

    pub(crate) fn idstart_here(&self) -> bool {
        self.peek().is_some_and(is_idstart)
    }

    pub(crate) fn err(&self, kind: ErrorKind, offset: usize) -> Error {
        Error::at(kind, offset)
    }

    /// End of input where `expected` was required.
    pub(crate) fn end(&self, expected: Expected) -> Error {
        Error::at(ErrorKind::UnexpectedEnd { expected }, self.text.len())
    }

    /// The character at the current position is not `expected` (or the
    /// input ended).
    pub(crate) fn unexpected(&self, expected: Expected) -> Error {
        if self.at_end() {
            return self.end(expected);
        }
        Error::at(
            ErrorKind::UnexpectedChar {
                found: self.char_at(self.pos),
                expected,
            },
            self.pos,
        )
    }

    /// Consumes `b` if it is next.
    pub(crate) fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// An id (`idstart idchar*`); the current byte is an idstart.
    /// Non-ASCII characters are idchars, so scanning bytes keeps UTF-8
    /// sequences whole.
    pub(crate) fn id(&mut self) -> &'a str {
        let start = self.pos;
        let rest = self.text.as_bytes().get(start + 1..).unwrap_or_default();
        let n = rest.iter().take_while(|&&b| is_idchar(b)).count();
        self.pos = start + 1 + n;
        &self.text[start..self.pos]
    }

    /// A quoted string; the current byte is the opening `'`. Borrowed when
    /// it has no escapes.
    pub(crate) fn string(&mut self) -> Result<Cow<'a, str>, Error> {
        let open = self.pos;
        let b = self.text.as_bytes();
        let mut i = open + 1;
        let mut run = i;
        let mut owned: Option<String> = None;
        loop {
            match b.get(i) {
                None => return Err(self.err(ErrorKind::UnterminatedString, open)),
                Some(b'\'') => {
                    let tail = &self.text[run..i];
                    self.pos = i + 1;
                    return Ok(match owned {
                        None => Cow::Borrowed(tail),
                        Some(mut s) => {
                            s.push_str(tail);
                            Cow::Owned(s)
                        }
                    });
                }
                Some(b'!') => match b.get(i + 1) {
                    None => return Err(self.err(ErrorKind::UnterminatedString, open)),
                    Some(&c @ (b'!' | b'\'')) => {
                        let s = owned.get_or_insert_with(String::new);
                        s.push_str(&self.text[run..i]);
                        s.push(char::from(c));
                        i += 2;
                        run = i;
                    }
                    Some(_) => {
                        return Err(self.err(
                            ErrorKind::InvalidEscape {
                                found: self.char_at(i + 1),
                            },
                            i,
                        ));
                    }
                },
                Some(_) => i += 1,
            }
        }
    }

    /// A key: an id or a quoted string (grammar: `key = id | string`).
    pub(crate) fn key(&mut self) -> Result<Cow<'a, str>, Error> {
        match self.peek() {
            None => Err(self.end(Expected::Key)),
            Some(b'\'') => self.string(),
            Some(_) if self.idstart_here() => Ok(Cow::Borrowed(self.id())),
            Some(_) => Err(self.unexpected(Expected::Key)),
        }
    }

    /// A number token; the current byte is `-` or a digit.
    pub(crate) fn number_token(&mut self) -> Result<NumberToken<'a>, Error> {
        let start = self.pos;
        let rest = self.text.as_bytes().get(start..).unwrap_or_default();
        match scan_number(rest) {
            Some((len, integer)) => {
                self.pos = start + len;
                Ok(NumberToken {
                    text: &self.text[start..start + len],
                    integer,
                })
            }
            None => Err(self.err(ErrorKind::InvalidNumber, start)),
        }
    }

    /// A number; the current byte is `-` or a digit.
    pub(crate) fn number(&mut self) -> Result<Number, Error> {
        let start = self.pos;
        let tok = self.number_token()?;
        token_to_number(&tok).ok_or_else(|| self.err(ErrorKind::NumberOutOfRange, start))
    }
}
