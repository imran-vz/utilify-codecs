//! The crate's error type.

use core::fmt;

/// A specialised [`Result`](core::result::Result) whose error defaults to
/// this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// What went wrong; see [`Error::kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The encoded text contains a character that is not one of the 62
    /// alphabet symbols (and [`InvalidSymbols::Reject`](crate::InvalidSymbols)
    /// is in effect). The position is the character's byte offset.
    InvalidSymbol(char),
    /// The encoded input is not valid UTF-8 (RFC 3629, section 3). The
    /// position is the byte offset of the first malformed sequence.
    InvalidUtf8,
    /// The input is longer than [`Options::max_input_len`](crate::Options::max_input_len).
    /// The position is the limit: the offset of the first byte past it.
    InputTooLong {
        /// The limit in effect, in bytes.
        limit: usize,
    },
    /// A limited encoder (`encode_to_slice`, the reader / writer helpers)
    /// would produce text longer than
    /// [`Options::max_input_len`](crate::Options::max_input_len), which the
    /// decoder with the same options would refuse.
    OutputTooLong {
        /// The limit in effect, in bytes of text.
        limit: usize,
    },
    /// The number of digits is not allowed: with
    /// [`LeadingZeros::FixedWidth`](crate::LeadingZeros::FixedWidth) it is
    /// not the width of any byte length (or of the integer type); for the
    /// integer decoders it is zero.
    InvalidLength {
        /// Number of alphabet symbols found.
        len: usize,
    },
    /// The value does not fit: it exceeds the integer type, or with
    /// [`LeadingZeros::FixedWidth`](crate::LeadingZeros::FixedWidth) it is
    /// at least `256^n` for the byte length `n` its width stands for.
    Overflow,
    /// The output buffer of a `_to_slice` function is too small.
    BufferTooSmall {
        /// Bytes the output needs.
        needed: usize,
    },
    /// The alphabet does not have exactly 62 symbols.
    AlphabetLength {
        /// Number of characters (Unicode scalar values) found.
        len: usize,
    },
    /// A symbol occurs twice in the alphabet. The position is the byte
    /// offset of the second occurrence in the alphabet string.
    DuplicateSymbol(char),
}

/// Everything that can go wrong when building an [`Alphabet`](crate::Alphabet),
/// decoding text or writing into a fixed buffer.
///
/// [`kind`](Error::kind) says what happened; [`position`](Error::position)
/// says where, as a byte offset into the string being read (the alphabet
/// string for alphabet errors, the encoded input for decoding errors).
///
/// ```
/// use utilify_base62::ErrorKind;
///
/// let e = utilify_base62::decode_u64("ab!c").unwrap_err();
/// assert_eq!(e.kind(), ErrorKind::InvalidSymbol('!'));
/// assert_eq!(e.position(), Some(2));
/// assert_eq!(e.to_string(), "invalid Base62 symbol '!' at byte 2");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    position: Option<usize>,
}

impl Error {
    pub(crate) const fn new(kind: ErrorKind, position: Option<usize>) -> Error {
        Error { kind, position }
    }

    pub(crate) const fn at(kind: ErrorKind, position: usize) -> Error {
        Error::new(kind, Some(position))
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The byte offset the error refers to, if there is one.
    ///
    /// Present for [`ErrorKind::InvalidSymbol`], [`ErrorKind::InvalidUtf8`],
    /// [`ErrorKind::InputTooLong`] and [`ErrorKind::DuplicateSymbol`].
    #[must_use]
    pub const fn position(&self) -> Option<usize> {
        self.position
    }
}

impl From<Error> for ErrorKind {
    fn from(e: Error) -> ErrorKind {
        e.kind
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::InvalidSymbol(symbol) => write!(f, "invalid Base62 symbol {symbol:?}"),
            ErrorKind::InvalidUtf8 => f.write_str("invalid UTF-8"),
            ErrorKind::InputTooLong { limit } => {
                write!(f, "input longer than the limit of {limit} bytes")
            }
            ErrorKind::OutputTooLong { limit } => {
                write!(f, "encoded text longer than the limit of {limit} bytes")
            }
            ErrorKind::InvalidLength { len } => write!(f, "invalid number of digits ({len})"),
            ErrorKind::Overflow => f.write_str("value out of range"),
            ErrorKind::BufferTooSmall { needed } => {
                write!(f, "output buffer too small ({needed} bytes needed)")
            }
            ErrorKind::AlphabetLength { len } => {
                write!(f, "alphabet has {len} symbols, expected 62")
            }
            ErrorKind::DuplicateSymbol(symbol) => write!(f, "alphabet repeats symbol {symbol:?}"),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.kind, f)?;
        match self.position {
            Some(position) => write!(f, " at byte {position}"),
            None => Ok(()),
        }
    }
}

impl core::error::Error for Error {}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// Wraps the error as [`std::io::ErrorKind::InvalidData`]. The original
    /// is the `io::Error`'s inner error: recover it with
    /// `get_ref().and_then(|e| e.downcast_ref::<Error>())` or
    /// `into_inner()`. (`io::Error::source()` forwards to the inner error's
    /// own source, which is `None`.)
    fn from(e: Error) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    }
}
