//! The crate's error type.

use core::fmt;

/// The result type of this crate.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Why encoding, decoding, or building an [`Alphabet`](crate::Alphabet) or
/// [`Options`](crate::Options) failed.
///
/// Byte offsets are not part of the kind; see [`Error::position`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A byte that is not an alphabet symbol, an enabled shorthand, white
    /// space (when ignored) or part of a delimiter.
    InvalidByte {
        /// The offending byte.
        byte: u8,
    },
    /// A group shorthand (`z`, `y`, ...) inside a group of five symbols.
    /// PLRM 3rd ed. §3.13.3: `z` is valid only between groups.
    MisplacedShorthand {
        /// The shorthand byte.
        byte: u8,
    },
    /// A group whose value exceeds 2^32 - 1 (or 2^128 - 1 for an RFC 1924
    /// address): an "impossible combination" in PLRM terms. The position is
    /// that of the group's first symbol.
    Overflow,
    /// The final group has a single symbol, which cannot encode any byte
    /// (PLRM 3rd ed. §3.13.3). The position is that of the symbol.
    TruncatedGroup,
    /// The input does not end on a group boundary and partial groups are
    /// disabled (strict Z85, ZMQ RFC 32: "The string frame SHALL have a
    /// length that is divisible by 5"). The position is that of the
    /// incomplete group's first symbol.
    IncompleteGroup,
    /// The data to encode is not a multiple of 4 bytes and partial groups
    /// are disabled (strict Z85, ZMQ RFC 32: "The binary frame SHALL have a
    /// length that is divisible by 4").
    InvalidInputLength {
        /// The input length (a `u64` so that streams longer than
        /// `usize::MAX` are reported exactly).
        len: u64,
    },
    /// Delimiters are required but the input does not start with `<~`
    /// (PLRM 3rd ed. §3.2.2).
    MissingStartDelimiter,
    /// The input started with `<~` (or delimiters are required) but has no
    /// `~>` end-of-data marker. The position is the end of the input.
    MissingEndDelimiter,
    /// A `~` that is not followed by `>`. The position is that of the `~`.
    InvalidEndDelimiter,
    /// Something other than white space after the `~>` marker.
    TrailingData,
    /// An RFC 1924 address must be exactly 20 symbols (RFC 1924 §4).
    InvalidAddressLength {
        /// The input length.
        len: usize,
    },
    /// The output slice passed to a `_to_slice` function is too small.
    OutputTooSmall,
    /// An alphabet must have exactly 85 symbols.
    AlphabetLength {
        /// The number of symbols supplied.
        len: usize,
    },
    /// An alphabet symbol appears more than once.
    DuplicateSymbol {
        /// The repeated symbol.
        byte: u8,
    },
    /// Alphabet symbols and shorthands must be ASCII.
    NonAscii {
        /// The non-ASCII byte.
        byte: u8,
    },
    /// A shorthand character is also an alphabet symbol.
    ShorthandInAlphabet {
        /// The shorthand.
        byte: u8,
    },
    /// A shorthand character is unusable with these options (white space
    /// that the decoder ignores, `<` or `~` while delimiters are enabled, or
    /// both shorthands the same).
    InvalidShorthand {
        /// The shorthand.
        byte: u8,
    },
    /// Delimiters are enabled but the alphabet contains `~`, so the
    /// end-of-data marker would be ambiguous.
    DelimiterInAlphabet,
    /// The alphabet contains a white-space byte while white space is
    /// ignored, so that byte could not be told apart from layout.
    WhitespaceInAlphabet {
        /// The white-space byte.
        byte: u8,
    },
    /// Line breaking is enabled but the decoder does not ignore white
    /// space, so it could not read the encoder's output.
    LineWidthWithoutWhitespace,
    /// [`UnicodeOptions`](crate::UnicodeOptions) decoding: a character that
    /// is not an alphabet symbol, the zero-group shorthand or ignored white
    /// space.
    InvalidChar {
        /// The offending character.
        ch: char,
    },
    /// [`UnicodeOptions`](crate::UnicodeOptions) decoding: the zero-group
    /// shorthand inside a group of five symbols (PLRM 3rd ed. §3.13.3: valid
    /// only between groups).
    MisplacedShorthandChar {
        /// The shorthand character.
        ch: char,
    },
    /// A [`UnicodeAlphabet`](crate::UnicodeAlphabet) symbol appears more
    /// than once.
    DuplicateChar {
        /// The repeated symbol.
        ch: char,
    },
    /// The [`UnicodeOptions`](crate::UnicodeOptions) zero-group shorthand is
    /// also an alphabet symbol.
    ShorthandCharInAlphabet {
        /// The shorthand.
        ch: char,
    },
}

impl ErrorKind {
    /// Whether this kind describes invalid options or an invalid alphabet
    /// (rather than invalid input data).
    #[must_use]
    pub const fn is_config(&self) -> bool {
        matches!(
            self,
            ErrorKind::AlphabetLength { .. }
                | ErrorKind::DuplicateSymbol { .. }
                | ErrorKind::NonAscii { .. }
                | ErrorKind::ShorthandInAlphabet { .. }
                | ErrorKind::InvalidShorthand { .. }
                | ErrorKind::DelimiterInAlphabet
                | ErrorKind::WhitespaceInAlphabet { .. }
                | ErrorKind::LineWidthWithoutWhitespace
                | ErrorKind::DuplicateChar { .. }
                | ErrorKind::ShorthandCharInAlphabet { .. }
        )
    }
}

struct Escaped(u8);

impl fmt::Display for Escaped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in core::ascii::escape_default(self.0) {
            fmt::Write::write_char(f, char::from(c))?;
        }
        Ok(())
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            ErrorKind::InvalidByte { byte } => write!(f, "invalid character '{}'", Escaped(byte)),
            ErrorKind::MisplacedShorthand { byte } => {
                write!(f, "group shorthand '{}' inside a group", Escaped(byte))
            }
            ErrorKind::Overflow => f.write_str("group value out of range"),
            ErrorKind::TruncatedGroup => f.write_str("final group has a single character"),
            ErrorKind::IncompleteGroup => {
                f.write_str("incomplete final group (length must be a multiple of 5)")
            }
            ErrorKind::InvalidInputLength { len } => {
                write!(f, "input length {len} is not a multiple of 4")
            }
            ErrorKind::MissingStartDelimiter => f.write_str("missing '<~' start delimiter"),
            ErrorKind::MissingEndDelimiter => f.write_str("missing '~>' end delimiter"),
            ErrorKind::InvalidEndDelimiter => f.write_str("'~' not followed by '>'"),
            ErrorKind::TrailingData => f.write_str("data after '~>'"),
            ErrorKind::InvalidAddressLength { len } => {
                write!(f, "an RFC 1924 address has 20 characters, got {len}")
            }
            ErrorKind::OutputTooSmall => f.write_str("output buffer too small"),
            ErrorKind::AlphabetLength { len } => {
                write!(f, "an alphabet must have 85 symbols, got {len}")
            }
            ErrorKind::DuplicateSymbol { byte } => {
                write!(
                    f,
                    "alphabet symbol '{}' appears more than once",
                    Escaped(byte)
                )
            }
            ErrorKind::NonAscii { byte } => write!(
                f,
                "alphabet symbols and shorthands must be ASCII, got 0x{byte:02x} \
                 (UnicodeAlphabet accepts any characters)"
            ),
            ErrorKind::ShorthandInAlphabet { byte } => write!(
                f,
                "group shorthand '{}' is also an alphabet symbol",
                Escaped(byte)
            ),
            ErrorKind::InvalidShorthand { byte } => write!(
                f,
                "'{}' cannot be used as a group shorthand with these options",
                Escaped(byte)
            ),
            ErrorKind::DelimiterInAlphabet => {
                f.write_str("delimiters cannot be used with an alphabet containing '~'")
            }
            ErrorKind::WhitespaceInAlphabet { byte } => write!(
                f,
                "alphabet symbol 0x{byte:02x} is white space, which is ignored; \
                 turn off ignore_whitespace to use it"
            ),
            ErrorKind::LineWidthWithoutWhitespace => {
                f.write_str("line breaking requires ignore_whitespace(true)")
            }
            ErrorKind::InvalidChar { ch } => {
                write!(f, "invalid character '{}'", ch.escape_debug())
            }
            ErrorKind::MisplacedShorthandChar { ch } => {
                write!(f, "group shorthand '{}' inside a group", ch.escape_debug())
            }
            ErrorKind::DuplicateChar { ch } => write!(
                f,
                "alphabet symbol '{}' appears more than once",
                ch.escape_debug()
            ),
            ErrorKind::ShorthandCharInAlphabet { ch } => write!(
                f,
                "group shorthand '{}' is also an alphabet symbol",
                ch.escape_debug()
            ),
        }
    }
}

/// An encoding, decoding or configuration error: an [`ErrorKind`] and,
/// for errors in the input, the byte offset where it was found (and, for
/// [`UnicodeOptions`](crate::UnicodeOptions) decoding, the character
/// index; see [`Error::char_index`]).
///
/// Offsets count from the start of the slice, string or stream passed to
/// the decoder, as a `u64` so that offsets in long streams are exact on
/// every target. Decoding is a
/// single pass, so the reported error is the first problem in input order.
///
/// ```
/// use utilify_base85::{ErrorKind, Options};
/// let err = Options::ASCII85.decoded_len("87cUv").unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::InvalidByte { byte: b'v' });
/// assert_eq!(err.position(), Some(4));
/// assert_eq!(err.to_string(), "invalid character 'v' at index 4");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Error {
    kind: ErrorKind,
    position: Option<u64>,
    char_index: Option<u64>,
}

impl Error {
    /// An error of `kind` at byte offset `position`.
    #[must_use]
    pub const fn new(kind: ErrorKind, position: Option<u64>) -> Error {
        Error {
            kind,
            position,
            char_index: None,
        }
    }

    /// The same error with the character index `index` (see
    /// [`char_index`](Self::char_index)).
    #[must_use]
    pub const fn with_char_index(mut self, index: Option<u64>) -> Error {
        self.char_index = index;
        self
    }

    pub(crate) const fn at(kind: ErrorKind, position: u64) -> Error {
        Error::new(kind, Some(position))
    }

    /// An error at byte offset `position`, which is character `index`.
    pub(crate) const fn at_char(kind: ErrorKind, position: u64, index: u64) -> Error {
        Error {
            kind,
            position: Some(position),
            char_index: Some(index),
        }
    }

    pub(crate) const fn bare(kind: ErrorKind) -> Error {
        Error::new(kind, None)
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The byte offset in the input, for errors in the input. For
    /// [`UnicodeOptions`](crate::UnicodeOptions) decoding this is the
    /// offset in the UTF-8 `&str`, always on a character boundary.
    #[must_use]
    pub const fn position(&self) -> Option<u64> {
        self.position
    }

    /// The index of the offending character, counted in Unicode scalar
    /// values (`char`s) from the start of the `&str`, for errors found by
    /// [`UnicodeOptions`](crate::UnicodeOptions) decoding; `None` for every
    /// other error.
    ///
    /// ```
    /// use utilify_base85::{ErrorKind, UnicodeAlphabet, UnicodeOptions};
    /// // U+0100..=U+0154: two UTF-8 bytes per symbol.
    /// let alphabet: UnicodeAlphabet = ('\u{100}'..='\u{154}').collect::<String>().parse()?;
    /// let err = UnicodeOptions::new(alphabet).decode("ĀĀv").unwrap_err();
    /// assert_eq!(err.kind(), ErrorKind::InvalidChar { ch: 'v' });
    /// assert_eq!(err.position(), Some(4)); // byte offset
    /// assert_eq!(err.char_index(), Some(2)); // character index
    /// assert_eq!(err.to_string(), "invalid character 'v' at byte 4 (character 2)");
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    #[must_use]
    pub const fn char_index(&self) -> Option<u64> {
        self.char_index
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Error {
        Error::bare(kind)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.position, self.char_index) {
            (Some(p), Some(c)) => write!(f, "{} at byte {p} (character {c})", self.kind),
            (Some(p), None) => write!(f, "{} at index {p}", self.kind),
            (None, _) => fmt::Display::fmt(&self.kind, f),
        }
    }
}

impl core::error::Error for Error {}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// Wraps the error: [`std::io::ErrorKind::InvalidInput`] for option
    /// errors and data lengths the encoder rejects,
    /// [`std::io::ErrorKind::InvalidData`] for invalid encoded input.
    fn from(err: Error) -> std::io::Error {
        let kind =
            if err.kind.is_config() || matches!(err.kind, ErrorKind::InvalidInputLength { .. }) {
                std::io::ErrorKind::InvalidInput
            } else {
                std::io::ErrorKind::InvalidData
            };
        std::io::Error::new(kind, err)
    }
}

#[cfg(feature = "std")]
impl TryFrom<std::io::Error> for Error {
    type Error = std::io::Error;

    /// Recovers the codec error carried by an I/O error from one of the
    /// stream adapters; other I/O errors are returned unchanged.
    fn try_from(err: std::io::Error) -> Result<Error, std::io::Error> {
        let inner = err
            .get_ref()
            .and_then(|e| e.downcast_ref::<Error>())
            .copied();
        inner.ok_or(err)
    }
}
