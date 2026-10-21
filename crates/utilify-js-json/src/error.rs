//! Parse errors.

use core::fmt;

use crate::prelude::*;
use crate::string::JsString;

/// Where an error was detected.
///
/// All three numbers count *input units*: bytes for UTF-8 input
/// ([`parse`](crate::parse), [`parse_bytes`](crate::parse_bytes)) and UTF-16
/// code units for [`parse_utf16`](crate::parse_utf16). Lines and columns
/// start at 1; a line ends at LF, CR, or CR LF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Position {
    /// Offset from the start of the input (0-based).
    pub offset: usize,
    /// Line number (1-based).
    pub line: usize,
    /// Column number within the line (1-based).
    pub column: usize,
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {} column {} (offset {})",
            self.line, self.column, self.offset
        )
    }
}

/// What kind of syntax error occurred (RFC 8259 grammar, §2–§7).
///
/// The kinds mirror the distinctions `JSON.parse` makes, so a syntax error
/// detected here maps one-to-one onto V8's message (see
/// [`Error::js_message`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SyntaxErrorKind {
    /// The input ended where a value, string escape or literal was expected.
    UnexpectedEnd,
    /// A character that cannot start a value, or a typo inside `true`,
    /// `false` or `null`. Holds the character (U+FFFD for a lone surrogate).
    UnexpectedCharacter(char),
    /// Something other than whitespace follows the top-level value (§2).
    TrailingCharacters,
    /// After an array element: neither `,` nor `]` (§5).
    ExpectedCommaOrBracket,
    /// After an object member value: neither `,` nor `}` (§4).
    ExpectedCommaOrBrace,
    /// After `{`: neither a string nor `}` (§4).
    ExpectedPropertyNameOrBrace,
    /// After `,` in an object: not a string (§4).
    ExpectedPropertyName,
    /// After an object member name: no `:` (§4).
    ExpectedColon,
    /// The input ended inside a string (§7).
    UnterminatedString,
    /// An unescaped control character `U+0000..=U+001F` in a string (§7).
    ControlCharacter,
    /// A backslash followed by something other than `" \ / b f n r t u` (§7).
    InvalidEscape,
    /// `\u` not followed by four hexadecimal digits (§7).
    InvalidUnicodeEscape,
    /// `-` not followed by a digit (§6).
    MissingIntegerDigits,
    /// A digit after a leading `0` (§6: "leading zeros are not allowed").
    LeadingZero,
    /// `.` not followed by a digit (§6).
    MissingFractionDigits,
    /// `e`/`E` (and optional sign) not followed by a digit (§6).
    MissingExponentDigits,
}

impl SyntaxErrorKind {
    fn describe(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyntaxErrorKind::UnexpectedEnd => f.write_str("unexpected end of input"),
            SyntaxErrorKind::UnexpectedCharacter(c) => write!(f, "unexpected character {c:?}"),
            SyntaxErrorKind::TrailingCharacters => {
                f.write_str("unexpected non-whitespace character after the JSON value")
            }
            SyntaxErrorKind::ExpectedCommaOrBracket => {
                f.write_str("expected ',' or ']' after array element")
            }
            SyntaxErrorKind::ExpectedCommaOrBrace => {
                f.write_str("expected ',' or '}' after property value")
            }
            SyntaxErrorKind::ExpectedPropertyNameOrBrace => {
                f.write_str("expected property name or '}'")
            }
            SyntaxErrorKind::ExpectedPropertyName => {
                f.write_str("expected double-quoted property name")
            }
            SyntaxErrorKind::ExpectedColon => f.write_str("expected ':' after property name"),
            SyntaxErrorKind::UnterminatedString => f.write_str("unterminated string"),
            SyntaxErrorKind::ControlCharacter => {
                f.write_str("unescaped control character in string")
            }
            SyntaxErrorKind::InvalidEscape => f.write_str("invalid escape sequence"),
            SyntaxErrorKind::InvalidUnicodeEscape => {
                f.write_str("invalid \\u escape (four hex digits expected)")
            }
            SyntaxErrorKind::MissingIntegerDigits => f.write_str("no digits after minus sign"),
            SyntaxErrorKind::LeadingZero => f.write_str("leading zeros are not allowed in numbers"),
            SyntaxErrorKind::MissingFractionDigits => f.write_str("no digits after decimal point"),
            SyntaxErrorKind::MissingExponentDigits => f.write_str("no digits in exponent"),
        }
    }

    /// V8's wording for errors reported "in JSON at position N".
    pub(crate) fn v8_text(&self) -> &'static str {
        match self {
            SyntaxErrorKind::UnexpectedEnd => "Unexpected end of JSON input",
            SyntaxErrorKind::UnexpectedCharacter(_) => "Unexpected token",
            SyntaxErrorKind::TrailingCharacters => "Unexpected non-whitespace character after JSON",
            SyntaxErrorKind::ExpectedCommaOrBracket => "Expected ',' or ']' after array element",
            SyntaxErrorKind::ExpectedCommaOrBrace => "Expected ',' or '}' after property value",
            SyntaxErrorKind::ExpectedPropertyNameOrBrace => "Expected property name or '}'",
            SyntaxErrorKind::ExpectedPropertyName => "Expected double-quoted property name",
            SyntaxErrorKind::ExpectedColon => "Expected ':' after property name",
            SyntaxErrorKind::UnterminatedString => "Unterminated string",
            SyntaxErrorKind::ControlCharacter => "Bad control character in string literal",
            SyntaxErrorKind::InvalidEscape => "Bad escaped character",
            SyntaxErrorKind::InvalidUnicodeEscape => "Bad Unicode escape",
            SyntaxErrorKind::MissingIntegerDigits => "No number after minus sign",
            SyntaxErrorKind::LeadingZero => "Unexpected number",
            SyntaxErrorKind::MissingFractionDigits => "Unterminated fractional number",
            SyntaxErrorKind::MissingExponentDigits => "Exponent part is missing a number",
        }
    }
}

impl fmt::Display for SyntaxErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(f)
    }
}

/// The category of an [`Error`], as returned by [`Error::kind`].
///
/// A field-less mirror of the [`Error`] variants, convenient for matching
/// without destructuring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// [`Error::Syntax`]: the text does not match the JSON grammar.
    Syntax(SyntaxErrorKind),
    /// [`Error::DepthLimitExceeded`].
    DepthLimitExceeded,
    /// [`Error::NumberOutOfRange`].
    NumberOutOfRange,
    /// [`Error::InvalidUnicode`].
    InvalidUnicode,
    /// [`Error::LoneSurrogateEscape`].
    LoneSurrogateEscape,
}

/// An error from parsing JSON text.
///
/// `Display` gives a message with the position; when parsing with
/// [`ParseOptions::JSON_PARSE`](crate::ParseOptions::JSON_PARSE), syntax
/// errors display V8's `SyntaxError` message instead (also available from
/// [`Error::js_message`]).
///
/// ```
/// use utilify_js_json::{ErrorKind, SyntaxErrorKind, parse};
///
/// let err = parse("[1,]").unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::Syntax(SyntaxErrorKind::UnexpectedCharacter(']')));
/// assert_eq!(err.position().offset, 3);
/// assert_eq!(err.to_string(), "unexpected character ']' at line 1 column 4 (offset 3)");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The text does not match the JSON grammar.
    Syntax {
        /// What went wrong.
        kind: SyntaxErrorKind,
        /// Where.
        position: Position,
        /// The message `JSON.parse` (V8 / Node.js 24) throws for this input,
        /// present when [`ParseOptions::js_messages`](crate::ParseOptions::js_messages) is on.
        /// A JS string: it may quote a lone surrogate from the input.
        js_message: Option<JsString>,
    },
    /// Arrays and objects are nested deeper than
    /// [`ParseOptions::max_depth`](crate::ParseOptions::max_depth).
    DepthLimitExceeded {
        /// The configured limit.
        limit: usize,
        /// The `[` or `{` that exceeded it.
        position: Position,
    },
    /// A number's magnitude is too large for an IEEE 754 double
    /// (RFC 8259 §6 lets implementations limit the range; rejected unless
    /// [`ParseOptions::allow_infinity`](crate::ParseOptions::allow_infinity)).
    NumberOutOfRange {
        /// Start of the number.
        position: Position,
    },
    /// The input is not valid UTF-8 (RFC 8259 §8.1), or UTF-16 input contains
    /// a lone surrogate outside the tolerance of the chosen options.
    InvalidUnicode {
        /// The first invalid byte or code unit.
        position: Position,
    },
    /// A `\uXXXX` escape produced a lone surrogate and
    /// [`ParseOptions::reject_lone_surrogate_escapes`](crate::ParseOptions::reject_lone_surrogate_escapes)
    /// is on (RFC 8259 §8.2).
    LoneSurrogateEscape {
        /// The backslash of the offending escape.
        position: Position,
    },
}

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

impl Error {
    /// What went wrong, without the details.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::Syntax { kind, .. } => ErrorKind::Syntax(*kind),
            Error::DepthLimitExceeded { .. } => ErrorKind::DepthLimitExceeded,
            Error::NumberOutOfRange { .. } => ErrorKind::NumberOutOfRange,
            Error::InvalidUnicode { .. } => ErrorKind::InvalidUnicode,
            Error::LoneSurrogateEscape { .. } => ErrorKind::LoneSurrogateEscape,
        }
    }

    /// Where the error was detected.
    #[must_use]
    pub fn position(&self) -> Position {
        match self {
            Error::Syntax { position, .. }
            | Error::DepthLimitExceeded { position, .. }
            | Error::NumberOutOfRange { position }
            | Error::InvalidUnicode { position }
            | Error::LoneSurrogateEscape { position } => *position,
        }
    }

    /// `true` for [`SyntaxErrorKind::UnexpectedEnd`] and
    /// [`SyntaxErrorKind::UnterminatedString`]: the input ended inside a
    /// literal, number, string or escape, or where a value was required.
    /// (Input that ends after an array element or member reports the
    /// missing `,` / `]` / `}` instead, as `JSON.parse` does.)
    #[must_use]
    pub fn is_eof(&self) -> bool {
        matches!(
            self,
            Error::Syntax {
                kind: SyntaxErrorKind::UnexpectedEnd | SyntaxErrorKind::UnterminatedString,
                ..
            }
        )
    }

    /// The `JSON.parse` message, lossily converted to a Rust string, if this
    /// error was produced with JS messages enabled.
    #[must_use]
    pub fn js_message(&self) -> Option<String> {
        self.js_message_utf16().map(JsString::to_string_lossy)
    }

    /// The `JSON.parse` message as an exact JS string.
    #[must_use]
    pub fn js_message_utf16(&self) -> Option<&JsString> {
        match self {
            Error::Syntax { js_message, .. } => js_message.as_ref(),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax {
                js_message: Some(m),
                ..
            } => write!(f, "{m}"),
            Error::Syntax { kind, position, .. } => write!(f, "{kind} at {position}"),
            Error::DepthLimitExceeded { limit, position } => {
                write!(f, "nesting deeper than {limit} levels at {position}")
            }
            Error::NumberOutOfRange { position } => {
                write!(f, "number out of the range of a double at {position}")
            }
            Error::InvalidUnicode { position } => {
                write!(f, "invalid Unicode in input at {position}")
            }
            Error::LoneSurrogateEscape { position } => {
                write!(f, "\\u escape produces a lone surrogate at {position}")
            }
        }
    }
}

impl core::error::Error for Error {}

/// `UnexpectedEof` for [`Error::is_eof`] errors, `InvalidData`
/// otherwise; the error itself is the payload.
#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    fn from(e: Error) -> std::io::Error {
        let kind = if e.is_eof() {
            std::io::ErrorKind::UnexpectedEof
        } else {
            std::io::ErrorKind::InvalidData
        };
        std::io::Error::new(kind, e)
    }
}
