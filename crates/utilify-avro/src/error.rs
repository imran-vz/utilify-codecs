//! Error types: [`SchemaError`] for schemas (parsing, validation,
//! resolution), [`Error`] for data (decoding, encoding, JSON, containers,
//! I/O, serde).

use core::fmt;

use crate::prelude::*;

/// `Result` with this crate's [`Error`] as the default error type.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// A schema that could not be parsed or that the specification rejects.
///
/// `path` is a JSON-pointer-like location inside the schema document (for
/// example `/fields/2/type`), so the problem can be found in large schemas.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SchemaError {
    /// The schema text is not valid JSON (RFC 8259).
    Json {
        /// Byte offset in the text.
        offset: usize,
        /// Line (1-based).
        line: usize,
        /// Column in characters (1-based).
        column: usize,
        /// What is wrong.
        message: String,
    },
    /// The schema is nested deeper than [`SchemaOptions::max_depth`](crate::SchemaOptions::max_depth).
    DepthLimitExceeded {
        /// Where the limit was hit.
        path: String,
    },
    /// Validating the schema took more work than
    /// [`SchemaOptions::max_default_checks`](crate::SchemaOptions::max_default_checks)
    /// allows (the schema may be valid).
    LimitExceeded {
        /// Where the limit was hit.
        path: String,
        /// Which limit.
        message: String,
    },
    /// An output derived from the schema (the Parsing Canonical Form, or
    /// the text hashed for its fingerprint) would be longer than
    /// [`SchemaOptions::max_canonical_len`](crate::SchemaOptions::max_canonical_len).
    OutputLimitExceeded {
        /// The limit, in bytes.
        limit: usize,
    },
    /// The schema breaks a rule of the specification.
    Invalid {
        /// Where in the schema document.
        path: String,
        /// What is wrong.
        message: String,
    },
    /// A writer's and a reader's schema cannot be resolved (§ Schema
    /// Resolution): `path` is a location in the reader's schema.
    Incompatible {
        /// Where in the reader's schema (field names and union branches).
        path: String,
        /// What does not match.
        message: String,
    },
}

/// The kind of a [`SchemaError`], without its details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SchemaErrorKind {
    /// [`SchemaError::Json`].
    Json,
    /// [`SchemaError::DepthLimitExceeded`].
    DepthLimitExceeded,
    /// [`SchemaError::LimitExceeded`].
    LimitExceeded,
    /// [`SchemaError::OutputLimitExceeded`].
    OutputLimitExceeded,
    /// [`SchemaError::Invalid`].
    Invalid,
    /// [`SchemaError::Incompatible`].
    Incompatible,
}

impl SchemaError {
    pub(crate) fn invalid(path: &str, message: impl Into<String>) -> SchemaError {
        SchemaError::Invalid {
            path: if path.is_empty() {
                "/".to_owned()
            } else {
                path.to_owned()
            },
            message: message.into(),
        }
    }

    pub(crate) fn from_syntax(e: crate::jsontext::SyntaxError) -> SchemaError {
        if e.depth {
            return SchemaError::DepthLimitExceeded { path: "/".into() };
        }
        SchemaError::Json {
            offset: e.offset,
            line: e.line,
            column: e.column,
            message: e.message,
        }
    }

    /// The location inside the schema document, if known.
    ///
    /// Cost: O(1).
    pub fn path(&self) -> Option<&str> {
        match self {
            SchemaError::Json { .. } | SchemaError::OutputLimitExceeded { .. } => None,
            SchemaError::DepthLimitExceeded { path }
            | SchemaError::LimitExceeded { path, .. }
            | SchemaError::Invalid { path, .. }
            | SchemaError::Incompatible { path, .. } => Some(path),
        }
    }

    /// The kind of error. O(1).
    pub fn kind(&self) -> SchemaErrorKind {
        match self {
            SchemaError::Json { .. } => SchemaErrorKind::Json,
            SchemaError::DepthLimitExceeded { .. } => SchemaErrorKind::DepthLimitExceeded,
            SchemaError::LimitExceeded { .. } => SchemaErrorKind::LimitExceeded,
            SchemaError::OutputLimitExceeded { .. } => SchemaErrorKind::OutputLimitExceeded,
            SchemaError::Invalid { .. } => SchemaErrorKind::Invalid,
            SchemaError::Incompatible { .. } => SchemaErrorKind::Incompatible,
        }
    }

    /// Line and column (1-based) of a JSON syntax error. O(1).
    pub fn line_column(&self) -> Option<(usize, usize)> {
        match self {
            SchemaError::Json { line, column, .. } => Some((*line, *column)),
            _ => None,
        }
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SchemaError::Json {
                line,
                column,
                message,
                ..
            } => write!(
                f,
                "schema is not valid JSON: {message} at line {line} column {column}"
            ),
            SchemaError::DepthLimitExceeded { path } => {
                write!(f, "schema nesting depth limit exceeded at {path}")
            }
            SchemaError::LimitExceeded { path, message } => {
                write!(f, "schema limit exceeded at {path}: {message}")
            }
            SchemaError::OutputLimitExceeded { limit } => {
                write!(
                    f,
                    "the schema's canonical form is longer than {limit} bytes"
                )
            }
            SchemaError::Invalid { path, message } => {
                write!(f, "invalid schema at {path}: {message}")
            }
            SchemaError::Incompatible { path, message } => {
                write!(f, "schemas cannot be resolved at {path}: {message}")
            }
        }
    }
}

impl core::error::Error for SchemaError {}

/// An error about data: decoding, encoding, reading the JSON encoding,
/// containers, I/O and serde. Every variant that concerns binary input
/// carries the byte offset where the problem was found; JSON input errors
/// carry offset, line and column.
///
/// Offsets count bytes of the input given to the decoder. Inside a
/// compressed container block, offsets count bytes of the decompressed block
/// data and `block` says which block (0-based) it was.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The input ended in the middle of a value.
    UnexpectedEof {
        /// Offset where more bytes were needed.
        offset: usize,
        /// Container block index, when inside a block.
        block: Option<usize>,
    },
    /// A variable-length integer is longer than 10 bytes or overflows 64 bits.
    VarintOverflow {
        /// Offset of the first byte of the integer.
        offset: usize,
        /// Container block index, when inside a block.
        block: Option<usize>,
    },
    /// The input is not valid for the schema (for example an `int` outside
    /// the 32-bit range, a boolean byte other than 0 or 1, a union index or
    /// enum index out of range, a negative length, or invalid UTF-8).
    Invalid {
        /// Offset of the offending value.
        offset: usize,
        /// Container block index, when inside a block.
        block: Option<usize>,
        /// What is wrong.
        message: String,
    },
    /// The value is nested deeper than the configured limit.
    DepthLimitExceeded {
        /// Offset where the limit was hit.
        offset: usize,
        /// Container block index, when inside a block.
        block: Option<usize>,
    },
    /// A size limit from the options was exceeded (decompressed block size,
    /// or the number of zero-byte items).
    LimitExceeded {
        /// Offset where the limit was hit.
        offset: usize,
        /// Container block index, when inside a block.
        block: Option<usize>,
        /// Which limit.
        message: String,
    },
    /// The bytes after a value were not consumed (single-datum decoding with
    /// trailing data, or a container block whose data is longer than its
    /// object count says).
    TrailingData {
        /// Offset of the first unconsumed byte.
        offset: usize,
        /// Container block index, when inside a block.
        block: Option<usize>,
    },
    /// The input does not start with the container magic `Obj\x01`, or the
    /// single-object marker `C3 01`.
    BadMagic,
    /// The container header is invalid (missing or invalid `avro.schema`,
    /// invalid `avro.codec`).
    BadHeader {
        /// Offset in the input.
        offset: usize,
        /// What is wrong.
        message: String,
    },
    /// The schema embedded in the container (or given to the decoder) is invalid.
    Schema(SchemaError),
    /// The container's `avro.codec` is not supported (its name; beyond 64
    /// characters, an excerpt followed by `… (N bytes)`).
    UnsupportedCodec(String),
    /// A block could not be decompressed (or its checksum does not match).
    Codec {
        /// Container block index.
        block: usize,
        /// Offset of the block data in the input.
        offset: usize,
        /// What went wrong.
        message: String,
    },
    /// A block is not followed by the file's sync marker.
    SyncMismatch {
        /// Offset of the bytes that should have been the sync marker.
        offset: usize,
        /// Container block index.
        block: usize,
    },
    /// Rendered output (JSON text, or the storage of a JSON value) would be
    /// larger than the configured `max_output_len`; nothing was produced.
    OutputLimitExceeded {
        /// The limit, in bytes.
        limit: usize,
    },
    /// The single-object fingerprint does not match the schema.
    FingerprintMismatch {
        /// Fingerprint found in the input.
        found: u64,
        /// Fingerprint of the schema.
        expected: u64,
    },
    /// A value does not match the schema: a [`Datum`](crate::Datum) given
    /// to the encoder, a Rust value given to the serde serializer or asked
    /// for by the deserializer, or data that schema resolution cannot map
    /// to the reader's schema (an enum symbol the reader lacks, a union
    /// branch with no match). `path` locates it in the value (`/field/3`).
    Mismatch {
        /// Where in the value.
        path: String,
        /// What does not match.
        message: String,
    },
    /// JSON-encoded input is not valid JSON, or not a value of the schema
    /// (§ JSON Encoding).
    Json {
        /// Byte offset in the text.
        offset: usize,
        /// Line (1-based).
        line: usize,
        /// Column in characters (1-based).
        column: usize,
        /// What is wrong.
        message: String,
    },
    /// An I/O error from the underlying reader or writer (kept as
    /// [`source`](core::error::Error::source)).
    #[cfg(feature = "std")]
    Io(IoError),
    /// A message from a serde `Serialize` or `Deserialize` implementation.
    Custom(String),
}

/// The kind of an [`Error`], without its details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// [`Error::UnexpectedEof`].
    UnexpectedEof,
    /// [`Error::VarintOverflow`].
    VarintOverflow,
    /// [`Error::Invalid`].
    Invalid,
    /// [`Error::DepthLimitExceeded`].
    DepthLimitExceeded,
    /// [`Error::LimitExceeded`].
    LimitExceeded,
    /// [`Error::TrailingData`].
    TrailingData,
    /// [`Error::BadMagic`].
    BadMagic,
    /// [`Error::BadHeader`].
    BadHeader,
    /// [`Error::Schema`].
    Schema,
    /// [`Error::UnsupportedCodec`].
    UnsupportedCodec,
    /// [`Error::Codec`].
    Codec,
    /// [`Error::SyncMismatch`].
    SyncMismatch,
    /// [`Error::OutputLimitExceeded`].
    OutputLimitExceeded,
    /// [`Error::FingerprintMismatch`].
    FingerprintMismatch,
    /// [`Error::Mismatch`].
    Mismatch,
    /// [`Error::Json`].
    Json,
    /// `Error::Io` (with the `std` feature).
    Io,
    /// [`Error::Custom`].
    Custom,
}

/// A shared [`std::io::Error`], so that [`Error`] can be `Clone` and
/// `PartialEq` (two I/O errors are equal when their kinds and messages
/// are).
#[cfg(feature = "std")]
#[derive(Debug, Clone)]
pub struct IoError(pub(crate) alloc::sync::Arc<std::io::Error>);

#[cfg(feature = "std")]
impl IoError {
    /// The wrapped error. O(1).
    pub fn get(&self) -> &std::io::Error {
        &self.0
    }

    /// The error's kind. O(1).
    pub fn kind(&self) -> std::io::ErrorKind {
        self.0.kind()
    }
}

#[cfg(feature = "std")]
impl PartialEq for IoError {
    fn eq(&self, other: &IoError) -> bool {
        alloc::sync::Arc::ptr_eq(&self.0, &other.0)
            || (self.0.kind() == other.0.kind() && self.0.to_string() == other.0.to_string())
    }
}

#[cfg(feature = "std")]
impl Eq for IoError {}

#[cfg(feature = "std")]
impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(IoError(alloc::sync::Arc::new(e)))
    }
}

/// I/O errors come back unwrapped; every other error becomes
/// [`std::io::ErrorKind::InvalidData`] with this error as its source.
#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::Io(IoError(arc)) => match alloc::sync::Arc::try_unwrap(arc) {
                Ok(io) => io,
                Err(arc) => std::io::Error::new(arc.kind(), IoError(arc)),
            },
            Error::UnexpectedEof { .. } => {
                std::io::Error::new(std::io::ErrorKind::UnexpectedEof, e)
            }
            other => std::io::Error::new(std::io::ErrorKind::InvalidData, other),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for IoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

impl Error {
    /// The byte offset of the problem, when the error concerns a position.
    ///
    /// Cost: O(1).
    pub fn offset(&self) -> Option<usize> {
        match self {
            Error::UnexpectedEof { offset, .. }
            | Error::VarintOverflow { offset, .. }
            | Error::Invalid { offset, .. }
            | Error::DepthLimitExceeded { offset, .. }
            | Error::LimitExceeded { offset, .. }
            | Error::TrailingData { offset, .. }
            | Error::BadHeader { offset, .. }
            | Error::Codec { offset, .. }
            | Error::SyncMismatch { offset, .. } => Some(*offset),
            Error::Json { offset, .. } => Some(*offset),
            _ => None,
        }
    }

    /// Line and column (1-based) of a JSON input error. O(1).
    pub fn line_column(&self) -> Option<(usize, usize)> {
        match self {
            Error::Json { line, column, .. } => Some((*line, *column)),
            _ => None,
        }
    }

    /// The kind of error. O(1).
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::UnexpectedEof { .. } => ErrorKind::UnexpectedEof,
            Error::VarintOverflow { .. } => ErrorKind::VarintOverflow,
            Error::Invalid { .. } => ErrorKind::Invalid,
            Error::DepthLimitExceeded { .. } => ErrorKind::DepthLimitExceeded,
            Error::LimitExceeded { .. } => ErrorKind::LimitExceeded,
            Error::TrailingData { .. } => ErrorKind::TrailingData,
            Error::BadMagic => ErrorKind::BadMagic,
            Error::BadHeader { .. } => ErrorKind::BadHeader,
            Error::Schema(_) => ErrorKind::Schema,
            Error::UnsupportedCodec(_) => ErrorKind::UnsupportedCodec,
            Error::Codec { .. } => ErrorKind::Codec,
            Error::SyncMismatch { .. } => ErrorKind::SyncMismatch,
            Error::OutputLimitExceeded { .. } => ErrorKind::OutputLimitExceeded,
            Error::FingerprintMismatch { .. } => ErrorKind::FingerprintMismatch,
            Error::Mismatch { .. } => ErrorKind::Mismatch,
            Error::Json { .. } => ErrorKind::Json,
            #[cfg(feature = "std")]
            Error::Io(_) => ErrorKind::Io,
            Error::Custom(_) => ErrorKind::Custom,
        }
    }

    pub(crate) fn mismatch(path: &str, message: impl Into<String>) -> Error {
        Error::Mismatch {
            path: if path.is_empty() {
                "/".to_owned()
            } else {
                path.to_owned()
            },
            message: message.into(),
        }
    }

    pub(crate) fn json(text: &str, offset: usize, message: impl Into<String>) -> Error {
        let (line, column) = crate::jsontext::line_column(text, offset);
        Error::Json {
            offset,
            line,
            column,
            message: message.into(),
        }
    }

    pub(crate) fn from_syntax(e: crate::jsontext::SyntaxError) -> Error {
        if e.depth {
            return Error::DepthLimitExceeded {
                offset: e.offset,
                block: None,
            };
        }
        Error::Json {
            offset: e.offset,
            line: e.line,
            column: e.column,
            message: e.message,
        }
    }

    /// The container block index, when the error happened inside a block.
    ///
    /// Cost: O(1).
    pub fn block(&self) -> Option<usize> {
        match self {
            Error::UnexpectedEof { block, .. }
            | Error::VarintOverflow { block, .. }
            | Error::Invalid { block, .. }
            | Error::DepthLimitExceeded { block, .. }
            | Error::LimitExceeded { block, .. }
            | Error::TrailingData { block, .. } => *block,
            Error::Codec { block, .. } | Error::SyncMismatch { block, .. } => Some(*block),
            _ => None,
        }
    }

    /// Moves a positional error by `by` bytes (errors found in a part of
    /// the input, such as a single-object message's body, report offsets
    /// in the whole input).
    #[cfg_attr(not(any(feature = "serde", feature = "tokio-util")), allow(dead_code))]
    pub(crate) fn shifted(mut self, by: usize) -> Error {
        match &mut self {
            Error::UnexpectedEof { offset, .. }
            | Error::VarintOverflow { offset, .. }
            | Error::Invalid { offset, .. }
            | Error::DepthLimitExceeded { offset, .. }
            | Error::LimitExceeded { offset, .. }
            | Error::TrailingData { offset, .. } => *offset += by,
            _ => {}
        }
        self
    }

    /// Sets the block index on position errors that do not have one yet.
    pub(crate) fn in_block(mut self, index: usize) -> Error {
        match &mut self {
            Error::UnexpectedEof { block, .. }
            | Error::VarintOverflow { block, .. }
            | Error::Invalid { block, .. }
            | Error::DepthLimitExceeded { block, .. }
            | Error::LimitExceeded { block, .. }
            | Error::TrailingData { block, .. }
                if block.is_none() =>
            {
                *block = Some(index);
            }
            _ => {}
        }
        self
    }
}

struct At(usize, Option<usize>);

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.1 {
            Some(b) => write!(f, "at offset {} of block {}", self.0, b),
            None => write!(f, "at offset {}", self.0),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnexpectedEof { offset, block } => {
                write!(f, "unexpected end of input {}", At(*offset, *block))
            }
            Error::VarintOverflow { offset, block } => {
                write!(
                    f,
                    "variable-length integer overflows 64 bits {}",
                    At(*offset, *block)
                )
            }
            Error::Invalid {
                offset,
                block,
                message,
            } => {
                write!(f, "{message} {}", At(*offset, *block))
            }
            Error::DepthLimitExceeded { offset, block } => {
                write!(f, "nesting depth limit exceeded {}", At(*offset, *block))
            }
            Error::LimitExceeded {
                offset,
                block,
                message,
            } => {
                write!(f, "{message} {}", At(*offset, *block))
            }
            Error::TrailingData { offset, block } => {
                write!(f, "unexpected trailing data {}", At(*offset, *block))
            }
            Error::BadMagic => f.write_str("not an Avro object container file (bad magic)"),
            Error::BadHeader { offset, message } => {
                write!(f, "invalid container header at offset {offset}: {message}")
            }
            Error::Schema(e) => write!(f, "{e}"),
            Error::UnsupportedCodec(c) => write!(f, "unsupported codec {c:?}"),
            Error::Codec {
                block,
                offset,
                message,
            } => {
                write!(
                    f,
                    "cannot decompress block {block} at offset {offset}: {message}"
                )
            }
            Error::SyncMismatch { offset, block } => {
                write!(
                    f,
                    "sync marker mismatch after block {block} at offset {offset}"
                )
            }
            Error::OutputLimitExceeded { limit } => {
                write!(f, "output would be larger than {limit} bytes")
            }
            Error::FingerprintMismatch { found, expected } => write!(
                f,
                "schema fingerprint mismatch: found {found:#018x}, expected {expected:#018x}"
            ),
            Error::Mismatch { path, message } => {
                write!(f, "value does not match the schema at {path}: {message}")
            }
            Error::Json {
                line,
                column,
                message,
                ..
            } => write!(f, "{message} at line {line} column {column}"),
            #[cfg(feature = "std")]
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Custom(m) => f.write_str(m),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Error::Schema(e) => Some(e),
            #[cfg(feature = "std")]
            Error::Io(e) => Some(&*e.0),
            _ => None,
        }
    }
}

impl From<SchemaError> for Error {
    fn from(e: SchemaError) -> Self {
        Error::Schema(e)
    }
}

/// Characters of input text quoted in messages, at most.
pub(crate) const EXCERPT_CHARS: usize = 64;

/// A quoted excerpt of input text for messages: the text itself if short,
/// else its first [`EXCERPT_CHARS`] characters, an ellipsis and its length.
/// Messages never embed more of the input than this.
pub(crate) fn excerpt(s: &str) -> String {
    excerpt_chars(s.chars(), s.len())
}

/// [`excerpt`] of text given as characters (`len` is its length in bytes).
pub(crate) fn excerpt_chars(chars: impl Iterator<Item = char>, len: usize) -> String {
    let (head, more) = head(chars);
    if more {
        format!("{head:?}… ({len} bytes)")
    } else {
        format!("{head:?}")
    }
}

/// Unquoted, for paths: the text, or its first [`EXCERPT_CHARS`]
/// characters and an ellipsis.
pub(crate) fn truncated(chars: impl Iterator<Item = char>) -> String {
    let (mut head, more) = head(chars);
    if more {
        head.push('…');
    }
    head
}

fn head(chars: impl Iterator<Item = char>) -> (String, bool) {
    let mut head = String::new();
    for (i, c) in chars.enumerate() {
        if i == EXCERPT_CHARS {
            return (head, true);
        }
        head.push(c);
    }
    (head, false)
}

/// Unquoted text of possibly invalid UTF-8 bytes (shown as U+FFFD): at
/// most [`EXCERPT_CHARS`] characters, then `… (N bytes)`.
pub(crate) fn excerpt_bytes(b: &[u8]) -> String {
    let head = &b[..b.len().min(EXCERPT_CHARS * 4)];
    let (mut text, more) = self::head(String::from_utf8_lossy(head).chars());
    if more || head.len() < b.len() {
        text.push_str(&format!("… ({} bytes)", b.len()));
    }
    text
}
