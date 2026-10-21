//! Error types.

use core::fmt;

/// `Result` with [`Error`] as the default error type.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// A Base45 error: what went wrong ([`kind`](Error::kind)) and where
/// ([`position`](Error::position)).
///
/// ```
/// use utilify_base45::{decode, ErrorKind};
///
/// let e = decode("BB8GGW").unwrap_err();
/// assert_eq!(e.kind(), ErrorKind::TripletOutOfRange { value: 65536 });
/// assert_eq!(e.position(), 3);
/// assert_eq!(e.to_string(), "Base45 group at byte 3 has value 65536, more than 65535");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    position: usize,
}

/// The kind of an [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A character that is not in the alphabet (RFC 9285, Section 6: "it
    /// MUST reject the input ... if it contains characters outside the base
    /// alphabet"). `character` is `None` when the input is not valid UTF-8
    /// at the error position.
    InvalidCharacter {
        /// The character, if the input is valid UTF-8 there.
        character: Option<char>,
    },
    /// A three-symbol group whose value exceeds 65535 (RFC 9285, Section 6).
    TripletOutOfRange {
        /// The decoded value, `c + 45 d + 2025 e`.
        value: u32,
    },
    /// A final two-symbol group whose value exceeds 255: it is not the
    /// encoding of one byte (RFC 9285, Section 4).
    PairOutOfRange {
        /// The decoded value, `c + 45 d`.
        value: u32,
    },
    /// A single symbol left over after the groups of three: the number of
    /// symbols is congruent to 1 modulo 3, which no encoding produces
    /// (RFC 9285, Sections 4 and 6).
    DanglingSymbol,
    /// The output slice given to `encode_to_slice` or `decode_to_slice` is
    /// too small. The position is that of the input group that did not fit.
    OutputTooSmall,
}

impl Error {
    pub(crate) const fn new(kind: ErrorKind, position: usize) -> Error {
        Error { kind, position }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Byte offset in the input (for streams: from the start of the stream)
    /// where the error was detected. For a group error it is the offset of
    /// the group's first symbol. Saturates at `usize::MAX` for streams
    /// longer than that.
    #[must_use]
    pub const fn position(&self) -> usize {
        self.position
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let position = self.position;
        match self.kind {
            ErrorKind::InvalidCharacter { character: Some(c) } => {
                write!(f, "invalid Base45 character {c:?} at byte {position}")
            }
            ErrorKind::InvalidCharacter { character: None } => {
                write!(f, "invalid UTF-8 at byte {position}")
            }
            ErrorKind::TripletOutOfRange { value } => write!(
                f,
                "Base45 group at byte {position} has value {value}, more than 65535"
            ),
            ErrorKind::PairOutOfRange { value } => write!(
                f,
                "final Base45 pair at byte {position} has value {value}, more than 255"
            ),
            ErrorKind::DanglingSymbol => write!(
                f,
                "dangling single Base45 symbol at byte {position} (length is 1 mod 3)"
            ),
            ErrorKind::OutputTooSmall => write!(
                f,
                "output buffer too small for the Base45 group at byte {position}"
            ),
        }
    }
}

impl core::error::Error for Error {}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// [`ErrorKind::OutputTooSmall`] becomes
    /// [`std::io::ErrorKind::InvalidInput`]; every other kind (malformed
    /// data) becomes [`std::io::ErrorKind::InvalidData`]. The [`Error`] is
    /// kept as the inner error.
    fn from(e: Error) -> std::io::Error {
        let kind = match e.kind {
            ErrorKind::OutputTooSmall => std::io::ErrorKind::InvalidInput,
            _ => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, e)
    }
}

/// An invalid custom alphabet (from [`Alphabet::new`](crate::Alphabet::new)
/// or [`Alphabet::from_symbols`](crate::Alphabet::from_symbols)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AlphabetError {
    /// The alphabet does not have exactly 45 characters.
    WrongLength {
        /// Number of characters (Unicode scalar values) supplied.
        length: usize,
    },
    /// A character occurs more than once.
    DuplicateSymbol {
        /// The repeated character.
        symbol: char,
        /// Index of its first occurrence.
        first: usize,
        /// Index of the repeat.
        second: usize,
    },
}

impl fmt::Display for AlphabetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            AlphabetError::WrongLength { length } => {
                write!(f, "a Base45 alphabet needs 45 characters, got {length}")
            }
            AlphabetError::DuplicateSymbol {
                symbol,
                first,
                second,
            } => write!(
                f,
                "Base45 alphabet repeats {symbol:?} at indices {first} and {second}"
            ),
        }
    }
}

impl core::error::Error for AlphabetError {}
