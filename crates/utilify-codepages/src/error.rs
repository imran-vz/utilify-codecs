//! Errors.

use core::fmt;

/// `Result` with this crate's [`Error`] as the default error type.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Errors returned by lookups, encoders and decoders.
///
/// Positions are byte offsets: into the input `&str` for encoding errors and
/// into the input byte slice for decoding errors; for the streaming
/// `Decoder` and `Encoder`, into the whole stream.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// No code page with this number is compiled into this build (it is not
    /// in the supported list, or its cargo feature is disabled).
    UnknownCodePage(u32),
    /// A name or label matches no code page or encoding compiled into this
    /// build (from [`FromStr`](core::str::FromStr)).
    UnknownName,
    /// A character has no mapping in the code page.
    Unencodable {
        /// Code page number.
        code_page: u16,
        /// The character.
        character: char,
        /// Byte offset of the character in the input text.
        position: usize,
    },
    /// The replacement chosen with [`OnError`](crate::OnError) is itself not
    /// encodable in the code page (for [`OnError::CharRef`](crate::OnError),
    /// `character` is the first character of the reference that is not).
    UnencodableReplacement {
        /// Code page number.
        code_page: u16,
        /// The replacement character.
        character: char,
    },
    /// A byte sequence is invalid, truncated or unmapped in the code page.
    Undecodable {
        /// Code page number.
        code_page: u16,
        /// Byte offset of the first byte of the sequence.
        position: usize,
        /// Number of bytes in the rejected sequence (at least 1).
        length: usize,
    },
}

/// The kind of an [`Error`], without its details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// See [`Error::UnknownCodePage`].
    UnknownCodePage,
    /// See [`Error::UnknownName`].
    UnknownName,
    /// See [`Error::Unencodable`].
    Unencodable,
    /// See [`Error::UnencodableReplacement`].
    UnencodableReplacement,
    /// See [`Error::Undecodable`].
    Undecodable,
}

impl Error {
    /// The kind of error.
    ///
    /// ```
    /// use utilify_codepages::{decode, ErrorKind, Options};
    ///
    /// let e = decode(65001, b"\xFF", &Options::STRICT).unwrap_err();
    /// assert_eq!(e.kind(), ErrorKind::Undecodable);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        match self {
            Error::UnknownCodePage(_) => ErrorKind::UnknownCodePage,
            Error::UnknownName => ErrorKind::UnknownName,
            Error::Unencodable { .. } => ErrorKind::Unencodable,
            Error::UnencodableReplacement { .. } => ErrorKind::UnencodableReplacement,
            Error::Undecodable { .. } => ErrorKind::Undecodable,
        }
    }

    /// The byte offset the error refers to, for encoding and decoding
    /// errors.
    ///
    /// ```
    /// use utilify_codepages::{encode, Options};
    ///
    /// let e = encode(20127, "ok é", &Options::STRICT).unwrap_err();
    /// assert_eq!(e.position(), Some(3));
    /// ```
    #[must_use]
    pub const fn position(&self) -> Option<usize> {
        match *self {
            Error::Unencodable { position, .. } | Error::Undecodable { position, .. } => {
                Some(position)
            }
            _ => None,
        }
    }

    /// The code page the error comes from, for encoding and decoding
    /// errors.
    #[must_use]
    pub const fn code_page(&self) -> Option<u16> {
        match *self {
            Error::Unencodable { code_page, .. }
            | Error::UnencodableReplacement { code_page, .. }
            | Error::Undecodable { code_page, .. } => Some(code_page),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnknownCodePage(n) => write!(f, "unknown or disabled code page {n}"),
            Error::UnknownName => f.write_str("unknown code page name or encoding label"),
            Error::Unencodable {
                code_page,
                character,
                position,
            } => write!(
                f,
                "character U+{:04X} at byte {position} cannot be encoded in code page {code_page}",
                u32::from(*character)
            ),
            Error::UnencodableReplacement {
                code_page,
                character,
            } => write!(
                f,
                "replacement character U+{:04X} cannot be encoded in code page {code_page}",
                u32::from(*character)
            ),
            Error::Undecodable {
                code_page,
                position,
                length,
            } => write!(
                f,
                "invalid or unmapped {length}-byte sequence at byte {position} for code page {code_page}"
            ),
        }
    }
}

impl core::error::Error for Error {}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// An [`InvalidData`](std::io::ErrorKind::InvalidData) error that keeps
    /// the [`Error`] as its inner error.
    fn from(e: Error) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    }
}
