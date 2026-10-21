//! RFC 2045 §6.7 decoder, strict and lenient.

use alloc::vec::Vec;

use crate::error::{Error, Result};
use crate::hex_value;
use crate::options::{DecodeOptions, LineEnding, Strictness};

/// RFC 2045 §6.7 rule 5.
const MAX_LINE: usize = 76;

/// Where decoded output goes. Runs of one octet are passed as counts, so a
/// sink can hold them without expanding them (the I/O readers do).
pub(crate) trait Sink {
    fn push(&mut self, byte: u8);
    fn extend_from_slice(&mut self, bytes: &[u8]);
    fn push_run(&mut self, byte: u8, count: usize);

    /// Writes held white space, `(octet, count)` runs with `count >= 1`,
    /// and leaves `runs` empty. A sink may take the list as it is, so the
    /// runs are traversed only as they are read.
    fn push_runs(&mut self, runs: &mut Vec<(u8, usize)>) {
        for &(byte, count) in runs.iter() {
            self.push_run(byte, count);
        }
        runs.clear();
    }
}

impl Sink for Vec<u8> {
    fn push(&mut self, byte: u8) {
        Vec::push(self, byte);
    }
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        Vec::extend_from_slice(self, bytes);
    }
    fn push_run(&mut self, byte: u8, count: usize) {
        self.extend(core::iter::repeat_n(byte, count));
    }
}

const CR: u8 = b'\r';
const LF: u8 = b'\n';

/// An `=` whose meaning is not known yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escape {
    None,
    /// `=` at `position`, possibly followed by white space (held in `ws`).
    /// A soft line break if only white space follows it on its line.
    Equals {
        position: usize,
    },
    /// `=` at `position` and one hex digit (value `value`, octet `digit`).
    Digit {
        position: usize,
        value: u8,
        digit: u8,
    },
    /// Lenient only: `=` at `position` directly followed by a second `=`,
    /// possibly followed by white space. If the second `=` is a soft line
    /// break, the first stands alone; otherwise both are data (NOTE item 2).
    EqualsEquals,
}

/// How a line ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineEnd {
    Break,
    EndOfInput,
}

/// Incremental Quoted-Printable decoder (RFC 2045 §6.7).
///
/// Feed input in chunks of any size with [`decode_chunk`](Self::decode_chunk)
/// and call [`finish`](Self::finish) once at the end; the output, and any
/// error with its position, is the same as
/// [`decode_with`](crate::decode_with) on the concatenated input. Escapes,
/// soft line breaks, CRLF pairs and transport padding may be split across
/// chunks.
///
/// Decoded octets are appended to the caller's buffer as soon as they are
/// known. After an error, every further call returns the same error.
///
/// ```
/// use utilify_quoted_printable::{DecodeOptions, Decoder};
///
/// let mut decoder = Decoder::new(DecodeOptions::STRICT);
/// let mut out = Vec::new();
/// decoder.decode_chunk(b"caf=", &mut out)?;
/// decoder.decode_chunk(b"E9 =  \r", &mut out)?;
/// decoder.decode_chunk(b"\n3", &mut out)?;
/// decoder.finish(&mut out)?;
/// assert_eq!(out, b"caf\xE9 3");
/// # Ok::<(), utilify_quoted_printable::Error>(())
/// ```
///
/// Memory use is bounded: besides the output, the decoder holds a run of
/// SPACE/TAB that might be transport padding, run-length encoded: at most 76
/// octets' worth in strict mode, and at most
/// [`DecodeOptions::max_whitespace_segments`] alternations between SPACE
/// and TAB in lenient mode (beyond that, [`Error::WhitespaceLimit`]).
#[derive(Debug, Clone)]
pub struct Decoder {
    options: DecodeOptions,
    strict: bool,
    /// Offset of the next input octet.
    offset: usize,
    /// Offset of the first octet of the current line.
    line_start: usize,
    /// Length of the current line up to its last octet that is not white
    /// space (rule 5 does not count transport padding).
    line_len: usize,
    /// Strict: the current line is longer than 76; skip to its end.
    too_long: bool,
    /// A CR was the last octet seen; it is a line break if LF follows.
    cr_pending: bool,
    escape: Escape,
    /// SPACE/TAB not yet known to be data or transport padding, as
    /// (octet, count) segments.
    ws: Vec<(u8, usize)>,
    error: Option<Error>,
}

impl Decoder {
    /// A new decoder with the given options.
    #[must_use]
    pub const fn new(options: DecodeOptions) -> Self {
        Self {
            options,
            strict: matches!(options.strictness, Strictness::Strict),
            offset: 0,
            line_start: 0,
            line_len: 0,
            too_long: false,
            cr_pending: false,
            escape: Escape::None,
            ws: Vec::new(),
            error: None,
        }
    }

    /// The options this decoder uses.
    #[must_use]
    pub const fn options(&self) -> &DecodeOptions {
        &self.options
    }

    /// Number of input octets consumed so far.
    #[must_use]
    pub const fn position(&self) -> usize {
        self.offset
    }

    /// Decodes `input`, appending decoded octets to `out`.
    ///
    /// # Errors
    ///
    /// In strict mode, an [`Error`] when the input is not valid
    /// Quoted-Printable; its position counts from the start of the stream.
    /// In either mode, [`Error::WhitespaceLimit`]. On error `out` is left as
    /// it was before the call.
    pub fn decode_chunk(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let len = out.len();
        let result = self.decode_chunk_partial(input, out);
        if result.is_err() {
            out.truncate(len);
        }
        result
    }

    /// As [`decode_chunk`](Self::decode_chunk), but on error `out` keeps
    /// the octets decoded before it.
    pub(crate) fn decode_chunk_partial<S: Sink>(
        &mut self,
        input: &[u8],
        out: &mut S,
    ) -> Result<()> {
        if let Some(error) = self.error {
            return Err(error);
        }
        // No up-front reservation: the output grows only as decoded octets
        // need room (padding or invalid input may produce nothing).
        for &byte in input {
            let position = self.offset;
            self.offset += 1;
            if let Err(error) = self.byte(byte, position, out) {
                self.error = Some(error);
                return Err(error);
            }
        }
        Ok(())
    }

    /// Ends the input: resolves what is held back and resets the decoder
    /// (unless it failed), so it can decode another, independent input.
    ///
    /// # Errors
    ///
    /// As [`decode_chunk`](Self::decode_chunk); in particular
    /// [`Error::EqualsAtEnd`] and [`Error::InvalidEscape`] for input that
    /// ends inside an escape. On error `out` is left as it was.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<()> {
        let len = out.len();
        let result = self.finish_partial(out);
        if result.is_err() {
            out.truncate(len);
        }
        result
    }

    /// As [`finish`](Self::finish), keeping partial output on error.
    pub(crate) fn finish_partial<S: Sink>(&mut self, out: &mut S) -> Result<()> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let result = self.end_of_input(out);
        match result {
            Ok(()) => *self = Self::new(self.options),
            Err(error) => self.error = Some(error),
        }
        result
    }

    fn end_of_input<S: Sink>(&mut self, out: &mut S) -> Result<()> {
        if self.cr_pending {
            self.cr_pending = false;
            self.content(CR, self.offset - 1, out)?;
        }
        self.end_line(LineEnd::EndOfInput, out)
    }

    fn byte<S: Sink>(&mut self, byte: u8, position: usize, out: &mut S) -> Result<()> {
        if self.cr_pending {
            self.cr_pending = false;
            if byte == LF {
                self.end_line(LineEnd::Break, out)?;
                self.line_start = position + 1;
                return Ok(());
            }
            self.content(CR, position - 1, out)?;
        }
        match byte {
            CR => self.cr_pending = true,
            LF => {
                // A bare LF: a changed newline convention, which §6.7 says
                // to expect in transport; only lenient mode accepts it.
                if self.strict {
                    // Report what precedes the LF first.
                    if self.too_long {
                        return Err(Error::LineTooLong {
                            position: self.line_start,
                            length: self.line_len,
                        });
                    }
                    if let Escape::Digit { position: at, .. } = self.escape {
                        return Err(Error::InvalidEscape { position: at });
                    }
                    return Err(Error::BareLineBreak { position });
                }
                self.end_line(LineEnd::Break, out)?;
                self.line_start = position + 1;
            }
            _ => self.content(byte, position, out)?,
        }
        Ok(())
    }

    /// An octet of the current line (not part of its line break).
    fn content<S: Sink>(&mut self, byte: u8, position: usize, out: &mut S) -> Result<()> {
        if byte == b' ' || byte == b'\t' {
            return self.white_space(byte, position, out);
        }
        self.line_len = position - self.line_start + 1;
        if self.too_long {
            return Ok(());
        }
        if self.strict && self.line_len > MAX_LINE {
            self.too_long = true;
            self.ws.clear();
            self.escape = Escape::None;
            return Ok(());
        }
        // White space before this octet is data, not transport padding, and
        // an `=` before it is not a soft line break.
        match self.escape {
            Escape::Equals { position: at } if !self.ws.is_empty() => {
                if self.strict {
                    return Err(Error::InvalidEscape { position: at });
                }
                self.flush_pending(out);
            }
            Escape::EqualsEquals => self.flush_pending(out),
            _ => self.write_ws(out),
        }
        self.token(byte, position, out)
    }

    /// Lenient: writes held white space as data, with any `=` (or `==`) that
    /// is now known not to be a soft line break before it (NOTE item 2: an
    /// invalid `=` and the character after it are kept unchanged).
    fn flush_pending<S: Sink>(&mut self, out: &mut S) {
        match self.escape {
            Escape::Equals { .. } => out.push(b'='),
            Escape::EqualsEquals => out.extend_from_slice(b"=="),
            Escape::None | Escape::Digit { .. } => {}
        }
        self.escape = Escape::None;
        self.write_ws(out);
    }

    /// Writes the held white space as data.
    fn write_ws<S: Sink>(&mut self, out: &mut S) {
        out.push_runs(&mut self.ws);
    }

    fn white_space<S: Sink>(&mut self, byte: u8, position: usize, out: &mut S) -> Result<()> {
        if self.too_long {
            return Ok(());
        }
        if let Escape::Digit {
            position: at,
            digit,
            ..
        } = self.escape
        {
            // `=X` then white space: not an escape (rule 1).
            if self.strict {
                return Err(Error::InvalidEscape { position: at });
            }
            out.push(b'=');
            out.push(digit);
            self.escape = Escape::None;
        }
        // Strict: beyond column 76 the run is either transport padding or
        // makes the line too long; either way its octets are not needed.
        if self.strict && position - self.line_start >= MAX_LINE {
            return Ok(());
        }
        if let Some((last, count)) = self.ws.last_mut() {
            if *last == byte {
                *count += 1;
                return Ok(());
            }
        }
        let limit = self.options.max_whitespace_segments;
        if !self.strict && self.ws.len() >= limit {
            return Err(Error::WhitespaceLimit { position, limit });
        }
        self.ws.push((byte, 1));
        Ok(())
    }

    /// An octet that is not white space, CR of a CRLF or LF, with no white
    /// space held.
    fn token<S: Sink>(&mut self, byte: u8, position: usize, out: &mut S) -> Result<()> {
        match self.escape {
            Escape::None => self.plain(byte, position, out),
            Escape::Equals { position: at } => {
                if let Some(value) = hex_value(byte, self.strict) {
                    self.escape = Escape::Digit {
                        position: at,
                        value,
                        digit: byte,
                    };
                } else if self.strict {
                    return Err(Error::InvalidEscape { position: at });
                } else if byte == b'=' {
                    self.escape = Escape::EqualsEquals;
                } else {
                    out.push(b'=');
                    out.push(byte);
                    self.escape = Escape::None;
                }
                Ok(())
            }
            Escape::Digit {
                position: at,
                value,
                digit,
            } => {
                self.escape = Escape::None;
                if let Some(low) = hex_value(byte, self.strict) {
                    out.push(value << 4 | low);
                    Ok(())
                } else if self.strict {
                    Err(Error::InvalidEscape { position: at })
                } else {
                    // NOTE item 2: keep `=X`; this octet starts afresh.
                    out.push(b'=');
                    out.push(digit);
                    self.plain(byte, position, out)
                }
            }
            Escape::EqualsEquals => {
                // Not reached: `content` flushes this state first.
                self.flush_pending(out);
                self.plain(byte, position, out)
            }
        }
    }

    /// An octet outside any escape.
    fn plain<S: Sink>(&mut self, byte: u8, position: usize, out: &mut S) -> Result<()> {
        match byte {
            b'=' => self.escape = Escape::Equals { position },
            33..=126 => out.push(byte),
            _ => {
                if self.strict {
                    return Err(if byte == CR {
                        Error::BareLineBreak { position }
                    } else {
                        Error::InvalidCharacter { position, byte }
                    });
                }
                // NOTE item 4 allows dropping these; keeping them loses
                // nothing (see the crate documentation).
                out.push(byte);
            }
        }
        Ok(())
    }

    fn end_line<S: Sink>(&mut self, end: LineEnd, out: &mut S) -> Result<()> {
        if self.too_long {
            return Err(Error::LineTooLong {
                position: self.line_start,
                length: self.line_len,
            });
        }
        // Held white space is transport padding (rule 3): dropped.
        let soft = match self.escape {
            Escape::None => false,
            // Rule 5: a final `=` is a soft line break.
            Escape::Equals { position } => {
                if end == LineEnd::EndOfInput && self.strict {
                    // NOTE item 3: "=" cannot be the ultimate character.
                    return Err(Error::EqualsAtEnd { position });
                }
                true
            }
            Escape::Digit {
                position, digit, ..
            } => {
                if self.strict {
                    return Err(Error::InvalidEscape { position });
                }
                out.push(b'=');
                out.push(digit);
                false
            }
            Escape::EqualsEquals => {
                out.push(b'=');
                true
            }
        };
        self.escape = Escape::None;
        self.ws.clear();
        self.line_len = 0;
        if end == LineEnd::Break && !soft {
            out.extend_from_slice(match self.options.line_ending {
                LineEnding::CrLf => b"\r\n",
                LineEnding::Lf => b"\n",
            });
        }
        Ok(())
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new(DecodeOptions::STRICT)
    }
}
