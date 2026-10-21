//! Decoding errors.

use core::fmt;

/// `Result` with this crate's [`Error`] as the default error type.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Why Quoted-Printable (or "Q") input was rejected.
///
/// Positions are byte offsets into the input; for the streaming decoders,
/// into the whole stream. [`Error::line_column`] turns one into a line and
/// column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// An `=` not followed by two hexadecimal digits or a line break
    /// (RFC 2045 §6.7 rule 1 and NOTE items 1–2; RFC 2047 §4.2 rule 1 for
    /// "Q"). Quoted-Printable requires uppercase digits; "Q" accepts either
    /// case.
    InvalidEscape {
        /// Offset of the `=`.
        position: usize,
    },
    /// An `=` that is the last character of the input (RFC 2045 §6.7 NOTE
    /// item 3).
    EqualsAtEnd {
        /// Offset of the `=`.
        position: usize,
    },
    /// An octet that may not appear literally (RFC 2045 §6.7 NOTE item 4;
    /// RFC 2047 §4.2 rule 3 for "Q").
    InvalidCharacter {
        /// Offset of the octet.
        position: usize,
        /// The octet.
        byte: u8,
    },
    /// A CR or LF that is not part of a CRLF pair (RFC 2045 §6.7 NOTE item
    /// 4).
    BareLineBreak {
        /// Offset of the CR or LF.
        position: usize,
    },
    /// An encoded line longer than 76 characters, not counting the line
    /// ending or transport padding (RFC 2045 §6.7 rule 5, NOTE item 5).
    LineTooLong {
        /// Offset of the first character of the line.
        position: usize,
        /// Length of the line.
        length: usize,
    },
    /// A resource limit: a run of SPACE and TAB alternates more often than
    /// [`DecodeOptions::max_whitespace_segments`](crate::DecodeOptions::max_whitespace_segments)
    /// allows, so the decoder cannot hold it back to decide whether it is
    /// transport padding (RFC 2045 §6.7 rule 3). Lenient decoding returns
    /// this too.
    WhitespaceLimit {
        /// Offset of the octet that exceeded the limit.
        position: usize,
        /// The limit in effect.
        limit: usize,
    },
}

/// The kind of an [`Error`], without its details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// See [`Error::InvalidEscape`].
    InvalidEscape,
    /// See [`Error::EqualsAtEnd`].
    EqualsAtEnd,
    /// See [`Error::InvalidCharacter`].
    InvalidCharacter,
    /// See [`Error::BareLineBreak`].
    BareLineBreak,
    /// See [`Error::LineTooLong`].
    LineTooLong,
    /// See [`Error::WhitespaceLimit`].
    WhitespaceLimit,
}

impl Error {
    /// The kind of error.
    ///
    /// ```
    /// use utilify_quoted_printable::{decode, ErrorKind};
    ///
    /// assert_eq!(decode(b"=zz").unwrap_err().kind(), ErrorKind::InvalidEscape);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        match self {
            Error::InvalidEscape { .. } => ErrorKind::InvalidEscape,
            Error::EqualsAtEnd { .. } => ErrorKind::EqualsAtEnd,
            Error::InvalidCharacter { .. } => ErrorKind::InvalidCharacter,
            Error::BareLineBreak { .. } => ErrorKind::BareLineBreak,
            Error::LineTooLong { .. } => ErrorKind::LineTooLong,
            Error::WhitespaceLimit { .. } => ErrorKind::WhitespaceLimit,
        }
    }

    /// The byte offset the error refers to.
    #[must_use]
    pub const fn position(&self) -> usize {
        match *self {
            Error::InvalidEscape { position }
            | Error::EqualsAtEnd { position }
            | Error::InvalidCharacter { position, .. }
            | Error::BareLineBreak { position }
            | Error::LineTooLong { position, .. }
            | Error::WhitespaceLimit { position, .. } => position,
        }
    }

    /// The 1-based line and column of [`position`](Self::position) in
    /// `input`, the data that was decoded. Lines are counted by LF octets
    /// and columns in octets. A position past the end of `input` is clamped
    /// to its end.
    ///
    /// ```
    /// let input = b"ok\r\nbad=zz";
    /// let error = utilify_quoted_printable::decode(input).unwrap_err();
    /// assert_eq!(error.line_column(input), (2, 4));
    /// ```
    #[must_use]
    pub fn line_column(&self, input: &[u8]) -> (usize, usize) {
        let position = self.position().min(input.len());
        let before = &input[..position];
        let line = 1 + before.iter().filter(|&&b| b == b'\n').count();
        let line_start = before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |lf| lf + 1);
        (line, position - line_start + 1)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::InvalidEscape { position } => write!(
                f,
                "invalid escape at byte {position}: \"=\" must be followed by two hex digits (uppercase in Quoted-Printable) or a line break"
            ),
            Error::EqualsAtEnd { position } => {
                write!(
                    f,
                    "\"=\" at byte {position} is the last character of the input"
                )
            }
            Error::InvalidCharacter { position, byte } => {
                write!(f, "octet 0x{byte:02X} at byte {position} must be encoded")
            }
            Error::BareLineBreak { position } => {
                write!(f, "CR or LF at byte {position} is not part of a CRLF pair")
            }
            Error::LineTooLong { position, length } => write!(
                f,
                "line starting at byte {position} is {length} characters long (maximum 76)"
            ),
            Error::WhitespaceLimit { position, limit } => write!(
                f,
                "white space at byte {position} alternates between SPACE and TAB more than {limit} times"
            ),
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ErrorKind::InvalidEscape => "invalid escape",
            ErrorKind::EqualsAtEnd => "\"=\" at end of input",
            ErrorKind::InvalidCharacter => "octet must be encoded",
            ErrorKind::BareLineBreak => "bare CR or LF",
            ErrorKind::LineTooLong => "line too long",
            ErrorKind::WhitespaceLimit => "white-space limit exceeded",
        })
    }
}

impl core::error::Error for Error {}

/// Converts to an [`std::io::Error`] of kind
/// [`InvalidData`](std::io::ErrorKind::InvalidData) that keeps this error as
/// its inner error (`io_error.get_ref()` and `downcast_ref::<Error>()`
/// recover it).
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error)
    }
}
