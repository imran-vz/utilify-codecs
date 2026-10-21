//! Error types. All are plain data: `Clone + Eq + Send + Sync + 'static`.

use core::fmt;

/// What went wrong while building an [`Alphabet`](crate::Alphabet).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AlphabetErrorKind {
    /// The alphabet does not have exactly 58 symbols (Unicode scalar values).
    WrongLength {
        /// Number of symbols found.
        length: usize,
    },
    /// A symbol occurs more than once.
    DuplicateSymbol {
        /// The repeated symbol.
        symbol: char,
        /// Index of the first occurrence.
        first: usize,
        /// Index of the second occurrence.
        second: usize,
    },
}

/// Why a string was rejected as a Base58 alphabet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AlphabetError {
    kind: AlphabetErrorKind,
}

impl AlphabetError {
    pub(crate) const fn new(kind: AlphabetErrorKind) -> Self {
        Self { kind }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> AlphabetErrorKind {
        self.kind
    }

    /// Symbol index the error refers to: the second occurrence of a
    /// duplicate, or `None` for a wrong length.
    #[must_use]
    pub const fn index(&self) -> Option<usize> {
        match self.kind {
            AlphabetErrorKind::DuplicateSymbol { second, .. } => Some(second),
            AlphabetErrorKind::WrongLength { .. } => None,
        }
    }
}

impl fmt::Display for AlphabetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            AlphabetErrorKind::WrongLength { length } => {
                write!(f, "alphabet must have 58 symbols, found {length}")
            }
            AlphabetErrorKind::DuplicateSymbol {
                symbol,
                first,
                second,
            } => write!(
                f,
                "alphabet symbol {symbol:?} appears at positions {first} and {second}"
            ),
        }
    }
}

impl core::error::Error for AlphabetError {}

/// What went wrong while decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DecodeErrorKind {
    /// A character that is not in the alphabet (draft-msporny-base58-03 §4:
    /// "If a mapping does not exist, return an error code").
    InvalidCharacter {
        /// The offending character.
        character: char,
    },
    /// The input bytes are not valid UTF-8.
    InvalidUtf8,
    /// The input is longer than [`Limits::max_input_len`](crate::Limits::max_input_len).
    InputTooLong {
        /// The limit, in bytes.
        limit: usize,
    },
    /// The output buffer given to a `_to_slice` function is too small; size
    /// it with [`Alphabet::max_decoded_len`](crate::Alphabet::max_decoded_len).
    BufferTooSmall,
    /// Base58Check: the decoded data is shorter than the 4-byte checksum.
    #[cfg(feature = "check")]
    MissingChecksum {
        /// Number of decoded bytes.
        len: usize,
    },
    /// Base58Check: the last four bytes are not the first four bytes of the
    /// double SHA-256 of the rest.
    #[cfg(feature = "check")]
    ChecksumMismatch {
        /// The checksum computed from the payload.
        expected: [u8; 4],
        /// The checksum found in the input.
        found: [u8; 4],
    },
}

/// Why Base58 text could not be decoded.
///
/// [`kind`](Self::kind) says what went wrong; [`index`](Self::index) and
/// [`byte_offset`](Self::byte_offset) say where, counted in characters and
/// in bytes of the input.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DecodeError {
    kind: DecodeErrorKind,
    index: Option<usize>,
    byte_offset: Option<usize>,
}

impl DecodeError {
    pub(crate) const fn at(kind: DecodeErrorKind, index: usize, byte_offset: usize) -> Self {
        Self {
            kind,
            index: Some(index),
            byte_offset: Some(byte_offset),
        }
    }

    pub(crate) const fn unpositioned(kind: DecodeErrorKind) -> Self {
        Self {
            kind,
            index: None,
            byte_offset: None,
        }
    }

    #[cfg(any(feature = "std", feature = "serde"))]
    pub(crate) const fn too_long(limit: usize) -> Self {
        Self {
            kind: DecodeErrorKind::InputTooLong { limit },
            index: None,
            byte_offset: Some(limit),
        }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> DecodeErrorKind {
        self.kind
    }

    /// Position in characters (Unicode scalar values): the invalid character,
    /// or the first invalid UTF-8 sequence. `None` for errors that are not
    /// about one place in the input.
    #[must_use]
    pub const fn index(&self) -> Option<usize> {
        self.index
    }

    /// Position in bytes: the invalid character or UTF-8 sequence, or the
    /// limit for [`DecodeErrorKind::InputTooLong`].
    #[must_use]
    pub const fn byte_offset(&self) -> Option<usize> {
        self.byte_offset
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            DecodeErrorKind::InvalidCharacter { character } => {
                let index = self.index.unwrap_or(0);
                write!(f, "character {character:?} at position {index}")?;
                if let Some(offset) = self.byte_offset.filter(|&o| o != index) {
                    write!(f, " (byte {offset})")?;
                }
                f.write_str(" is not in the alphabet")
            }
            DecodeErrorKind::InvalidUtf8 => {
                write!(f, "invalid UTF-8 at byte {}", self.byte_offset.unwrap_or(0))
            }
            DecodeErrorKind::InputTooLong { limit } => {
                write!(f, "input is longer than the limit of {limit} bytes")
            }
            DecodeErrorKind::BufferTooSmall => f.write_str("output buffer is too small"),
            #[cfg(feature = "check")]
            DecodeErrorKind::MissingChecksum { len } => write!(
                f,
                "decoded {len} bytes, fewer than the 4-byte Base58Check checksum"
            ),
            #[cfg(feature = "check")]
            DecodeErrorKind::ChecksumMismatch { expected, found } => write!(
                f,
                "Base58Check checksum mismatch: expected {}, found {}",
                Hex(&expected),
                Hex(&found)
            ),
        }
    }
}

impl core::error::Error for DecodeError {}

#[cfg(feature = "check")]
struct Hex<'a>(&'a [u8]);

#[cfg(feature = "check")]
impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// What went wrong while encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EncodeErrorKind {
    /// The output buffer given to a `_to_slice` function is too small; size
    /// it with [`Alphabet::max_encoded_len`](crate::Alphabet::max_encoded_len).
    BufferTooSmall,
    /// The input is longer than [`Limits::max_input_len`](crate::Limits::max_input_len).
    InputTooLong {
        /// The limit, in bytes.
        limit: usize,
    },
}

/// Why bytes could not be encoded. Encoding itself never fails; only the
/// caller's buffer or limit can be too small.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EncodeError {
    kind: EncodeErrorKind,
}

impl EncodeError {
    pub(crate) const fn new(kind: EncodeErrorKind) -> Self {
        Self { kind }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> EncodeErrorKind {
        self.kind
    }

    /// The limit for [`EncodeErrorKind::InputTooLong`] (the input byte offset
    /// that could not be read), `None` otherwise.
    #[must_use]
    pub const fn byte_offset(&self) -> Option<usize> {
        match self.kind {
            EncodeErrorKind::InputTooLong { limit } => Some(limit),
            EncodeErrorKind::BufferTooSmall => None,
        }
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            EncodeErrorKind::BufferTooSmall => f.write_str("output buffer is too small"),
            EncodeErrorKind::InputTooLong { limit } => {
                write!(f, "input is longer than the limit of {limit} bytes")
            }
        }
    }
}

impl core::error::Error for EncodeError {}

/// `Result` with [`DecodeError`] as the default error.
pub type Result<T, E = DecodeError> = core::result::Result<T, E>;
