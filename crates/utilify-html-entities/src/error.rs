//! Error and position types.

use core::fmt;

/// Where something is in the input: byte offset, line and column.
///
/// Lines and columns start at 1. A line ends at LF, CR or CR LF (the line
/// breaks the HTML input stream preprocessing of section 13.2.3.5 recognises).
/// Columns count Unicode scalar values, not bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub struct Position {
    /// Byte offset from the start of the input.
    pub offset: u64,
    /// Line number, from 1.
    pub line: u64,
    /// Column number in scalar values, from 1.
    pub column: u64,
}

impl Position {
    /// The start of the input: offset 0, line 1, column 1.
    pub const START: Self = Self {
        offset: 0,
        line: 1,
        column: 1,
    };
}

impl Default for Position {
    fn default() -> Self {
        Self::START
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {} (byte {})",
            self.line, self.column, self.offset
        )
    }
}

/// Tracks the [`Position`] of the next byte as text goes past. Forward only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineCounter {
    pos: Position,
    after_cr: bool,
}

impl LineCounter {
    pub(crate) const fn new() -> Self {
        Self {
            pos: Position::START,
            after_cr: false,
        }
    }

    pub(crate) const fn position(&self) -> Position {
        self.pos
    }

    /// Moves past `s`, which must start on a character boundary.
    pub(crate) fn advance(&mut self, s: &str) {
        let mut line = self.pos.line;
        let mut column = self.pos.column;
        let mut after_cr = self.after_cr;
        for &b in s.as_bytes() {
            match b {
                b'\n' => {
                    if !after_cr {
                        line += 1;
                    }
                    column = 1;
                    after_cr = false;
                }
                b'\r' => {
                    line += 1;
                    column = 1;
                    after_cr = true;
                }
                _ => {
                    after_cr = false;
                    // Count the first byte of each UTF-8 sequence.
                    if b & 0xC0 != 0x80 {
                        column += 1;
                    }
                }
            }
        }
        self.pos.offset += s.len() as u64;
        self.pos.line = line;
        self.pos.column = column;
        self.after_cr = after_cr;
    }
}

/// The parse errors the WHATWG tokenizer can report while consuming a
/// character reference (HTML Living Standard, section 13.2.2 "Parse errors").
///
/// [`ParseErrorKind::code`] returns the spec's error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseErrorKind {
    /// `absence-of-digits-in-numeric-character-reference`: `&#` or `&#x` not
    /// followed by a digit. The text is kept as written.
    AbsenceOfDigits,
    /// `character-reference-outside-unicode-range`: a numeric reference above
    /// U+10FFFF. Decodes to U+FFFD.
    OutsideUnicodeRange,
    /// `control-character-reference`: a numeric reference to U+000D or to a
    /// control that is not ASCII whitespace. C1 values 0x80-0x9F are remapped
    /// through the Windows-1252 table of section 13.2.5.84.
    ControlCharacterReference,
    /// `missing-semicolon-after-character-reference`: a reference without its
    /// terminating `;`. It is still decoded.
    MissingSemicolon,
    /// `noncharacter-character-reference`: a numeric reference to a Unicode
    /// noncharacter. It is still decoded.
    NoncharacterCharacterReference,
    /// `null-character-reference`: `&#0;`. Decodes to U+FFFD.
    NullCharacterReference,
    /// `surrogate-character-reference`: a numeric reference to a surrogate.
    /// Decodes to U+FFFD.
    SurrogateCharacterReference,
    /// `unknown-named-character-reference`: `&name;` where `name` is not in
    /// the table. The text is kept as written.
    UnknownNamedCharacterReference,
}

impl ParseErrorKind {
    /// The error code as written in the HTML Living Standard.
    ///
    /// ```
    /// use utilify_html_entities::ParseErrorKind;
    /// assert_eq!(ParseErrorKind::MissingSemicolon.code(),
    ///            "missing-semicolon-after-character-reference");
    /// ```
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::AbsenceOfDigits => "absence-of-digits-in-numeric-character-reference",
            Self::OutsideUnicodeRange => "character-reference-outside-unicode-range",
            Self::ControlCharacterReference => "control-character-reference",
            Self::MissingSemicolon => "missing-semicolon-after-character-reference",
            Self::NoncharacterCharacterReference => "noncharacter-character-reference",
            Self::NullCharacterReference => "null-character-reference",
            Self::SurrogateCharacterReference => "surrogate-character-reference",
            Self::UnknownNamedCharacterReference => "unknown-named-character-reference",
        }
    }

    /// Looks a kind up by its spec error code.
    ///
    /// ```
    /// use utilify_html_entities::ParseErrorKind;
    /// assert_eq!(ParseErrorKind::from_code("null-character-reference"),
    ///            Some(ParseErrorKind::NullCharacterReference));
    /// assert_eq!(ParseErrorKind::from_code("eof-in-tag"), None);
    /// ```
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|k| k.code() == code)
    }

    const ALL: [Self; 8] = [
        Self::AbsenceOfDigits,
        Self::OutsideUnicodeRange,
        Self::ControlCharacterReference,
        Self::MissingSemicolon,
        Self::NoncharacterCharacterReference,
        Self::NullCharacterReference,
        Self::SurrogateCharacterReference,
        Self::UnknownNamedCharacterReference,
    ];
}

impl fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl core::str::FromStr for ParseErrorKind {
    type Err = UnknownErrorCode;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_code(s).ok_or(UnknownErrorCode)
    }
}

/// [`ParseErrorKind::from_str`](core::str::FromStr::from_str) was given a
/// string that is not one of the character reference error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UnknownErrorCode;

impl fmt::Display for UnknownErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a character reference parse error code")
    }
}

impl core::error::Error for UnknownErrorCode {}

/// A parse error and the position of the `&` that starts the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParseError {
    kind: ParseErrorKind,
    position: Position,
}

impl ParseError {
    pub(crate) const fn new(kind: ParseErrorKind, position: Position) -> Self {
        Self { kind, position }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ParseErrorKind {
        self.kind
    }

    /// Where the reference's `&` is.
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }

    /// Byte offset of the reference's `&`; same as `position().offset`.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.position.offset
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}", self.kind, self.position)
    }
}

impl core::error::Error for ParseError {}

/// What kind of [`Error`] occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A character reference parse error, with
    /// [`ErrorMode::Strict`](crate::ErrorMode::Strict).
    Parse(ParseErrorKind),
    /// The input bytes are not UTF-8 (or end inside a UTF-8 sequence).
    InvalidUtf8,
    /// The [`core::fmt::Write`] the output goes to returned an error.
    Fmt,
}

/// The error type of this crate's decoders, and of the encoders that take
/// bytes.
///
/// ```
/// use utilify_html_entities::{decode, ErrorKind, ParseErrorKind};
/// let e = decode("ok\n&copy 2024").unwrap_err();
/// assert_eq!(e.kind(), ErrorKind::Parse(ParseErrorKind::MissingSemicolon));
/// let p = e.position().unwrap();
/// assert_eq!((p.offset, p.line, p.column), (3, 2, 1));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Error {
    repr: Repr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Repr {
    Parse(ParseError),
    InvalidUtf8(Position),
    Fmt,
}

impl Error {
    pub(crate) const fn invalid_utf8(position: Position) -> Self {
        Self {
            repr: Repr::InvalidUtf8(position),
        }
    }

    pub(crate) const fn fmt() -> Self {
        Self { repr: Repr::Fmt }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        match self.repr {
            Repr::Parse(e) => ErrorKind::Parse(e.kind),
            Repr::InvalidUtf8(_) => ErrorKind::InvalidUtf8,
            Repr::Fmt => ErrorKind::Fmt,
        }
    }

    /// Where it went wrong: the `&` of the reference for parse errors, the
    /// first byte of the bad sequence for UTF-8 errors. `None` for
    /// [`ErrorKind::Fmt`].
    #[must_use]
    pub const fn position(&self) -> Option<Position> {
        match self.repr {
            Repr::Parse(e) => Some(e.position),
            Repr::InvalidUtf8(p) => Some(p),
            Repr::Fmt => None,
        }
    }

    /// The parse error, if this is one.
    #[must_use]
    pub const fn parse_error(&self) -> Option<ParseError> {
        match self.repr {
            Repr::Parse(e) => Some(e),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.repr {
            Repr::Parse(e) => write!(f, "character reference parse error: {e}"),
            Repr::InvalidUtf8(p) => write!(f, "invalid UTF-8 at {p}"),
            Repr::Fmt => f.write_str("the output writer returned an error"),
        }
    }
}

/// `source()` is the [`ParseError`] for parse errors.
impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match &self.repr {
            Repr::Parse(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ParseError> for Error {
    fn from(e: ParseError) -> Self {
        Self {
            repr: Repr::Parse(e),
        }
    }
}

impl From<fmt::Error> for Error {
    fn from(_: fmt::Error) -> Self {
        Self::fmt()
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// [`std::io::ErrorKind::InvalidData`] for parse and UTF-8 errors,
    /// [`std::io::ErrorKind::Other`] for [`ErrorKind::Fmt`], with the
    /// [`Error`] as the inner error.
    fn from(e: Error) -> Self {
        let kind = match e.kind() {
            ErrorKind::Fmt => std::io::ErrorKind::Other,
            _ => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, e)
    }
}

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;
