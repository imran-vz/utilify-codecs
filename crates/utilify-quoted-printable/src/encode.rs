//! RFC 2045 §6.7 encoder.

use alloc::string::String;

use crate::options::{EncodeOptions, Mode};
use crate::push_escape;

const CR: u8 = b'\r';
const LF: u8 = b'\n';

/// Incremental Quoted-Printable encoder (RFC 2045 §6.7).
///
/// Feed input in chunks of any size with [`encode_chunk`](Self::encode_chunk)
/// and call [`finish`](Self::finish) once at the end; the output is the same
/// as [`encode_with`](crate::encode_with) on the concatenated input. The
/// encoder holds back at most two octets between calls, because rule 3
/// (white space at the end of a line) and rule 4 (CRLF in text) depend on
/// what follows; everything else is written immediately.
///
/// ```
/// use utilify_quoted_printable::{EncodeOptions, Encoder};
///
/// let mut encoder = Encoder::new(EncodeOptions::RFC2045);
/// let mut out = String::new();
/// encoder.encode_chunk(b"caf\xE9 ", &mut out);
/// encoder.encode_chunk(b"\r\nok ", &mut out);
/// encoder.finish(&mut out);
/// assert_eq!(out, "caf=E9=20\r\nok=20");
/// ```
#[derive(Debug, Clone)]
pub struct Encoder {
    options: EncodeOptions,
    /// Characters on the current encoded line.
    column: usize,
    /// The last octet of the current line seen so far, not yet written.
    held: Option<u8>,
    /// Text mode: a CR followed `held`; it is a line break if LF follows.
    cr_pending: bool,
}

impl Encoder {
    /// A new encoder with the given options.
    #[must_use]
    pub const fn new(options: EncodeOptions) -> Self {
        Self {
            options,
            column: 0,
            held: None,
            cr_pending: false,
        }
    }

    /// The options this encoder uses.
    #[must_use]
    pub const fn options(&self) -> &EncodeOptions {
        &self.options
    }

    /// Encodes `input`, appending to `out`.
    pub fn encode_chunk(&mut self, input: &[u8], out: &mut String) {
        out.reserve(input.len() + input.len() / 4);
        match self.options.mode {
            Mode::Binary => {
                for &byte in input {
                    self.hold(byte, out);
                }
            }
            Mode::Text => {
                for &byte in input {
                    self.push_text(byte, out);
                }
            }
        }
    }

    /// Writes the octets held back and resets the encoder, so it can encode
    /// another, independent input.
    pub fn finish(&mut self, out: &mut String) {
        if self.cr_pending {
            self.cr_pending = false;
            self.hold(CR, out);
        }
        if let Some(byte) = self.held.take() {
            self.emit(byte, true, out);
        }
        self.column = 0;
    }

    fn push_text(&mut self, byte: u8, out: &mut String) {
        if self.cr_pending {
            self.cr_pending = false;
            if byte == LF {
                self.hard_break(out);
                return;
            }
            // A CR not followed by LF is data (rule 4: encoded as =0D).
            self.hold(CR, out);
        }
        match byte {
            CR => self.cr_pending = true,
            LF => self.hard_break(out),
            _ => self.hold(byte, out),
        }
    }

    /// Makes `byte` the held octet, writing the previous one, which is now
    /// known not to end its line.
    fn hold(&mut self, byte: u8, out: &mut String) {
        if let Some(previous) = self.held.replace(byte) {
            self.emit(previous, false, out);
        }
    }

    fn hard_break(&mut self, out: &mut String) {
        if let Some(byte) = self.held.take() {
            self.emit(byte, true, out);
        }
        out.push_str(self.options.line_ending.as_str());
        self.column = 0;
    }

    /// Writes one octet of an input line, inserting a soft line break first
    /// if needed so no encoded line exceeds the line length (rule 5).
    fn emit(&mut self, byte: u8, is_last: bool, out: &mut String) {
        let literal = match byte {
            // Rule 2.
            33..=60 | 62..=126 => true,
            // Rule 3: never at the end of an encoded line. A soft line
            // break after it is fine, so only the line's last octet counts.
            b' ' | b'\t' => !is_last,
            _ => false,
        };
        let width = if literal { 1 } else { 3 };
        let max = self.options.line_length.max(EncodeOptions::MIN_LINE_LENGTH);
        // Every encoded line but the last of this input line ends with the
        // soft break "=", so it may hold one character fewer.
        let limit = if is_last { max } else { max - 1 };
        if self.column + width > limit {
            out.push('=');
            out.push_str(self.options.line_ending.as_str());
            self.column = 0;
        }
        if literal {
            out.push(char::from(byte));
        } else {
            push_escape(out, byte);
        }
        self.column += width;
    }
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new(EncodeOptions::RFC2045)
    }
}
