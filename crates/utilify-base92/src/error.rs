//! The error type.

use core::fmt;

/// `Result` with [`Error`] as the default error type.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// A decoding error, or an output buffer that is too small.
///
/// [`kind`](Error::kind) says what went wrong and
/// [`position`](Error::position) where: the byte offset in the input
/// (counting every byte, including skipped whitespace). Errors are reported
/// in input order; the length and padding checks of strict decoding run at
/// the end of the input.
///
/// ```
/// use utilify_base92::{decode, ErrorKind};
///
/// let err = decode("Fc_$ aO").unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::InvalidCharacter { byte: b' ' });
/// assert_eq!(err.position(), 4);
/// assert_eq!(err.to_string(), "invalid base92 byte 0x20 at position 4");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Error {
    kind: ErrorKind,
    position: u64,
}

/// What kind of error an [`Error`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A byte that is not in [`ALPHABET`](crate::ALPHABET) (nor an accepted
    /// `~` or skipped whitespace). The position is the byte's.
    InvalidCharacter {
        /// The offending byte.
        byte: u8,
    },
    /// `~` appeared in an input that is not exactly `"~"` (with
    /// [`Options::empty_marker`](crate::Options::empty_marker) on). The
    /// position is the `~`'s.
    MisplacedEmptyMarker,
    /// No byte string encodes to this many characters (strict decoding).
    /// The position is the end of the input.
    InvalidLength {
        /// Input length in alphabet characters (whitespace not counted).
        length: u64,
    },
    /// A character group's value does not fit in the bits it carries: a pair
    /// of 8192 or more, or a final single character of 64 or more. The
    /// position is the group's first character.
    GroupOutOfRange {
        /// The group's value.
        value: u16,
    },
    /// The padding bits of the final group are not zero (strict decoding).
    /// The position is the final group's first character.
    NonZeroPadding,
    /// The output slice of [`encode_to_slice`](crate::encode_to_slice) or
    /// [`decode_to_slice`](crate::decode_to_slice) is too short. The
    /// position is 0.
    OutputTooSmall {
        /// Output bytes needed (`usize::MAX` if the size overflows).
        needed: usize,
    },
}

impl Error {
    pub(crate) const fn new(kind: ErrorKind, position: u64) -> Self {
        Self { kind, position }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Byte offset in the input where it went wrong; see [`ErrorKind`] for
    /// what each kind's position points at.
    #[must_use]
    pub const fn position(&self) -> u64 {
        self.position
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let position = self.position;
        match self.kind {
            ErrorKind::InvalidCharacter { byte } => {
                if byte.is_ascii_graphic() {
                    write!(
                        f,
                        "invalid base92 character '{}' at position {position}",
                        byte as char
                    )
                } else {
                    write!(f, "invalid base92 byte 0x{byte:02x} at position {position}")
                }
            }
            ErrorKind::MisplacedEmptyMarker => write!(
                f,
                "'~' at position {position}: it may only appear alone, as the encoding of empty input"
            ),
            ErrorKind::InvalidLength { length } => write!(
                f,
                "invalid base92 length {length}: no input encodes to that many characters"
            ),
            ErrorKind::GroupOutOfRange { value } => write!(
                f,
                "base92 group at position {position} has out-of-range value {value}"
            ),
            ErrorKind::NonZeroPadding => write!(
                f,
                "base92 group at position {position} has non-zero padding bits"
            ),
            ErrorKind::OutputTooSmall { needed } => {
                write!(f, "output buffer too small: {needed} bytes needed")
            }
        }
    }
}

impl core::error::Error for Error {}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl From<Error> for std::io::Error {
    /// [`std::io::ErrorKind::InvalidData`] (or `InvalidInput` for
    /// [`ErrorKind::OutputTooSmall`]) with the [`Error`] as the inner error.
    fn from(err: Error) -> Self {
        let kind = match err.kind {
            ErrorKind::OutputTooSmall { .. } => std::io::ErrorKind::InvalidInput,
            _ => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, err)
    }
}
