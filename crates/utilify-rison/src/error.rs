//! The crate's error type.

use alloc::boxed::Box;
use core::fmt;

/// What the decoder was looking for when it met an unexpected character or
/// the end of the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Expected {
    /// A value: id, string, number, object, array or `!t` / `!f` / `!n`.
    Value,
    /// An object key: an id or a quoted string.
    Key,
    /// The `:` between a key and its value.
    Colon,
    /// `,` or the `)` that closes the object.
    CommaOrObjectEnd,
    /// `,` or the `)` that closes the array.
    CommaOrArrayEnd,
    /// The character after `!`: `t`, `f`, `n` or `(`.
    Literal,
}

impl Expected {
    fn describe(self) -> &'static str {
        match self {
            Expected::Value => "a value",
            Expected::Key => "an object key (id or quoted string)",
            Expected::Colon => "':'",
            Expected::CommaOrObjectEnd => "',' or ')' (end of object)",
            Expected::CommaOrArrayEnd => "',' or ')' (end of array)",
            Expected::Literal => "'t', 'f', 'n' or '(' after '!'",
        }
    }
}

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.describe())
    }
}

/// The kind of an [`Error`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The input ended where more was required.
    UnexpectedEnd {
        /// What was expected there.
        expected: Expected,
    },
    /// A character that cannot appear at this point (grammar, "Differences
    /// from JSON syntax": no whitespace outside strings).
    UnexpectedChar {
        /// The character.
        found: char,
        /// What was expected there.
        expected: Expected,
    },
    /// `!` followed by something other than `t`, `f`, `n` or `(`, outside a
    /// string.
    UnknownLiteral {
        /// The character after `!`.
        found: char,
    },
    /// Inside a quoted string, `!` followed by something other than `!` or
    /// `'`.
    InvalidEscape {
        /// The character after `!`.
        found: char,
    },
    /// A quoted string without its closing `'` (the position is the opening
    /// quote).
    UnterminatedString,
    /// Text starting like a number (`-` or a digit) that does not match the
    /// grammar's `number` production.
    InvalidNumber,
    /// A number whose magnitude is too large for an `f64`, or (serde) an
    /// integer that does not fit the requested type.
    NumberOutOfRange,
    /// Characters after a complete value.
    TrailingCharacters,
    /// More nested objects and arrays than the configured limit.
    DepthLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// A reader produced more bytes than
    /// [`DecodeOptions::max_input_len`](crate::DecodeOptions::max_input_len).
    InputTooLarge {
        /// The limit in bytes.
        limit: usize,
    },
    /// The input bytes are not UTF-8 (the position is the first bad byte).
    InvalidUtf8,
    /// A `%` not followed by two hexadecimal digits, or percent-decoded
    /// bytes that are not UTF-8 ([`uri_decode`](crate::uri_decode)).
    InvalidPercentEncoding,
    /// O-Rison encoding was asked for a value that is not an object.
    NotAnObject,
    /// A-Rison encoding was asked for a value that is not an array.
    NotAnArray,
    /// `NaN` or `±Infinity`, which Rison cannot express.
    NonFiniteNumber,
    /// A map key that cannot be written as a Rison key (serde): keys must
    /// be strings, chars, integers or finite floats.
    KeyMustBeString,
    /// A string with an unpaired UTF-16 surrogate, which a Rust `String`
    /// cannot hold (conversion from `utilify_js_json::Value`).
    LoneSurrogate {
        /// The surrogate code unit.
        code_unit: u16,
    },
    /// The `core::fmt::Write` sink returned an error.
    Fmt,
    /// An I/O error (the `std::io::Error` is the error's `source()`).
    #[cfg(feature = "std")]
    Io(std::io::ErrorKind),
    /// A message from a `Serialize` / `Deserialize` implementation, or a
    /// type mismatch reported through serde.
    Message(Box<str>),
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::UnexpectedEnd { expected } => {
                write!(f, "unexpected end of input: expected {expected}")
            }
            ErrorKind::UnexpectedChar { found, expected } => {
                write!(f, "unexpected {found:?}: expected {expected}")
            }
            ErrorKind::UnknownLiteral { found } => write!(f, "unknown literal \"!{found}\""),
            ErrorKind::InvalidEscape { found } => write!(
                f,
                "invalid string escape \"!{found}\" (only \"!!\" and \"!'\" are allowed)"
            ),
            ErrorKind::UnterminatedString => f.write_str("unterminated string"),
            ErrorKind::InvalidNumber => f.write_str("invalid number"),
            ErrorKind::NumberOutOfRange => f.write_str("number out of range"),
            ErrorKind::TrailingCharacters => f.write_str("unexpected characters after the value"),
            ErrorKind::DepthLimitExceeded { limit } => {
                write!(f, "nesting deeper than {limit} levels")
            }
            ErrorKind::InputTooLarge { limit } => {
                write!(f, "input longer than the {limit}-byte limit")
            }
            ErrorKind::InvalidUtf8 => f.write_str("input is not valid UTF-8"),
            ErrorKind::InvalidPercentEncoding => f.write_str("invalid percent-encoding"),
            ErrorKind::NotAnObject => f.write_str("O-Rison can only encode an object"),
            ErrorKind::NotAnArray => f.write_str("A-Rison can only encode an array"),
            ErrorKind::NonFiniteNumber => f.write_str("Rison cannot represent NaN or Infinity"),
            ErrorKind::KeyMustBeString => {
                f.write_str("object keys must be strings, chars, integers or floats")
            }
            ErrorKind::LoneSurrogate { code_unit } => {
                write!(f, "unpaired surrogate U+{code_unit:04X} in a string")
            }
            ErrorKind::Fmt => f.write_str("the output formatter failed"),
            #[cfg(feature = "std")]
            ErrorKind::Io(kind) => write!(f, "I/O error: {kind}"),
            ErrorKind::Message(m) => f.write_str(m),
        }
    }
}

/// Where in the input an error was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Position {
    /// Byte offset into the input. For O-Rison and A-Rison the offset is
    /// into the text as given, without the implied brackets.
    pub offset: usize,
    /// 1-based line (lines end at `\n`; Rison only has line breaks inside
    /// quoted strings).
    pub line: usize,
    /// 1-based column, in characters.
    pub column: usize,
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {} column {} (byte {})",
            self.line, self.column, self.offset
        )
    }
}

/// An encoding or decoding error: an [`ErrorKind`] and, for decoding, the
/// [`Position`] where it was found.
///
/// ```
/// use utilify_rison::{decode, ErrorKind, Expected};
///
/// let e = decode("(a:1 )").unwrap_err();
/// assert_eq!(
///     e.kind(),
///     &ErrorKind::UnexpectedChar { found: ' ', expected: Expected::CommaOrObjectEnd }
/// );
/// assert_eq!(e.offset(), Some(4));
/// assert_eq!(e.to_string(), "unexpected ' ': expected ',' or ')' (end of object) at line 1 column 5 (byte 4)");
/// ```
#[derive(Clone)]
pub struct Error {
    kind: ErrorKind,
    position: Option<Position>,
    #[cfg(feature = "std")]
    io: Option<std::sync::Arc<std::io::Error>>,
}

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

impl Error {
    pub(crate) fn new(kind: ErrorKind) -> Self {
        Error {
            kind,
            position: None,
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// An error at a byte offset; line and column are filled in by
    /// [`Error::locate`] at the API boundary.
    pub(crate) fn at(kind: ErrorKind, offset: usize) -> Self {
        let mut e = Error::new(kind);
        e.position = Some(Position {
            offset,
            line: 0,
            column: 0,
        });
        e
    }

    #[cfg(feature = "serde")]
    pub(crate) fn message(msg: impl fmt::Display) -> Self {
        use alloc::string::ToString;
        Error::new(ErrorKind::Message(msg.to_string().into_boxed_str()))
    }

    /// Gives a position-less error the offset `offset`.
    #[cfg(feature = "serde")]
    pub(crate) fn or_at(mut self, offset: usize) -> Self {
        if self.position.is_none() && self.is_input_error() {
            self.position = Some(Position {
                offset,
                line: 0,
                column: 0,
            });
        }
        self
    }

    #[cfg(feature = "serde")]
    fn is_input_error(&self) -> bool {
        !matches!(
            self.kind,
            ErrorKind::InputTooLarge { .. } | ErrorKind::InvalidUtf8
        ) && !self.is_io()
    }

    #[cfg(feature = "serde")]
    fn is_io(&self) -> bool {
        #[cfg(feature = "std")]
        {
            self.io.is_some()
        }
        #[cfg(not(feature = "std"))]
        {
            false
        }
    }

    /// Fills in line and column from the input text.
    pub(crate) fn locate(mut self, text: &str) -> Self {
        if let Some(p) = &mut self.position {
            if p.line == 0 {
                let offset = p.offset.min(text.len());
                let before = text.as_bytes().get(..offset).unwrap_or_default();
                let line_start = before
                    .iter()
                    .rposition(|&b| b == b'\n')
                    .map_or(0, |i| i + 1);
                p.line = 1 + before.iter().filter(|&&b| b == b'\n').count();
                // Count characters (UTF-8 lead bytes) since the line start.
                p.column = 1 + before[line_start..]
                    .iter()
                    .filter(|&&b| (b & 0xC0) != 0x80)
                    .count();
            }
        }
        self
    }

    #[cfg(feature = "std")]
    pub(crate) fn io(e: std::io::Error) -> Self {
        let mut err = Error::new(ErrorKind::Io(e.kind()));
        err.io = Some(std::sync::Arc::new(e));
        err
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    /// Where in the input the error was found (decoding errors only).
    #[must_use]
    pub fn position(&self) -> Option<Position> {
        self.position
    }

    /// The byte offset in the input where the error was found (decoding
    /// errors only).
    #[must_use]
    pub fn offset(&self) -> Option<usize> {
        self.position.map(|p| p.offset)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.kind);
        if let Some(p) = &self.position {
            d.field("position", p);
        }
        d.finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            return write!(f, "I/O error: {io}");
        }
        match &self.position {
            Some(p) => write!(f, "{} at {p}", self.kind),
            None => fmt::Display::fmt(&self.kind, f),
        }
    }
}

impl PartialEq for Error {
    /// Compares kind and position (a wrapped I/O error compares by its
    /// `std::io::ErrorKind`).
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.position == other.position
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            let e: &std::io::Error = io;
            return Some(e);
        }
        None
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Error::new(kind)
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::io(e)
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// I/O errors are unwrapped; other errors become
    /// [`std::io::ErrorKind::InvalidData`].
    fn from(mut e: Error) -> Self {
        if let Some(io) = e.io.take() {
            return match std::sync::Arc::try_unwrap(io) {
                Ok(inner) => inner,
                Err(shared) => {
                    let kind = shared.kind();
                    e.io = Some(shared);
                    std::io::Error::new(kind, e)
                }
            };
        }
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::message(msg)
    }
}

#[cfg(feature = "serde")]
impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::message(msg)
    }
}
