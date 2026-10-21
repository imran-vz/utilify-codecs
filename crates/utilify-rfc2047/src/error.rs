//! Errors.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// What went wrong (see [`Error::kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The header text is not valid UTF-8 (RFC 6532 allows UTF-8 outside
    /// encoded-words; strict decoding only).
    InvalidUtf8,
    /// Not of the form `=?charset?encoding?encoded-text?=` without white
    /// space (only from [`EncodedWord::parse`](crate::EncodedWord::parse)).
    Malformed,
    /// The `charset` of an encoded-word is empty or not an RFC 2047 §2
    /// `token` (`especials` include `\`, verified erratum 506); when
    /// encoding, the [`CharsetEncoder::name`](crate::CharsetEncoder::name)
    /// is not one.
    InvalidCharsetName,
    /// The RFC 2231 §5 language tag after `*` is empty or malformed.
    InvalidLanguage,
    /// The `encoding` is neither "B" nor "Q" (RFC 2047 §4).
    UnknownEncoding,
    /// The `encoded-text` is empty (RFC 2047 §2 requires at least one
    /// character).
    EmptyEncodedText,
    /// The `encoded-text` is not valid "B" (RFC 2047 §4.1, RFC 2045 §6.8)
    /// or "Q" (RFC 2047 §4.2, §5, errata 504 and 5469) text; the offset is
    /// that of the offending character.
    InvalidEncodedText,
    /// The encoded-word is longer than allowed (RFC 2047 §2: 75
    /// characters).
    WordTooLong {
        /// Its length.
        length: usize,
        /// The limit in force.
        max: usize,
    },
    /// An encoded-word in a phrase is not separated from an adjacent word
    /// or special by linear white space (RFC 2047 §5 (3)).
    NotDelimited,
    /// The charset is not known to the charset backend (RFC 2047 §6.3).
    UnknownCharset,
    /// The decoded octets are not valid in the word's charset (the
    /// [`CharsetError`](crate::CharsetError) is the [`source`](core::error::Error::source)).
    Undecodable,
    /// The octets of a word in a code-switching charset (ISO-2022-JP,
    /// ISO-2022-KR, HZ-GB-2312, UTF-7) do not select ASCII again at the end
    /// of the word (RFC 2047 §3).
    NotEndingInAscii,
    /// A character of the text cannot be written in the chosen charset;
    /// the offset is that of the character.
    Unencodable {
        /// The character.
        character: char,
    },
    /// The charset name and language leave no room for a single character
    /// within the maximum encoded-word length.
    NoRoom,
    /// The header field name is not 1 to 997 RFC 5322 §3.6.8 `ftext`
    /// characters (printable ASCII except `:`).
    InvalidFieldName,
    /// The [`fmt::Write`] sink returned an error.
    Write,
}

/// Why decoding or encoding failed.
///
/// Carries the [`ErrorKind`], the byte offset into the input (for
/// decoding, the header text, pointing at the `=?` of the offending
/// encoded-word unless the kind says otherwise; for encoding, the text
/// being encoded), the line and column of that offset, and the charset
/// name for charset errors.
///
/// ```
/// use utilify_rfc2047::{decode, ErrorKind};
///
/// let err = decode("Re:\r\n =?x-unknown?Q?a?=").unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::UnknownCharset);
/// assert_eq!((err.offset(), err.line(), err.column()), (6, 2, 2));
/// assert_eq!(err.charset(), Some("x-unknown"));
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Error(Box<Inner>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Inner {
    kind: ErrorKind,
    offset: usize,
    line: usize,
    column: usize,
    charset: Option<String>,
    source: Option<crate::CharsetError>,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, offset: usize) -> Self {
        Self(Box::new(Inner {
            kind,
            offset,
            line: 1,
            column: offset + 1,
            charset: None,
            source: None,
        }))
    }

    pub(crate) fn with_charset(mut self, name: &str) -> Self {
        self.0.charset = Some(String::from(name));
        self
    }

    pub(crate) fn with_source(mut self, source: crate::CharsetError) -> Self {
        self.0.source = Some(source);
        self
    }

    /// Moves the offset by `base` (for errors found in a slice of the
    /// input).
    pub(crate) fn shifted(mut self, base: usize) -> Self {
        self.0.offset += base;
        self.0.column = self.0.offset + 1;
        self
    }

    /// Fills in the line and column of the offset in `text`.
    pub(crate) fn located(mut self, text: &[u8]) -> Self {
        let offset = self.0.offset.min(text.len());
        let before = &text[..offset];
        let line_start = before
            .iter()
            .rposition(|&c| c == b'\n')
            .map_or(0, |p| p + 1);
        self.0.line = 1 + before.iter().filter(|&&c| c == b'\n').count();
        self.0.column = offset - line_start + 1;
        self
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    /// The byte offset into the input.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.0.offset
    }

    /// The 1-based line of [`Error::offset`]: lines end at LF (so a folded
    /// field body's continuation lines count).
    #[must_use]
    pub fn line(&self) -> usize {
        self.0.line
    }

    /// The 1-based column of [`Error::offset`] in its line, in bytes.
    #[must_use]
    pub fn column(&self) -> usize {
        self.0.column
    }

    /// The charset name as written, for charset errors
    /// ([`ErrorKind::UnknownCharset`], [`ErrorKind::Undecodable`],
    /// [`ErrorKind::NotEndingInAscii`], [`ErrorKind::Unencodable`]).
    #[must_use]
    pub fn charset(&self) -> Option<&str> {
        self.0.charset.as_deref()
    }

    /// The charset backend's error, if this error wraps one.
    #[must_use]
    pub fn charset_error(&self) -> Option<&crate::CharsetError> {
        self.0.source.as_ref()
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.0.kind)
            .field("offset", &self.0.offset)
            .field("line", &self.0.line)
            .field("column", &self.0.column)
            .field("charset", &self.0.charset)
            .field("source", &self.0.source)
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = self.0.offset;
        let charset = self.0.charset.as_deref().unwrap_or("");
        match self.0.kind {
            ErrorKind::InvalidUtf8 => write!(f, "invalid UTF-8 at byte {at}"),
            ErrorKind::Malformed => write!(f, "not an encoded-word (at byte {at})"),
            ErrorKind::InvalidCharsetName => {
                write!(f, "invalid charset name in encoded-word at byte {at}")
            }
            ErrorKind::InvalidLanguage => {
                write!(f, "invalid language tag in encoded-word at byte {at}")
            }
            ErrorKind::UnknownEncoding => {
                write!(f, "encoding is not B or Q in encoded-word at byte {at}")
            }
            ErrorKind::EmptyEncodedText => {
                write!(f, "empty encoded-text in encoded-word at byte {at}")
            }
            ErrorKind::InvalidEncodedText => {
                write!(f, "invalid encoded-text character at byte {at}")
            }
            ErrorKind::WordTooLong { length, max } => write!(
                f,
                "encoded-word at byte {at} is {length} characters long (limit {max})"
            ),
            ErrorKind::NotDelimited => write!(
                f,
                "encoded-word at byte {at} is not separated from adjacent text"
            ),
            ErrorKind::UnknownCharset => {
                write!(
                    f,
                    "unknown charset {charset:?} in encoded-word at byte {at}"
                )
            }
            ErrorKind::Undecodable => match &self.0.source {
                Some(source) => write!(f, "encoded-word at byte {at} ({charset}): {source}"),
                None => write!(f, "encoded-word at byte {at} is invalid in {charset}"),
            },
            ErrorKind::NotEndingInAscii => write!(
                f,
                "encoded-word at byte {at} ({charset}) does not return to ASCII at its end"
            ),
            ErrorKind::Unencodable { character } => write!(
                f,
                "character U+{:04X} at byte {at} cannot be encoded in {charset}",
                u32::from(character)
            ),
            ErrorKind::NoRoom => write!(
                f,
                "character at byte {at} does not fit in an encoded-word of the maximum length"
            ),
            ErrorKind::InvalidFieldName => write!(f, "invalid header field name"),
            ErrorKind::Write => write!(f, "the output sink failed"),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        self.0
            .source
            .as_ref()
            .map(|e| e as &(dyn core::error::Error + 'static))
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// [`std::io::ErrorKind::InvalidData`] with the [`Error`] inside
    /// (recover it with `get_ref()` and `downcast_ref`).
    fn from(e: Error) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    }
}
