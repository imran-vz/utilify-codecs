//! Sans-I/O streaming: input in chunks, references split anywhere.

use core::fmt;

use crate::decode::{
    Context, DecodeOptions, ErrorMode, MAX_NAME, accumulate, lookup_bytes, numeric_end,
    prefix_lookup,
};
use crate::encode::{EncodeOptions, encode_to};
use crate::error::{Error, LineCounter, ParseError, ParseErrorKind, Position, Result};

/// The tokenizer's state between chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Outside a reference.
    Data,
    /// After `&` (13.2.5.77).
    Amp,
    /// Buffering a name (13.2.5.78). `buf[..len]` is a prefix of some name;
    /// `buf[..matched]` is the longest legacy (semicolon-less) name seen.
    Named {
        len: u8,
        matched: u8,
        value: &'static str,
    },
    /// 13.2.5.79 Ambiguous ampersand state.
    Ambiguous,
    /// After `&#` (13.2.5.80).
    Numeric,
    /// After `&#x` or `&#X` (13.2.5.81); `upper` is `X`.
    HexStart { upper: bool },
    /// In the digits (13.2.5.82 / 13.2.5.83).
    Digits { hex: bool, code: u32 },
}

/// Holds up to three bytes of a UTF-8 sequence split across chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Utf8Carry {
    buf: [u8; 4],
    len: u8,
}

impl Utf8Carry {
    /// Completes the carried character with the first bytes of `chunk` and
    /// passes it to `emit`; returns the rest of `chunk`. If `chunk` is too
    /// short to complete it, absorbs `chunk` and returns `&[]`. `Err(())` if
    /// the sequence is invalid.
    fn complete<'c>(
        &mut self,
        chunk: &'c [u8],
        emit: impl FnOnce(&str) -> Result<()>,
    ) -> core::result::Result<Result<&'c [u8]>, ()> {
        if self.len == 0 {
            return Ok(Ok(chunk));
        }
        let have = usize::from(self.len);
        let need: usize = match self.buf[0] {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return Err(()),
        };
        let take = need.saturating_sub(have).min(chunk.len());
        let mut tmp = self.buf;
        tmp[have..have + take].copy_from_slice(&chunk[..take]);
        if have + take < need {
            return match core::str::from_utf8(&tmp[..have + take]) {
                Err(e) if e.error_len().is_none() => {
                    self.buf = tmp;
                    self.len = (have + take) as u8;
                    Ok(Ok(&[]))
                }
                _ => Err(()),
            };
        }
        match core::str::from_utf8(&tmp[..need]) {
            Ok(s) => {
                self.len = 0;
                Ok(emit(s).map(|()| &chunk[take..]))
            }
            Err(_) => Err(()),
        }
    }
}

/// A streaming decoder: feed it the input in chunks, in order, then call
/// [`finish`](StreamDecoder::finish). References may be split anywhere
/// between chunks. Needs no allocator; its size is fixed (about 100 bytes).
///
/// Output is written to any [`fmt::Write`] as soon as it is known. Positions
/// in errors are relative to the start of the whole stream.
///
/// ```
/// use utilify_html_entities::{DecodeOptions, StreamDecoder};
/// let mut d = StreamDecoder::new(DecodeOptions::STRICT);
/// let mut out = String::new();
/// for chunk in ["caf&eac", "ute; &#x1F6", "00;", " &am", "p;"] {
///     d.push(chunk, &mut out).unwrap();
/// }
/// d.finish(&mut out).unwrap();
/// assert_eq!(out, "café 😀 &");
/// ```
///
/// Bytes split inside a UTF-8 sequence work too:
///
/// ```
/// use utilify_html_entities::{DecodeOptions, StreamDecoder};
/// let mut d = StreamDecoder::new(DecodeOptions::RECOVER);
/// let mut out = String::new();
/// d.push_bytes(b"\xC3", &mut out).unwrap();
/// d.push_bytes(b"\xA9 &copy", &mut out).unwrap();
/// d.finish(&mut out).unwrap();
/// assert_eq!(out, "é ©");
/// ```
#[derive(Debug, Clone)]
pub struct StreamDecoder {
    options: DecodeOptions,
    state: State,
    buf: [u8; MAX_NAME],
    /// Position of the current reference's `&`.
    amp: Position,
    /// Position of the next input byte not yet counted.
    lines: LineCounter,
    carry: Utf8Carry,
    failed: Option<Error>,
}

/// Where parse errors go.
enum Report<'a> {
    /// Per the options: fail (strict) or ignore (recover).
    Mode(ErrorMode),
    /// Recover and pass each error on.
    Callback(&'a mut dyn FnMut(ParseError)),
}

impl StreamDecoder {
    /// A decoder at the start of a stream.
    #[must_use]
    pub const fn new(options: DecodeOptions) -> Self {
        Self {
            options,
            state: State::Data,
            buf: [0; MAX_NAME],
            amp: Position::START,
            lines: LineCounter::new(),
            carry: Utf8Carry {
                buf: [0; 4],
                len: 0,
            },
            failed: None,
        }
    }

    /// Back to the start of a new stream, with the same options, discarding
    /// any pending reference and any error.
    pub fn reset(&mut self) {
        *self = Self::new(self.options);
    }

    /// The options this decoder uses.
    #[must_use]
    pub const fn options(&self) -> &DecodeOptions {
        &self.options
    }

    /// The position of the next input byte: the total input consumed so far.
    #[must_use]
    pub const fn position(&self) -> Position {
        let mut p = self.lines.position();
        p.offset += self.carry.len as u64;
        p
    }

    /// Decodes the next chunk of input. Output for references that are not
    /// complete yet is held back until a later chunk or `finish`.
    ///
    /// With [`ErrorMode::Strict`], the first parse error is returned, and
    /// every later call returns it again until `finish`.
    pub fn push<W: fmt::Write + ?Sized>(&mut self, chunk: &str, out: &mut W) -> Result<()> {
        let mode = Report::Mode(self.options.errors);
        self.push_str_inner(chunk, out, mode)
    }

    /// Like [`push`](StreamDecoder::push) for UTF-8 bytes. A UTF-8 sequence
    /// may be split between chunks; invalid UTF-8 is an
    /// [`ErrorKind::InvalidUtf8`](crate::ErrorKind::InvalidUtf8) error.
    pub fn push_bytes<W: fmt::Write + ?Sized>(&mut self, chunk: &[u8], out: &mut W) -> Result<()> {
        let mode = Report::Mode(self.options.errors);
        self.push_bytes_inner(chunk, out, mode)
    }

    /// Ends the stream: flushes a reference left open at the end, and checks
    /// that the input did not end inside a UTF-8 sequence. On success the
    /// decoder is reset and can decode a new stream; on failure it keeps
    /// returning the same error (from `finish` and `push*`) until
    /// [`reset`](StreamDecoder::reset).
    pub fn finish<W: fmt::Write + ?Sized>(&mut self, out: &mut W) -> Result<()> {
        let mode = Report::Mode(self.options.errors);
        self.finish_inner(out, mode)
    }

    /// Like [`push`](StreamDecoder::push), but recovers from parse errors
    /// whatever the error mode, and passes each one to `on_error` in input
    /// order. Fails only on [`ErrorKind::Fmt`](crate::ErrorKind::Fmt).
    pub fn push_reporting<W: fmt::Write + ?Sized>(
        &mut self,
        chunk: &str,
        out: &mut W,
        on_error: &mut dyn FnMut(ParseError),
    ) -> Result<()> {
        self.push_str_inner(chunk, out, Report::Callback(on_error))
    }

    /// Like [`push_bytes`](StreamDecoder::push_bytes) with error reporting as
    /// in [`push_reporting`](StreamDecoder::push_reporting). UTF-8 errors are
    /// still returned.
    pub fn push_bytes_reporting<W: fmt::Write + ?Sized>(
        &mut self,
        chunk: &[u8],
        out: &mut W,
        on_error: &mut dyn FnMut(ParseError),
    ) -> Result<()> {
        self.push_bytes_inner(chunk, out, Report::Callback(on_error))
    }

    /// Like [`finish`](StreamDecoder::finish) with error reporting as in
    /// [`push_reporting`](StreamDecoder::push_reporting).
    pub fn finish_reporting<W: fmt::Write + ?Sized>(
        &mut self,
        out: &mut W,
        on_error: &mut dyn FnMut(ParseError),
    ) -> Result<()> {
        self.finish_inner(out, Report::Callback(on_error))
    }

    fn push_str_inner<W: fmt::Write + ?Sized>(
        &mut self,
        chunk: &str,
        out: &mut W,
        mut report: Report<'_>,
    ) -> Result<()> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.carry.len != 0 {
            // A str chunk cannot complete a split UTF-8 sequence.
            return self.fail(Error::invalid_utf8(self.lines.position()));
        }
        let r = self.run(chunk, out, &mut report);
        self.keep(r)
    }

    fn push_bytes_inner<W: fmt::Write + ?Sized>(
        &mut self,
        chunk: &[u8],
        out: &mut W,
        mut report: Report<'_>,
    ) -> Result<()> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let mut carry = self.carry;
        let at = self.lines.position();
        let rest = carry.complete(chunk, |s| self.run(s, out, &mut report));
        self.carry = carry;
        let rest = match rest {
            Err(()) => return self.fail(Error::invalid_utf8(at)),
            Ok(Err(e)) => return self.keep(Err(e)),
            Ok(Ok(rest)) => rest,
        };
        match core::str::from_utf8(rest) {
            Ok(s) => {
                let r = self.run(s, out, &mut report);
                self.keep(r)
            }
            Err(e) => {
                let n = e.valid_up_to();
                let valid = core::str::from_utf8(&rest[..n]).unwrap_or_default();
                let r = self.run(valid, out, &mut report);
                self.keep(r)?;
                if e.error_len().is_some() {
                    return self.fail(Error::invalid_utf8(self.lines.position()));
                }
                let tail = &rest[n..];
                self.carry.buf[..tail.len()].copy_from_slice(tail);
                self.carry.len = tail.len() as u8;
                Ok(())
            }
        }
    }

    fn finish_inner<W: fmt::Write + ?Sized>(
        &mut self,
        out: &mut W,
        mut report: Report<'_>,
    ) -> Result<()> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let r = self.eof(out, &mut report).and_then(|()| {
            if self.carry.len == 0 {
                Ok(())
            } else {
                Err(Error::invalid_utf8(self.lines.position()))
            }
        });
        match r {
            Ok(()) => self.reset(),
            Err(e) => self.failed = Some(e),
        }
        r
    }

    fn fail(&mut self, e: Error) -> Result<()> {
        self.failed = Some(e);
        Err(e)
    }

    fn keep(&mut self, r: Result<()>) -> Result<()> {
        if let Err(e) = r {
            self.failed = Some(e);
        }
        r
    }

    fn error(&self, kind: ParseErrorKind, report: &mut Report<'_>) -> Result<()> {
        let e = ParseError::new(kind, self.amp);
        match report {
            Report::Mode(ErrorMode::Strict) => Err(e.into()),
            Report::Mode(ErrorMode::Recover) => Ok(()),
            Report::Callback(f) => {
                f(e);
                Ok(())
            }
        }
    }

    /// Runs the state machine over `s`.
    fn run<W: fmt::Write + ?Sized>(
        &mut self,
        s: &str,
        out: &mut W,
        report: &mut Report<'_>,
    ) -> Result<()> {
        let b = s.as_bytes();
        let mut i = 0;
        let mut counted = 0; // self.lines is at s[counted]
        while i < b.len() {
            match self.state {
                State::Data => match b[i..].iter().position(|&c| c == b'&') {
                    None => {
                        out.write_str(&s[i..])?;
                        i = b.len();
                    }
                    Some(off) => {
                        let amp = i + off;
                        out.write_str(&s[i..amp])?;
                        self.lines.advance(&s[counted..amp]);
                        counted = amp;
                        self.amp = self.lines.position();
                        self.state = State::Amp;
                        i = amp + 1;
                    }
                },
                State::Ambiguous => {
                    let n = b[i..]
                        .iter()
                        .take_while(|c| c.is_ascii_alphanumeric())
                        .count();
                    out.write_str(&s[i..i + n])?;
                    i += n;
                    if i < b.len() {
                        if b[i] == b';' {
                            self.error(ParseErrorKind::UnknownNamedCharacterReference, report)?;
                        }
                        // Reconsume in the return state.
                        self.state = State::Data;
                    }
                }
                _ => {
                    if self.step(b[i], out, report)? {
                        i += 1;
                    }
                }
            }
        }
        self.lines.advance(&s[counted..]);
        Ok(())
    }

    /// One input byte in a reference state. Returns whether it was consumed
    /// (`false`: reconsume it in the new state).
    fn step<W: fmt::Write + ?Sized>(
        &mut self,
        c: u8,
        out: &mut W,
        report: &mut Report<'_>,
    ) -> Result<bool> {
        match self.state {
            State::Data | State::Ambiguous => Ok(false),
            // 13.2.5.77 Character reference state.
            State::Amp => {
                if c.is_ascii_alphanumeric() {
                    self.state = State::Named {
                        len: 0,
                        matched: 0,
                        value: "",
                    };
                    Ok(false)
                } else if c == b'#' {
                    self.state = State::Numeric;
                    Ok(true)
                } else {
                    out.write_char('&')?;
                    self.state = State::Data;
                    Ok(false)
                }
            }
            // 13.2.5.78 Named character reference state.
            State::Named {
                len,
                matched,
                value,
            } => {
                let n = usize::from(len);
                if c.is_ascii_alphanumeric() && n + 1 < MAX_NAME {
                    self.buf[n] = c;
                    let (prefix, exact) = prefix_lookup(&self.buf[..=n]);
                    if prefix {
                        let (matched, value) = match exact {
                            Some(v) => (len + 1, v),
                            None => (matched, value),
                        };
                        self.state = State::Named {
                            len: len + 1,
                            matched,
                            value,
                        };
                        return Ok(true);
                    }
                } else if c == b';' && n < MAX_NAME {
                    self.buf[n] = b';';
                    if let Some(v) = lookup_bytes(&self.buf[..=n]) {
                        out.write_str(v)?;
                        self.state = State::Data;
                        return Ok(true);
                    }
                }
                self.resolve_named(Some(c), out, report)?;
                Ok(false)
            }
            // 13.2.5.80 Numeric character reference state.
            State::Numeric => {
                if c == b'x' || c == b'X' {
                    self.state = State::HexStart { upper: c == b'X' };
                    Ok(true)
                } else if c.is_ascii_digit() {
                    self.state = State::Digits {
                        hex: false,
                        code: accumulate(0, c, 10),
                    };
                    Ok(true)
                } else {
                    self.error(ParseErrorKind::AbsenceOfDigits, report)?;
                    out.write_str("&#")?;
                    self.state = State::Data;
                    Ok(false)
                }
            }
            // 13.2.5.81 Hexadecimal character reference start state.
            State::HexStart { upper } => {
                if c.is_ascii_hexdigit() {
                    self.state = State::Digits {
                        hex: true,
                        code: accumulate(0, c, 16),
                    };
                    Ok(true)
                } else {
                    self.error(ParseErrorKind::AbsenceOfDigits, report)?;
                    out.write_str(if upper { "&#X" } else { "&#x" })?;
                    self.state = State::Data;
                    Ok(false)
                }
            }
            // 13.2.5.82 / 13.2.5.83 Hexadecimal / decimal character reference state.
            State::Digits { hex, code } => {
                let digit = if hex {
                    c.is_ascii_hexdigit()
                } else {
                    c.is_ascii_digit()
                };
                if digit {
                    let radix = if hex { 16 } else { 10 };
                    self.state = State::Digits {
                        hex,
                        code: accumulate(code, c, radix),
                    };
                    Ok(true)
                } else if c == b';' {
                    self.numeric_end(code, out, report)?;
                    Ok(true)
                } else {
                    self.error(ParseErrorKind::MissingSemicolon, report)?;
                    self.numeric_end(code, out, report)?;
                    Ok(false)
                }
            }
        }
    }

    /// The end of the named reference state when no longer name matches:
    /// `next` is the character after the buffered name (`None` at the end of
    /// input).
    fn resolve_named<W: fmt::Write + ?Sized>(
        &mut self,
        next: Option<u8>,
        out: &mut W,
        report: &mut Report<'_>,
    ) -> Result<()> {
        let State::Named {
            len,
            matched,
            value,
        } = self.state
        else {
            return Ok(());
        };
        let (len, matched) = (usize::from(len), usize::from(matched));
        // The buffer holds ASCII alphanumerics only.
        let name = core::str::from_utf8(&self.buf[..len]).unwrap_or_default();
        if matched == 0 {
            // No match: flush, then the ambiguous ampersand state.
            out.write_char('&')?;
            out.write_str(name)?;
            self.state = State::Ambiguous;
            return Ok(());
        }
        let after = if matched < len {
            Some(self.buf[matched])
        } else {
            next
        };
        if self.options.context == Context::Attribute
            && after.is_some_and(|c| c == b'=' || c.is_ascii_alphanumeric())
        {
            // "For historical reasons": flush as written.
            out.write_char('&')?;
            out.write_str(name)?;
        } else {
            // Matches in the buffer never end in `;` (that case is decoded
            // directly), so this is always the missing-semicolon error.
            self.error(ParseErrorKind::MissingSemicolon, report)?;
            out.write_str(value)?;
            out.write_str(&name[matched..])?;
        }
        self.state = State::Data;
        Ok(())
    }

    fn numeric_end<W: fmt::Write + ?Sized>(
        &mut self,
        code: u32,
        out: &mut W,
        report: &mut Report<'_>,
    ) -> Result<()> {
        let (ch, kind) = numeric_end(code);
        if let Some(kind) = kind {
            self.error(kind, report)?;
        }
        out.write_char(ch)?;
        self.state = State::Data;
        Ok(())
    }

    /// End of input in the current state.
    fn eof<W: fmt::Write + ?Sized>(&mut self, out: &mut W, report: &mut Report<'_>) -> Result<()> {
        match self.state {
            State::Data | State::Ambiguous => {}
            State::Amp => out.write_char('&')?,
            State::Named { .. } => self.resolve_named(None, out, report)?,
            State::Numeric => {
                self.error(ParseErrorKind::AbsenceOfDigits, report)?;
                out.write_str("&#")?;
            }
            State::HexStart { upper } => {
                self.error(ParseErrorKind::AbsenceOfDigits, report)?;
                out.write_str(if upper { "&#X" } else { "&#x" })?;
            }
            State::Digits { code, .. } => {
                self.error(ParseErrorKind::MissingSemicolon, report)?;
                self.numeric_end(code, out, report)?;
            }
        }
        self.state = State::Data;
        Ok(())
    }
}

/// A streaming encoder for byte input: UTF-8 sequences may be split between
/// chunks. (For `&str` chunks, [`encode_to`] on each chunk is already
/// streaming; [`StreamEncoder::push`] does the same and keeps positions.)
/// Needs no allocator.
///
/// ```
/// use utilify_html_entities::{EncodeOptions, StreamEncoder};
/// let mut e = StreamEncoder::new(EncodeOptions::ASCII_ONLY);
/// let mut out = String::new();
/// e.push_bytes(b"caf\xC3", &mut out).unwrap();
/// e.push_bytes(b"\xA9 & co", &mut out).unwrap();
/// e.finish(&mut out).unwrap();
/// assert_eq!(out, "caf&#xe9; &amp; co");
/// ```
#[derive(Debug, Clone)]
pub struct StreamEncoder {
    options: EncodeOptions,
    lines: LineCounter,
    carry: Utf8Carry,
    failed: Option<Error>,
}

impl StreamEncoder {
    /// An encoder at the start of a stream.
    #[must_use]
    pub const fn new(options: EncodeOptions) -> Self {
        Self {
            options,
            lines: LineCounter::new(),
            carry: Utf8Carry {
                buf: [0; 4],
                len: 0,
            },
            failed: None,
        }
    }

    /// Back to the start of a new stream, with the same options, discarding
    /// any partial UTF-8 sequence and any error.
    pub fn reset(&mut self) {
        *self = Self::new(self.options);
    }

    /// The options this encoder uses.
    #[must_use]
    pub const fn options(&self) -> &EncodeOptions {
        &self.options
    }

    /// The position of the next input byte: the total input consumed so far.
    #[must_use]
    pub const fn position(&self) -> Position {
        let mut p = self.lines.position();
        p.offset += self.carry.len as u64;
        p
    }

    /// Encodes a chunk of text.
    pub fn push<W: fmt::Write + ?Sized>(&mut self, chunk: &str, out: &mut W) -> Result<()> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.carry.len != 0 {
            return self.fail(Error::invalid_utf8(self.lines.position()));
        }
        let r = self.run(chunk, out);
        self.keep(r)
    }

    /// Encodes a chunk of UTF-8 bytes.
    pub fn push_bytes<W: fmt::Write + ?Sized>(&mut self, chunk: &[u8], out: &mut W) -> Result<()> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let mut carry = self.carry;
        let at = self.lines.position();
        let rest = carry.complete(chunk, |s| self.run(s, out));
        self.carry = carry;
        let rest = match rest {
            Err(()) => return self.fail(Error::invalid_utf8(at)),
            Ok(Err(e)) => return self.keep(Err(e)),
            Ok(Ok(rest)) => rest,
        };
        match core::str::from_utf8(rest) {
            Ok(s) => {
                let r = self.run(s, out);
                self.keep(r)
            }
            Err(e) => {
                let n = e.valid_up_to();
                let valid = core::str::from_utf8(&rest[..n]).unwrap_or_default();
                let r = self.run(valid, out);
                self.keep(r)?;
                if e.error_len().is_some() {
                    return self.fail(Error::invalid_utf8(self.lines.position()));
                }
                let tail = &rest[n..];
                self.carry.buf[..tail.len()].copy_from_slice(tail);
                self.carry.len = tail.len() as u8;
                Ok(())
            }
        }
    }

    /// Ends the stream, checking that it did not end inside a UTF-8
    /// sequence. On success the encoder is reset; on failure it keeps
    /// returning the same error until [`reset`](StreamEncoder::reset). Writes nothing: encoding has no
    /// pending output. (`out` is taken for symmetry with
    /// [`StreamDecoder::finish`].)
    pub fn finish<W: fmt::Write + ?Sized>(&mut self, out: &mut W) -> Result<()> {
        let _ = out;
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.carry.len != 0 {
            return self.fail(Error::invalid_utf8(self.lines.position()));
        }
        self.reset();
        Ok(())
    }

    fn run<W: fmt::Write + ?Sized>(&mut self, s: &str, out: &mut W) -> Result<()> {
        encode_to(s, out, &self.options)?;
        self.lines.advance(s);
        Ok(())
    }

    fn fail(&mut self, e: Error) -> Result<()> {
        self.failed = Some(e);
        Err(e)
    }

    fn keep(&mut self, r: Result<()>) -> Result<()> {
        if let Err(e) = r {
            self.failed = Some(e);
        }
        r
    }
}
