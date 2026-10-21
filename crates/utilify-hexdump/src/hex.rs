//! Plain hex strings with delimiters.
//!
//! [`encode`] and [`decode`] work on whole strings; [`display`] and
//! [`encode_to`] write into any [`fmt::Write`] and [`decode_to_slice`] into
//! a caller's buffer, without allocating (they are available without the
//! `alloc` feature). With `std`, [`EncoderWriter`] and [`DecoderReader`]
//! stream through `std::io`; `tokio` and `futures-io` add async versions in
//! [`crate::tokio::hex`] and [`crate::futures_io::hex`].
//!
#![cfg_attr(feature = "alloc", doc = "[`encode`]: encode")]
#![cfg_attr(
    not(feature = "alloc"),
    doc = "[`encode`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/hex/fn.encode.html"
)]
#![cfg_attr(feature = "alloc", doc = "[`decode`]: decode")]
#![cfg_attr(
    not(feature = "alloc"),
    doc = "[`decode`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/hex/fn.decode.html"
)]
#![cfg_attr(feature = "std", doc = "[`EncoderWriter`]: EncoderWriter")]
#![cfg_attr(
    not(feature = "std"),
    doc = "[`EncoderWriter`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/hex/struct.EncoderWriter.html"
)]
#![cfg_attr(feature = "std", doc = "[`DecoderReader`]: DecoderReader")]
#![cfg_attr(
    not(feature = "std"),
    doc = "[`DecoderReader`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/hex/struct.DecoderReader.html"
)]
#![cfg_attr(feature = "tokio", doc = "[`crate::tokio::hex`]: crate::tokio::hex")]
#![cfg_attr(
    not(feature = "tokio"),
    doc = "[`crate::tokio::hex`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/tokio/hex/index.html"
)]
#![cfg_attr(
    feature = "futures-io",
    doc = "[`crate::futures_io::hex`]: crate::futures_io::hex"
)]
#![cfg_attr(
    not(feature = "futures-io"),
    doc = "[`crate::futures_io::hex`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/futures_io/hex/index.html"
)]
//!
//! ```
//! use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
//! # #[cfg(feature = "alloc")] {
//! let s = hex::encode(b"Hi!", &EncodeOptions::new(Delimiter::ZeroXComma));
//! assert_eq!(s, "0x48,0x69,0x21");
//! assert_eq!(hex::decode(&s, None).unwrap(), b"Hi!");
//! # }
//! let mut buf = [0u8; 8];
//! let n = hex::decode_to_slice("de:ad:be:ef", None, &mut buf).unwrap();
//! assert_eq!(&buf[..n], [0xde, 0xad, 0xbe, 0xef]);
//! # let _ = (Delimiter::Colon, EncodeOptions::default());
//! ```

use core::fmt::{self, Write};
use core::str::FromStr;

use crate::error::{Error, ErrorKind, Position};

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

#[cfg(feature = "std")]
pub use crate::io::{DecoderReader, EncoderWriter};

/// How bytes are delimited in a plain hex string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Delimiter {
    /// `48 65 6c`.
    Space,
    /// `%48%65%6c` (URL percent-encoding style, RFC 3986 section 2.1).
    Percent,
    /// `48,65,6c`.
    Comma,
    /// `48;65;6c`.
    SemiColon,
    /// `48:65:6c` (MAC-address style).
    Colon,
    /// One byte per line, `\n`.
    LineFeed,
    /// One byte per line, `\r\n`.
    CrLf,
    /// `0x480x650x6c` (a `0x` prefix on every byte, no separator).
    ZeroX,
    /// `0x48,0x65,0x6c` (C array initialiser style).
    ZeroXComma,
    /// `\x48\x65\x6c` (C/Python string escape style).
    BackslashX,
    /// `48656c` (no delimiter).
    Bare,
}

impl Delimiter {
    /// Every delimiter.
    pub const ALL: [Delimiter; 11] = [
        Delimiter::Space,
        Delimiter::Percent,
        Delimiter::Comma,
        Delimiter::SemiColon,
        Delimiter::Colon,
        Delimiter::LineFeed,
        Delimiter::CrLf,
        Delimiter::ZeroX,
        Delimiter::ZeroXComma,
        Delimiter::BackslashX,
        Delimiter::Bare,
    ];

    /// Text before each byte.
    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Delimiter::Percent => "%",
            Delimiter::ZeroX | Delimiter::ZeroXComma => "0x",
            Delimiter::BackslashX => "\\x",
            _ => "",
        }
    }

    /// Text between bytes.
    #[must_use]
    pub const fn separator(self) -> &'static str {
        match self {
            Delimiter::Space => " ",
            Delimiter::Comma | Delimiter::ZeroXComma => ",",
            Delimiter::SemiColon => ";",
            Delimiter::Colon => ":",
            Delimiter::LineFeed => "\n",
            Delimiter::CrLf => "\r\n",
            _ => "",
        }
    }

    /// The name used by [`Display`](fmt::Display) and [`FromStr`]: `space`,
    /// `percent`, `comma`, `semicolon`, `colon`, `lf`, `crlf`, `0x`,
    /// `0x-comma`, `backslash-x`, `none`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Delimiter::Space => "space",
            Delimiter::Percent => "percent",
            Delimiter::Comma => "comma",
            Delimiter::SemiColon => "semicolon",
            Delimiter::Colon => "colon",
            Delimiter::LineFeed => "lf",
            Delimiter::CrLf => "crlf",
            Delimiter::ZeroX => "0x",
            Delimiter::ZeroXComma => "0x-comma",
            Delimiter::BackslashX => "backslash-x",
            Delimiter::Bare => "none",
        }
    }

    fn describe_prefix(self) -> &'static str {
        match self {
            Delimiter::Percent => "\"%\"",
            Delimiter::ZeroX | Delimiter::ZeroXComma => "\"0x\"",
            Delimiter::BackslashX => "\"\\x\"",
            _ => "a hex digit",
        }
    }

    fn describe_separator(self) -> &'static str {
        match self {
            Delimiter::Space => "\" \"",
            Delimiter::Comma | Delimiter::ZeroXComma => "\",\"",
            Delimiter::SemiColon => "\";\"",
            Delimiter::Colon => "\":\"",
            Delimiter::LineFeed => "a line break",
            Delimiter::CrLf => "\"\\r\\n\"",
            _ => "a hex digit",
        }
    }
}

impl fmt::Display for Delimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The error of parsing a [`Delimiter`] name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnknownDelimiter;

impl fmt::Display for UnknownDelimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown delimiter name")
    }
}

impl core::error::Error for UnknownDelimiter {}

impl FromStr for Delimiter {
    type Err = UnknownDelimiter;
    /// Parses a [`name`](Delimiter::name), ignoring ASCII case.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Delimiter::ALL
            .into_iter()
            .find(|d| d.name().eq_ignore_ascii_case(s))
            .ok_or(UnknownDelimiter)
    }
}

/// Options for encoding.
///
/// ```
/// use utilify_hexdump::hex::{Delimiter, EncodeOptions};
/// // `xxd -p`: bare hex, 30 bytes per line.
/// const XXD_P: EncodeOptions = EncodeOptions::new(Delimiter::Bare).bytes_per_line(30);
/// # let _ = XXD_P;
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// Delimiter between bytes.
    pub delimiter: Delimiter,
    /// Start a new line (`\n`) after this many bytes; 0 for one line. The
    /// line break follows the separator ("48 65 \n6c"), so splitting at the
    /// separator still yields every byte.
    pub bytes_per_line: usize,
    /// Upper-case hex digits.
    pub uppercase: bool,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions::new(Delimiter::Space)
    }
}

impl EncodeOptions {
    /// Options with the given delimiter, one line, lower case.
    #[must_use]
    pub const fn new(delimiter: Delimiter) -> Self {
        EncodeOptions {
            delimiter,
            bytes_per_line: 0,
            uppercase: false,
        }
    }
    /// Sets [`delimiter`](Self::delimiter).
    #[must_use]
    pub const fn delimiter(mut self, d: Delimiter) -> Self {
        self.delimiter = d;
        self
    }
    /// Sets [`bytes_per_line`](Self::bytes_per_line).
    #[must_use]
    pub const fn bytes_per_line(mut self, n: usize) -> Self {
        self.bytes_per_line = n;
        self
    }
    /// Sets [`uppercase`](Self::uppercase).
    #[must_use]
    pub const fn uppercase(mut self, on: bool) -> Self {
        self.uppercase = on;
        self
    }
}

// ------------------------------------------------------------ encoding

/// Encoding state: how many bytes were written so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Encoder {
    opts: EncodeOptions,
    n: u64,
}

impl Encoder {
    pub(crate) fn new(opts: EncodeOptions) -> Self {
        Encoder { opts, n: 0 }
    }

    /// Writes `data`, continuing after the bytes written before.
    pub(crate) fn write<W: Write + ?Sized>(&mut self, data: &[u8], out: &mut W) -> fmt::Result {
        let d = self.opts.delimiter;
        let (prefix, sep) = (d.prefix(), d.separator());
        let digits: &[u8; 16] = if self.opts.uppercase {
            b"0123456789ABCDEF"
        } else {
            b"0123456789abcdef"
        };
        let bpl = self.opts.bytes_per_line as u64;
        for &b in data {
            if self.n > 0 {
                out.write_str(sep)?;
                if bpl > 0 && self.n % bpl == 0 {
                    out.write_char('\n')?;
                }
            }
            out.write_str(prefix)?;
            out.write_char(digits[(b >> 4) as usize] as char)?;
            out.write_char(digits[(b & 15) as usize] as char)?;
            self.n += 1;
        }
        Ok(())
    }
}

/// The length in bytes of the encoding of `n` bytes, or `None` if it does
/// not fit in a `usize`.
#[must_use]
pub fn encoded_len(n: usize, opts: &EncodeOptions) -> Option<usize> {
    let d = opts.delimiter;
    let per = 2 + d.prefix().len();
    let gaps = n.saturating_sub(1);
    let breaks = gaps.checked_div(opts.bytes_per_line).unwrap_or(0);
    n.checked_mul(per)?
        .checked_add(gaps.checked_mul(d.separator().len())?)?
        .checked_add(breaks)
}

/// Writes the encoding of `data` to `out`, without allocating.
///
/// ```
/// use utilify_hexdump::hex::{encode_to, Delimiter, EncodeOptions};
/// let mut s = String::from("key: ");
/// encode_to(b"\x01\xff", &EncodeOptions::new(Delimiter::Colon), &mut s).unwrap();
/// assert_eq!(s, "key: 01:ff");
/// ```
pub fn encode_to<W: Write + ?Sized>(data: &[u8], opts: &EncodeOptions, out: &mut W) -> fmt::Result {
    Encoder::new(*opts).write(data, out)
}

/// The encoding of `data` as a lazy [`Display`](fmt::Display); see
/// [`display`].
#[derive(Clone, Copy, Debug)]
pub struct HexDisplay<'a> {
    data: &'a [u8],
    opts: EncodeOptions,
}

impl fmt::Display for HexDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        encode_to(self.data, &self.opts, f)
    }
}

/// `data` encoded lazily, for `format!` and `write!`.
///
/// ```
/// use utilify_hexdump::hex::{display, Delimiter, EncodeOptions};
/// let opts = EncodeOptions::new(Delimiter::Space).uppercase(true);
/// assert_eq!(format!("[{}]", display(b"\x0a\x0b", &opts)), "[0A 0B]");
/// ```
#[must_use]
pub fn display<'a>(data: &'a [u8], opts: &EncodeOptions) -> HexDisplay<'a> {
    HexDisplay { data, opts: *opts }
}

/// Encodes bytes as a plain hex string.
///
/// ```
/// use utilify_hexdump::hex::{encode, Delimiter, EncodeOptions};
/// assert_eq!(encode(b"Hi!", &EncodeOptions::new(Delimiter::ZeroXComma)), "0x48,0x69,0x21");
/// assert_eq!(encode(b"Hi!", &EncodeOptions::new(Delimiter::Colon).uppercase(true)), "48:69:21");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode(data: &[u8], opts: &EncodeOptions) -> String {
    let mut out = String::new();
    encode_into(data, opts, &mut out);
    out
}

/// Appends the encoding of `data` to `out`.
#[cfg(feature = "alloc")]
pub fn encode_into(data: &[u8], opts: &EncodeOptions, out: &mut String) {
    out.reserve(encoded_len(data.len(), opts).unwrap_or(0));
    // Writing to a `String` cannot fail.
    let _ = encode_to(data, opts, out);
}

/// Encodes bytes as lower-case hex without delimiters.
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode_bare(data: &[u8]) -> String {
    encode(data, &EncodeOptions::new(Delimiter::Bare))
}

// ------------------------------------------------------------ decoding

/// Detects the delimiter from the first bytes of a hex string.
fn detect_bytes(c: &[u8]) -> Option<Delimiter> {
    let hex = |k: usize| c.get(k).is_some_and(u8::is_ascii_hexdigit);
    let at = |k: usize| c.get(k).copied();
    if at(0) == Some(b'0') && matches!(at(1), Some(b'x' | b'X')) && hex(2) && hex(3) {
        return Some(if at(4) == Some(b',') {
            Delimiter::ZeroXComma
        } else {
            Delimiter::ZeroX
        });
    }
    if at(0) == Some(b'\\') && matches!(at(1), Some(b'x' | b'X')) {
        return Some(Delimiter::BackslashX);
    }
    if at(0) == Some(b'%') {
        return Some(Delimiter::Percent);
    }
    if !(hex(0) && hex(1)) {
        return None;
    }
    Some(match at(2) {
        Some(b' ') => Delimiter::Space,
        Some(b',') => Delimiter::Comma,
        Some(b';') => Delimiter::SemiColon,
        Some(b':') => Delimiter::Colon,
        Some(b'\n') => Delimiter::LineFeed,
        Some(b'\r') => Delimiter::CrLf,
        _ => Delimiter::Bare,
    })
}

/// Bytes of look-ahead detection needs. Every test above is an ASCII
/// comparison at a position below 5, and a non-ASCII character fails each
/// of them, so testing bytes decides as testing characters would.
const DETECT_LEN: usize = 5;

/// Detects the delimiter of a plain hex string from its first byte.
///
/// Returns `None` for text that does not start with a hex byte in one of the
/// [`Delimiter`] styles. All candidate readings of a valid string decode to
/// the same bytes, so detection is unambiguous for decoding.
#[must_use]
pub fn detect_delimiter(text: &str) -> Option<Delimiter> {
    let b = text.as_bytes();
    detect_bytes(&b[..b.len().min(DETECT_LEN)])
}

/// Where decoded bytes go.
pub(crate) trait Sink {
    /// Adds a byte; `false` if there is no room.
    fn push(&mut self, b: u8) -> bool;
}

#[cfg(feature = "alloc")]
impl Sink for Vec<u8> {
    fn push(&mut self, b: u8) -> bool {
        Vec::push(self, b);
        true
    }
}

struct SliceSink<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl Sink for SliceSink<'_> {
    fn push(&mut self, b: u8) -> bool {
        match self.buf.get_mut(self.n) {
            Some(slot) => {
                *slot = b;
                self.n += 1;
                true
            }
            None => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    /// Before anything: the delimiter is not known yet.
    Start,
    /// Before a byte's prefix.
    Prefix,
    /// Before the first or second digit of a byte.
    Digit(u8),
    /// After a byte.
    AfterByte,
    /// The text ended correctly.
    Done,
}

/// The strict plain-hex decoder as a state machine over bytes: it decides
/// with at most five bytes of look-ahead, so it decodes a whole string
/// ([`decode`]) and a stream ([`DecoderReader`]) alike.
#[derive(Clone, Debug)]
pub(crate) struct Decoder {
    delimiter: Option<Delimiter>,
    st: St,
    /// Line, from 1.
    line: usize,
    /// Characters consumed on the line.
    col: usize,
    /// Bytes consumed.
    offset: u64,
    acc: u8,
    /// Where the current byte started.
    byte_pos: Position,
}

impl Decoder {
    pub(crate) fn new(delimiter: Option<Delimiter>) -> Self {
        Decoder {
            delimiter,
            st: St::Start,
            line: 1,
            col: 0,
            offset: 0,
            acc: 0,
            byte_pos: Position::new(1, 1, 0),
        }
    }

    fn pos(&self) -> Position {
        Position::new(self.line, self.col + 1, self.offset)
    }

    fn err(&self, kind: ErrorKind) -> Error {
        Error::new(kind, Some(self.pos()))
    }

    /// Consumes `n` ASCII bytes of `input` from `i`.
    fn bump(&mut self, input: &[u8], i: &mut usize, n: usize) {
        for &b in &input[*i..*i + n] {
            if b == b'\n' {
                self.line += 1;
                self.col = 0;
            } else {
                self.col += 1;
            }
        }
        self.offset += n as u64;
        *i += n;
    }

    /// The character at `input[i..]`: `Ok(Some(None))` at the end,
    /// `Ok(None)` when more bytes are needed to tell.
    fn char_at(&self, input: &[u8], i: usize, eof: bool) -> Result<Option<Option<char>>, Error> {
        let Some(&b) = input.get(i) else {
            return Ok(if eof { Some(None) } else { None });
        };
        if b.is_ascii() {
            return Ok(Some(Some(b as char)));
        }
        let width = match b {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(self.err(ErrorKind::InvalidUtf8)),
        };
        if input.len() - i < width {
            return if eof {
                Err(self.err(ErrorKind::InvalidUtf8))
            } else {
                Ok(None)
            };
        }
        match core::str::from_utf8(&input[i..i + width]) {
            Ok(s) => Ok(Some(s.chars().next())),
            Err(_) => Err(self.err(ErrorKind::InvalidUtf8)),
        }
    }

    /// Decodes from `input`, which continues the bytes consumed before;
    /// `eof` says nothing follows it. Returns the number of bytes consumed:
    /// all of them at `eof`, otherwise possibly fewer when the next step
    /// needs more look-ahead (the caller passes the rest again with more).
    /// Decoded bytes go to `out` as they complete.
    pub(crate) fn step<S: Sink>(
        &mut self,
        input: &[u8],
        eof: bool,
        out: &mut S,
    ) -> Result<usize, Error> {
        let mut i = 0;
        loop {
            let rem = input.len() - i;
            match self.st {
                St::Done => {
                    if rem > 0 {
                        return Err(self.err(ErrorKind::TrailingData));
                    }
                    return Ok(i);
                }
                St::Start => {
                    if !eof && rem < DETECT_LEN {
                        return Ok(i);
                    }
                    let rest = &input[i..];
                    if eof && matches!(rest, b"" | b"\n" | b"\r\n") {
                        self.bump(input, &mut i, rem);
                        self.st = St::Done;
                        continue;
                    }
                    let d = match self
                        .delimiter
                        .or_else(|| detect_bytes(&rest[..rem.min(DETECT_LEN)]))
                    {
                        Some(d) => d,
                        None => {
                            let found = self.char_at(input, i, eof)?.flatten();
                            return Err(self.err(ErrorKind::InvalidHexDigit { found }));
                        }
                    };
                    self.delimiter = Some(d);
                    self.st = St::Prefix;
                }
                St::Prefix => {
                    let d = self.delimiter.unwrap_or(Delimiter::Bare);
                    self.byte_pos = self.pos();
                    let p = d.prefix().as_bytes();
                    if p.is_empty() {
                        self.st = St::Digit(0);
                        continue;
                    }
                    if !eof && rem < p.len() {
                        return Ok(i);
                    }
                    let matches = input[i..].len() >= p.len()
                        && p.iter()
                            .zip(&input[i..])
                            .all(|(&e, &f)| e == f || (e == b'x' && f == b'X'));
                    if !matches {
                        return Err(self.err(ErrorKind::ExpectedDelimiter {
                            expected: d.describe_prefix(),
                        }));
                    }
                    self.bump(input, &mut i, p.len());
                    self.st = St::Digit(0);
                }
                St::Digit(k) => {
                    if !eof && rem < 1 {
                        return Ok(i);
                    }
                    let v = input.get(i).and_then(|&b| (b as char).to_digit(16));
                    if let (Some(v), true) = (v, input.get(i).is_some_and(u8::is_ascii)) {
                        self.acc = self.acc.wrapping_mul(16).wrapping_add(v as u8);
                        self.bump(input, &mut i, 1);
                        if k == 0 {
                            self.st = St::Digit(1);
                        } else {
                            if !out.push(self.acc) {
                                return Err(Error::new(
                                    ErrorKind::BufferTooSmall,
                                    Some(self.byte_pos),
                                ));
                            }
                            self.acc = 0;
                            self.st = St::AfterByte;
                        }
                        continue;
                    }
                    let Some(found) = self.char_at(input, i, eof)? else {
                        return Ok(i);
                    };
                    let d = self.delimiter.unwrap_or(Delimiter::Bare);
                    let (sep, prefix) = (d.separator(), d.prefix());
                    let ends = found.is_none_or(|c| {
                        c == '\n' || c == '\r' || sep.starts_with(c) || prefix.starts_with(c)
                    });
                    if k == 1 && ends {
                        return Err(Error::at(
                            ErrorKind::IncompleteByte,
                            self.line,
                            self.col,
                            self.offset - 1,
                        ));
                    }
                    return Err(self.err(ErrorKind::InvalidHexDigit { found }));
                }
                St::AfterByte => {
                    if rem == 0 && eof {
                        self.st = St::Done;
                        continue;
                    }
                    // Separator (2), line break (2) and one more byte.
                    if !eof && rem < 5 {
                        return Ok(i);
                    }
                    let d = self.delimiter.unwrap_or(Delimiter::Bare);
                    let sep = d.separator().as_bytes();
                    let before = self.pos();
                    let had_sep = !sep.is_empty() && input[i..].starts_with(sep);
                    if had_sep {
                        self.bump(input, &mut i, sep.len());
                    }
                    let nl = if input[i..].starts_with(b"\n") {
                        1
                    } else if input[i..].starts_with(b"\r\n") {
                        2
                    } else {
                        0
                    };
                    let had_nl = nl > 0;
                    self.bump(input, &mut i, nl);
                    if i == input.len() {
                        // Only a single final line break may end the text.
                        let sep_is_newline = matches!(d, Delimiter::LineFeed | Delimiter::CrLf);
                        if (had_nl && !had_sep) || (had_sep && sep_is_newline && !had_nl) {
                            self.st = St::Done;
                            continue;
                        }
                        return Err(self.err(ErrorKind::InvalidHexDigit { found: None }));
                    }
                    if !had_sep && !had_nl && !sep.is_empty() {
                        return Err(Error::new(
                            ErrorKind::ExpectedDelimiter {
                                expected: d.describe_separator(),
                            },
                            Some(before),
                        ));
                    }
                    self.st = St::Prefix;
                }
            }
        }
    }
}

/// Decodes a plain hex string strictly into `out`, without allocating.
/// Returns the number of bytes written; [`ErrorKind::BufferTooSmall`] if
/// they do not fit (a string of `n` bytes decodes to at most `n / 2`).
/// The grammar is that of [`decode`].
///
/// On error the contents of `out` are unspecified: bytes decoded before the
/// error may have been written to it.
///
#[cfg_attr(feature = "alloc", doc = "[`decode`]: decode")]
#[cfg_attr(
    not(feature = "alloc"),
    doc = "[`decode`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/hex/fn.decode.html"
)]
pub fn decode_to_slice(
    text: &str,
    delimiter: Option<Delimiter>,
    out: &mut [u8],
) -> Result<usize, Error> {
    let mut sink = SliceSink { buf: out, n: 0 };
    Decoder::new(delimiter).step(text.as_bytes(), true, &mut sink)?;
    Ok(sink.n)
}

/// Decodes a plain hex string strictly.
///
/// `delimiter` `None` detects it with [`detect_delimiter`]. The accepted
/// grammar is exactly what [`encode`] produces with that delimiter, any
/// line width and either case:
///
/// ```text
/// text  = [ byte *( sep byte ) [ newline ] ]
/// byte  = prefix hexdigit hexdigit          ; prefix "0x" also as "0X", "\x" as "\X"
/// sep   = separator [ newline ] | newline   ; newline = "\n" | "\r\n"
/// ```
///
/// ```
/// use utilify_hexdump::hex::{decode, Delimiter};
/// assert_eq!(decode("48 65\n6c 6c 6f", None).unwrap(), b"Hello");
/// assert_eq!(decode("\\x48\\x69", Some(Delimiter::BackslashX)).unwrap(), b"Hi");
/// let err = decode("48 6", None).unwrap_err();
/// assert_eq!((err.line(), err.column()), (Some(1), Some(4)));
/// ```
#[cfg(feature = "alloc")]
pub fn decode(text: &str, delimiter: Option<Delimiter>) -> Result<Vec<u8>, Error> {
    // Grows with the validated output: an invalid text allocates nothing
    // for the bytes it claims.
    let mut out = Vec::new();
    decode_into(text, delimiter, &mut out)?;
    Ok(out)
}

/// [`decode`], appending to `out` (unchanged on error).
#[cfg(feature = "alloc")]
pub fn decode_into(
    text: &str,
    delimiter: Option<Delimiter>,
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    let n = out.len();
    let r = Decoder::new(delimiter).step(text.as_bytes(), true, out);
    if r.is_err() {
        out.truncate(n);
    }
    r.map(|_| ())
}
