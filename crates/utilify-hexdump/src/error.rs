//! The crate's error type.

use core::fmt;

/// `Result` with the crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Where in the input an error was found.
///
/// `line` counts lines of the input (split at `\n`) from 1; `column` counts
/// Unicode scalar values (characters) within the line from 1; `offset` is
/// the byte offset of that character in the whole input from 0. Errors about
/// a whole line point at its first column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Position {
    /// Line, from 1.
    pub line: usize,
    /// Column in characters, from 1.
    pub column: usize,
    /// Byte offset in the input, from 0.
    pub offset: u64,
}

impl Position {
    /// A position.
    #[must_use]
    pub const fn new(line: usize, column: usize, offset: u64) -> Self {
        Position {
            line,
            column,
            offset,
        }
    }
}

/// What went wrong; see [`Error::kind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A character that should have been a hexadecimal digit was not.
    InvalidHexDigit {
        /// The character found, or `None` at the end of the line or input.
        found: Option<char>,
    },
    /// The line does not have the shape the dump format prescribes (spacing,
    /// separators, character column, padding, letter case).
    UnexpectedChar {
        /// The character the format requires there, or `None` if the line
        /// should have ended.
        expected: Option<char>,
        /// The character found, or `None` if the line ended early.
        found: Option<char>,
    },
    /// A line has no offset where the format requires one, or the offset
    /// does not fit in a `u64`.
    InvalidOffset,
    /// A line's offset is not the number of bytes that precede it.
    OffsetMismatch {
        /// The offset implied by the preceding lines.
        expected: u64,
        /// The offset written on the line.
        found: u64,
    },
    /// A `*` (squeezed repeat) line where none can appear: first line, after
    /// a short line, twice in a row, or in a format without offsets.
    MisplacedSqueeze,
    /// The offset after a `*` line does not continue the repeated line a
    /// whole number (at least one) of times.
    SqueezeMisaligned {
        /// Offset where the repeated lines start.
        from: u64,
        /// The offset written on the line.
        found: u64,
    },
    /// The input ends right after a `*` line, so the repeat count is unknown.
    UnterminatedSqueeze,
    /// A data line follows a line holding fewer bytes than a full line
    /// (only the last line of a dump may be short).
    DataAfterShortLine,
    /// Something follows the final offset line.
    TrailingData,
    /// The final offset line does not equal the length of the data.
    FinalOffsetMismatch {
        /// Offset implied by the data.
        expected: u64,
        /// The offset written on the line.
        found: u64,
    },
    /// The final offset line is required (see
    /// [`ParseOptions::require_final_offset`]) but absent. The position is
    /// the end of the input.
    ///
    #[cfg_attr(
        feature = "alloc",
        doc = "[`ParseOptions::require_final_offset`]: crate::ParseOptions::require_final_offset"
    )]
    #[cfg_attr(
        not(feature = "alloc"),
        doc = "[`ParseOptions::require_final_offset`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.ParseOptions.html#structfield.require_final_offset"
    )]
    MissingFinalOffset,
    /// A data line holds no bytes.
    EmptyLine,
    /// An odd number of hex digits: the last byte is incomplete. The
    /// position is the lone digit.
    IncompleteByte,
    /// A delimiter or prefix is missing or wrong in a hex string.
    ExpectedDelimiter {
        /// What was expected, e.g. `"\",\""` or `"\"0x\""`.
        expected: &'static str,
    },
    /// The decoded output would be longer than
    /// [`ParseOptions::max_len`], or memory for expanding the `*` lines
    /// could not be allocated. The position is the line that crosses the
    /// limit.
    ///
    #[cfg_attr(
        feature = "alloc",
        doc = "[`ParseOptions::max_len`]: crate::ParseOptions::max_len"
    )]
    #[cfg_attr(
        not(feature = "alloc"),
        doc = "[`ParseOptions::max_len`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.ParseOptions.html#structfield.max_len"
    )]
    TooLarge,
    /// A line read from a stream is longer than
    /// [`ParseOptions::max_line_len`].
    ///
    #[cfg_attr(
        feature = "alloc",
        doc = "[`ParseOptions::max_line_len`]: crate::ParseOptions::max_line_len"
    )]
    #[cfg_attr(
        not(feature = "alloc"),
        doc = "[`ParseOptions::max_line_len`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.ParseOptions.html#structfield.max_line_len"
    )]
    LineTooLong,
    /// Input read from a stream is not valid UTF-8. The position is the
    /// first invalid byte.
    InvalidUtf8,
    /// The output slice given to
    /// [`hex::decode_to_slice`](crate::hex::decode_to_slice) is too short.
    /// The position is the first byte that did not fit.
    BufferTooSmall,
    /// The text is not in any of the dump formats tried by [`detect`].
    ///
    #[cfg_attr(feature = "alloc", doc = "[`detect`]: crate::detect")]
    #[cfg_attr(
        not(feature = "alloc"),
        doc = "[`detect`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/fn.detect.html"
    )]
    UnrecognizedFormat,
    /// The text parses in more than one dump format, with different results.
    AmbiguousFormat,
    /// The [`Layout`] cannot be formatted, because its parser could not
    /// read the output back (see [`Layout::validate`]). No position.
    ///
    #[cfg_attr(feature = "alloc", doc = "[`Layout`]: crate::Layout")]
    #[cfg_attr(
        not(feature = "alloc"),
        doc = "[`Layout`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.Layout.html"
    )]
    #[cfg_attr(
        feature = "alloc",
        doc = "[`Layout::validate`]: crate::Layout::validate"
    )]
    #[cfg_attr(
        not(feature = "alloc"),
        doc = "[`Layout::validate`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.Layout.html#method.validate"
    )]
    InvalidLayout {
        /// Which rule the layout breaks.
        reason: &'static str,
    },
    /// Reading or writing the underlying stream failed; the I/O error is the
    /// [`source`](core::error::Error::source).
    #[cfg(feature = "std")]
    Io(std::io::ErrorKind),
}

/// An error from parsing a hex dump or a hex string, or from the stream
/// under a reader or writer.
///
/// [`kind`](Error::kind) says what went wrong and
/// [`position`](Error::position) where. Two errors are equal when their
/// kinds and positions are (an I/O error compares by its
/// [`io::ErrorKind`]).
///
#[cfg_attr(feature = "std", doc = "[`io::ErrorKind`]: std::io::ErrorKind")]
#[cfg_attr(
    not(feature = "std"),
    doc = "[`io::ErrorKind`]: https://doc.rust-lang.org/std/io/enum.ErrorKind.html"
)]
///
/// ```
/// # #[cfg(feature = "alloc")] {
/// use utilify_hexdump::{ErrorKind, Layout};
/// let err = Layout::xxd().parse("00000000: 4865 6c6g  Hel.\n").unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::InvalidHexDigit { found: Some('g') });
/// assert_eq!((err.line(), err.column(), err.offset()), (Some(1), Some(19), Some(18)));
/// assert_eq!(err.to_string(), "line 1, column 19: expected a hex digit, found 'g'");
/// # }
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    position: Option<Position>,
    #[cfg(feature = "std")]
    io: Option<std::sync::Arc<std::io::Error>>,
}

impl Error {
    /// An error of `kind` at `position`.
    #[must_use]
    pub const fn new(kind: ErrorKind, position: Option<Position>) -> Self {
        Error {
            kind,
            position,
            #[cfg(feature = "std")]
            io: None,
        }
    }

    pub(crate) const fn at(kind: ErrorKind, line: usize, column: usize, offset: u64) -> Self {
        Error::new(kind, Some(Position::new(line, column, offset)))
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Where, if the error has a position.
    #[must_use]
    pub const fn position(&self) -> Option<Position> {
        self.position
    }

    /// The 1-based line of the error, if it has one.
    #[must_use]
    pub fn line(&self) -> Option<usize> {
        self.position.map(|p| p.line)
    }

    /// The 1-based column (in characters) of the error, if it has one.
    #[must_use]
    pub fn column(&self) -> Option<usize> {
        self.position.map(|p| p.column)
    }

    /// The byte offset of the error in the input, if it has one.
    #[must_use]
    pub fn offset(&self) -> Option<u64> {
        self.position.map(|p| p.offset)
    }

    #[cfg(feature = "alloc")]
    pub(crate) fn set_position(&mut self, p: Position) {
        self.position = Some(p);
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.position == other.position
    }
}

impl Eq for Error {}

/// Writes `c` quoted, or "end of line".
struct Show(Option<char>);

impl fmt::Display for Show {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(c) => write!(f, "{c:?}"),
            None => f.write_str("end of line"),
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ErrorKind::*;
        match *self {
            InvalidHexDigit { found } => write!(f, "expected a hex digit, found {}", Show(found)),
            UnexpectedChar {
                expected: Some(e),
                found,
            } => write!(f, "expected {}, found {}", Show(Some(e)), Show(found)),
            UnexpectedChar {
                expected: None,
                found,
            } => write!(f, "expected the end of the line, found {}", Show(found)),
            InvalidOffset => f.write_str("missing or out-of-range offset"),
            OffsetMismatch { expected, found } => write!(
                f,
                "offset {found:#x} does not match the data before it ({expected:#x})"
            ),
            MisplacedSqueeze => f.write_str("'*' cannot appear here"),
            SqueezeMisaligned { from, found } => write!(
                f,
                "offset {found:#x} after '*' does not repeat the previous line from {from:#x} a whole number of times"
            ),
            UnterminatedSqueeze => {
                f.write_str("input ends after '*' with no offset to say how far it repeats")
            }
            DataAfterShortLine => {
                f.write_str("data follows a short line; only the last line may be short")
            }
            TrailingData => f.write_str("unexpected text after the end of the dump"),
            FinalOffsetMismatch { expected, found } => write!(
                f,
                "final offset {found:#x} does not match the data length {expected:#x}"
            ),
            MissingFinalOffset => f.write_str("missing final offset line"),
            EmptyLine => f.write_str("line holds no bytes"),
            IncompleteByte => f.write_str("odd number of hex digits"),
            ExpectedDelimiter { expected } => write!(f, "expected {expected}"),
            TooLarge => f.write_str("output would exceed the maximum length"),
            LineTooLong => f.write_str("line exceeds the maximum line length"),
            InvalidUtf8 => f.write_str("invalid UTF-8"),
            BufferTooSmall => f.write_str("output buffer too small"),
            UnrecognizedFormat => f.write_str("not a recognised hex dump format"),
            AmbiguousFormat => f.write_str("hex dump format is ambiguous"),
            InvalidLayout { reason } => write!(f, "invalid layout: {reason}"),
            #[cfg(feature = "std")]
            Io(kind) => write!(f, "I/O error: {kind}"),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(p) = self.position {
            write!(f, "line {}, column {}: ", p.line, p.column)?;
        }
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            return write!(f, "I/O error: {io}");
        }
        fmt::Display::fmt(&self.kind, f)
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            return Some(&**io);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    /// Wraps an I/O error as [`ErrorKind::Io`], or recovers the crate error
    /// a reader or writer wrapped in it.
    fn from(e: std::io::Error) -> Self {
        let wrapped = e.get_ref().and_then(|r| r.downcast_ref::<Error>()).cloned();
        if let Some(inner) = wrapped {
            return inner;
        }
        Error {
            kind: ErrorKind::Io(e.kind()),
            position: None,
            io: Some(std::sync::Arc::new(e)),
        }
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// The I/O error itself for [`ErrorKind::Io`] (when not shared with a
    /// clone), an [`InvalidInput`](std::io::ErrorKind::InvalidInput) error
    /// for [`ErrorKind::InvalidLayout`], otherwise an
    /// [`InvalidData`](std::io::ErrorKind::InvalidData) error, wrapping the
    /// crate error.
    fn from(mut e: Error) -> Self {
        match e.io.take() {
            Some(arc) => match std::sync::Arc::try_unwrap(arc) {
                Ok(io) => io,
                Err(arc) => {
                    let kind = arc.kind();
                    e.io = Some(arc);
                    std::io::Error::new(kind, e)
                }
            },
            None if matches!(e.kind, ErrorKind::InvalidLayout { .. }) => {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, e)
            }
            None => std::io::Error::new(std::io::ErrorKind::InvalidData, e),
        }
    }
}
