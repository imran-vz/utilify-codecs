//! The crate's error type.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Where an error was found.
///
/// For the readers, `byte` counts bytes of the input from its start,
/// `line` and `column` are 1-based (columns count characters, or bytes
/// that are not valid UTF-8 in a byte read; lines end at LF, CR or CR LF,
/// inside quoted fields too), `record` is the 0-based index of the record
/// (the header, if any, is record 0; comment lines and skipped empty
/// lines are not records) and `field` the 0-based index of the field in
/// it.
///
/// For the writers, `record` and `field` locate the field in what was
/// written, `byte` is the output offset where the field starts, and
/// `line` and `column` are 0 (not tracked).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Position {
    /// Byte offset.
    pub byte: u64,
    /// 1-based line number (0 for writer errors).
    pub line: u64,
    /// 1-based column, in characters (0 for writer errors).
    pub column: u64,
    /// 0-based record index.
    pub record: u64,
    /// 0-based field index within the record.
    pub field: u64,
}

impl Position {
    /// A position with every coordinate given.
    #[must_use]
    pub const fn new(byte: u64, line: u64, column: u64, record: u64, field: u64) -> Position {
        Position {
            byte,
            line,
            column,
            record,
            field,
        }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(
                f,
                "record {} field {} (output byte {})",
                self.record, self.field, self.byte
            )
        } else {
            write!(
                f,
                "line {} column {} (record {}, field {}, byte {})",
                self.line, self.column, self.record, self.field, self.byte
            )
        }
    }
}

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A quote character inside a field that does not start with one
    /// (RFC 4180 §2 rule 5).
    QuoteInUnquotedField,
    /// Something other than a delimiter, a record terminator or the end of
    /// input follows the closing quote of a quoted field (RFC 4180 §2, the
    /// `escaped` rule of the ABNF). A byte that is not valid UTF-8 is
    /// reported as U+FFFD.
    UnexpectedAfterQuote {
        /// The character found.
        found: char,
    },
    /// A quoted field is still open at the end of the input (the position
    /// is the opening quote's).
    UnterminatedQuote,
    /// A CR or LF in an unquoted field that is not part of a record
    /// terminator (with [`Terminator::CrLf`](crate::Terminator::CrLf), a
    /// bare CR or LF; RFC 4180 §2 rules 1 and 6).
    InvalidLineBreak,
    /// A character the reader's options do not allow in field data: a
    /// control character (RFC 4180's ABNF excludes them, see
    /// [`ReadOptions::allow_control_chars`](crate::ReadOptions::allow_control_chars)),
    /// or a non-ASCII character while
    /// [`ReadOptions::ascii_only`](crate::ReadOptions::ascii_only) is on.
    InvalidCharacter {
        /// The character found.
        found: char,
    },
    /// A byte that is not valid UTF-8, in a byte read with
    /// [`ReadOptions::ascii_only`](crate::ReadOptions::ascii_only) on.
    InvalidByte {
        /// The byte found.
        found: u8,
    },
    /// A record has a different number of fields from the first record
    /// (RFC 4180 §2 rules 3 and 4), and the reader or writer is not
    /// flexible. The position is the start of the record. A reader
    /// carries on after this error, with the next record.
    FieldCount {
        /// Number of fields in the first record.
        expected: u64,
        /// Number of fields in this record.
        found: u64,
    },
    /// Input that is not valid UTF-8 where text is required (a text read,
    /// or a string field when deserializing).
    InvalidUtf8,
    /// Two header fields have the same name while converting to objects.
    DuplicateHeader {
        /// The repeated name.
        name: String,
        /// 0-based column of the second occurrence.
        column: usize,
    },
    /// The options are contradictory (for example the delimiter is the quote
    /// character).
    InvalidOptions {
        /// What is wrong.
        reason: &'static str,
    },
    /// A JSON value that cannot be turned into CSV records.
    NotTabular {
        /// JSON Pointer (RFC 6901) to the offending value.
        pointer: String,
        /// What was expected there.
        expected: &'static str,
        /// The JSON type found.
        found: &'static str,
    },
    /// The JSON value is nested deeper than the configured depth limit.
    DepthLimit {
        /// The limit.
        limit: usize,
    },
    /// A field given to a writer contains a character the writer's options
    /// do not allow (a control character other than CR and LF, which RFC
    /// 4180's ABNF excludes; see
    /// [`WriteOptions::allow_control_chars`](crate::WriteOptions::allow_control_chars)).
    InvalidOutputCharacter {
        /// The character found.
        found: char,
    },
    /// A field needs quotes (it holds the delimiter, the quote, CR, LF or
    /// the line ending, or starts with U+FEFF) but the writer's
    /// [`QuoteStyle`](crate::QuoteStyle) is `Never`: written unquoted it
    /// would not read back.
    NeedsQuotes,
    /// A size limit set in the options would be exceeded.
    LimitExceeded {
        /// Which limit.
        limit: Limit,
        /// The configured maximum.
        max: usize,
    },
    /// A record or field could not be deserialized into the requested
    /// type (serde).
    Deserialize {
        /// What went wrong.
        message: String,
    },
    /// A value could not be serialized as a record (serde).
    Serialize {
        /// What went wrong.
        message: String,
    },
    /// A [`core::fmt::Write`] destination returned an error.
    Fmt,
    /// An async write was cancelled after it had started encoding a field
    /// or record: the output may hold part of it, so the writer refuses
    /// to go on (sticky).
    Cancelled,
    /// An I/O error from the underlying reader or writer; the
    /// [`std::io::Error`] is the error's [`source`](core::error::Error::source).
    #[cfg(feature = "std")]
    Io(std::io::ErrorKind),
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::QuoteInUnquotedField => f.write_str("quote inside an unquoted field"),
            ErrorKind::UnexpectedAfterQuote { found } => {
                write!(f, "unexpected {found:?} after the closing quote")
            }
            ErrorKind::UnterminatedQuote => f.write_str("quoted field is never closed"),
            ErrorKind::InvalidLineBreak => {
                f.write_str("line break outside a quoted field that does not end the record")
            }
            ErrorKind::InvalidCharacter { found } => {
                write!(f, "character {found:?} not allowed in field data")
            }
            ErrorKind::InvalidByte { found } => {
                write!(f, "byte 0x{found:02x} not allowed in field data")
            }
            ErrorKind::FieldCount { expected, found } => {
                write!(f, "record has {found} fields, expected {expected}")
            }
            ErrorKind::InvalidUtf8 => f.write_str("invalid UTF-8"),
            ErrorKind::DuplicateHeader { name, column } => {
                write!(f, "duplicate header {name:?} in column {column}")
            }
            ErrorKind::InvalidOptions { reason } => write!(f, "invalid options: {reason}"),
            ErrorKind::NotTabular {
                pointer,
                expected,
                found,
            } => write!(f, "expected {expected} at {pointer:?}, found {found}"),
            ErrorKind::DepthLimit { limit } => {
                write!(f, "JSON value nested deeper than the limit of {limit}")
            }
            ErrorKind::NeedsQuotes => {
                f.write_str("field needs quotes but the quote style is Never")
            }
            ErrorKind::InvalidOutputCharacter { found } => {
                write!(f, "character {found:?} not allowed in output")
            }
            ErrorKind::LimitExceeded { limit, max } => {
                write!(f, "the {limit} limit of {max} would be exceeded")
            }
            ErrorKind::Deserialize { message } => write!(f, "cannot deserialize: {message}"),
            ErrorKind::Serialize { message } => write!(f, "cannot serialize: {message}"),
            ErrorKind::Fmt => f.write_str("the formatter returned an error"),
            ErrorKind::Cancelled => {
                f.write_str("an earlier write was cancelled part-way through a record")
            }
            #[cfg(feature = "std")]
            ErrorKind::Io(kind) => write!(f, "I/O error: {kind}"),
        }
    }
}

/// The size limits (see [`ReadOptions::max_record_len`](crate::ReadOptions::max_record_len)
/// and the JSON conversion options).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Limit {
    /// The input length in bytes of one record read
    /// ([`ReadOptions::max_record_len`](crate::ReadOptions::max_record_len)).
    RecordLen,
    /// The input skipped before one record (comment lines, skipped empty
    /// lines), in bytes
    /// ([`ReadOptions::max_skip_len`](crate::ReadOptions::max_skip_len)).
    SkipLen,
    /// The number of fields of one record read
    /// ([`ReadOptions::max_fields`](crate::ReadOptions::max_fields)).
    Fields,
    /// The number of columns (fields per record) of JSON → CSV output.
    Columns,
    /// The number of cells (records times columns, header included) of
    /// JSON → CSV output.
    Cells,
    /// The length of JSON → CSV output in bytes.
    OutputLen,
    /// The total length in bytes of the column names (flattened keys) of
    /// JSON → CSV output.
    HeaderLen,
    /// The total length in bytes of the keys `flatten` produces.
    KeysLen,
    /// The total length in bytes of the keys and strings `csv_to_json`
    /// produces.
    TextLen,
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Limit::RecordLen => "record length",
            Limit::Fields => "fields per record",
            Limit::SkipLen => "skipped input",
            Limit::Columns => "column",
            Limit::Cells => "cell",
            Limit::OutputLen => "output length",
            Limit::HeaderLen => "header length",
            Limit::KeysLen => "flattened key length",
            Limit::TextLen => "text length",
        })
    }
}

/// An error from reading, writing, (de)serializing or converting CSV.
///
/// [`kind`](Error::kind) says what went wrong and
/// [`position`](Error::position) where, when known. `PartialEq` compares
/// the kind and the position (not the wrapped I/O error, whose kind is
/// part of `ErrorKind::Io`).
///
/// ```
/// use utilify_csv::{ErrorKind, read};
///
/// let err = read("a,b\r\n1,2\"\r\n").unwrap_err();
/// assert_eq!(err.kind(), &ErrorKind::QuoteInUnquotedField);
/// let at = err.position().unwrap();
/// assert_eq!((at.line, at.column, at.byte, at.record, at.field), (2, 4, 8, 1, 1));
/// assert_eq!(
///     err.to_string(),
///     "quote inside an unquoted field at line 2 column 4 (record 1, field 1, byte 8)"
/// );
/// ```
#[derive(Clone)]
pub struct Error(Box<Inner>);

#[derive(Clone)]
struct Inner {
    kind: ErrorKind,
    position: Option<Position>,
    #[cfg(feature = "std")]
    io: Option<std::sync::Arc<std::io::Error>>,
}

impl Error {
    /// An error of the given kind, without a position.
    #[must_use]
    pub fn new(kind: ErrorKind) -> Error {
        Error(Box::new(Inner {
            kind,
            position: None,
            #[cfg(feature = "std")]
            io: None,
        }))
    }

    /// The same error at `position`.
    #[must_use]
    pub fn with_position(mut self, position: Position) -> Error {
        self.0.position = Some(position);
        self
    }

    pub(crate) fn at(kind: ErrorKind, position: Position) -> Error {
        Error::new(kind).with_position(position)
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> &ErrorKind {
        &self.0.kind
    }

    /// The error's kind, consuming it.
    #[must_use]
    pub fn into_kind(self) -> ErrorKind {
        self.0.kind
    }

    /// Where the error was found, when known (see [`Position`]).
    #[must_use]
    pub fn position(&self) -> Option<Position> {
        self.0.position
    }

    /// Whether this is an I/O error from the underlying reader or writer.
    #[must_use]
    pub fn is_io(&self) -> bool {
        #[cfg(feature = "std")]
        {
            matches!(self.0.kind, ErrorKind::Io(_))
        }
        #[cfg(not(feature = "std"))]
        {
            false
        }
    }

    pub(crate) fn invalid_options(reason: &'static str) -> Error {
        Error::new(ErrorKind::InvalidOptions { reason })
    }

    #[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
    pub(crate) fn limit(limit: Limit, max: usize) -> Error {
        Error::new(ErrorKind::LimitExceeded { limit, max })
    }

    /// Whether a reader can carry on after this error.
    pub(crate) fn is_recoverable(&self) -> bool {
        matches!(self.0.kind, ErrorKind::FieldCount { .. })
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Error {
        Error::new(kind)
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Error) -> bool {
        self.0.kind == other.0.kind && self.0.position == other.0.position
    }
}

impl Eq for Error {}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.0.kind);
        if let Some(p) = &self.0.position {
            d.field("position", p);
        }
        #[cfg(feature = "std")]
        if let Some(io) = &self.0.io {
            d.field("source", io);
        }
        d.finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.kind, f)?;
        #[cfg(feature = "std")]
        if let Some(io) = &self.0.io {
            write!(f, " ({io})")?;
        }
        if let Some(p) = &self.0.position {
            write!(f, " at {p}")?;
        }
        Ok(())
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(io) = &self.0.io {
            return Some(&**io);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error(Box::new(Inner {
            kind: ErrorKind::Io(e.kind()),
            position: None,
            io: Some(std::sync::Arc::new(e)),
        }))
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// An I/O error comes back as itself (when no clone of it is alive);
    /// anything else becomes [`std::io::ErrorKind::InvalidData`].
    fn from(e: Error) -> std::io::Error {
        let inner = *e.0;
        if let Some(io) = inner.io {
            return match std::sync::Arc::try_unwrap(io) {
                Ok(io) => io,
                Err(shared) => std::io::Error::new(shared.kind(), Error::new(inner.kind)),
            };
        }
        let e = Error(Box::new(inner));
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    }
}

#[cfg(feature = "serde")]
impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error {
        Error::new(ErrorKind::Deserialize {
            message: alloc::format!("{msg}"),
        })
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error {
        Error::new(ErrorKind::Serialize {
            message: alloc::format!("{msg}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traits() {
        fn assert<T: Send + Sync + 'static + Clone + core::error::Error>() {}
        assert::<Error>();
        assert_eq!(core::mem::size_of::<Error>(), core::mem::size_of::<usize>());
    }
}
