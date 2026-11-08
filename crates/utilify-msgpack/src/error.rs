//! Error types: [`DecodeError`] and [`EncodeError`] (one per direction).

use alloc::boxed::Box;
use alloc::string::ToString;
use core::fmt;

#[cfg(feature = "std")]
use std::sync::Arc;

/// `Result` with [`DecodeError`] as the default error.
pub type Result<T, E = DecodeError> = core::result::Result<T, E>;

/// What went wrong while decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DecodeErrorKind {
    /// The input ended inside an object.
    UnexpectedEnd,
    /// The byte `0xc1`, which the spec marks "(never used)".
    ReservedMarker,
    /// A complete object was followed by more bytes.
    TrailingBytes,
    /// A string's bytes are not valid UTF-8.
    InvalidUtf8,
    /// An extension of type `-1` whose length is not 4, 8 or 12 (spec
    /// "Timestamp extension type").
    InvalidTimestampLength {
        /// Its payload length.
        length: usize,
    },
    /// A timestamp 64 or 96 whose nanoseconds exceed 999999999.
    TimestampNanosecondsOutOfRange {
        /// The nanoseconds field.
        nanoseconds: u32,
    },
    /// Arrays and maps nested deeper than [`DecodeOptions::max_depth`].
    ///
    /// [`DecodeOptions::max_depth`]: crate::DecodeOptions::max_depth
    DepthLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// A message from a stream is longer than
    /// [`DecodeOptions::max_message_len`].
    ///
    /// [`DecodeOptions::max_message_len`]: crate::DecodeOptions::max_message_len
    MessageTooLong {
        /// The limit in bytes.
        limit: usize,
    },
    /// An extension payload that its [`ExtensionType`] rejected, or an
    /// extension of another type than expected.
    ///
    /// [`ExtensionType`]: crate::ExtensionType
    InvalidExtension {
        /// The extension type found.
        type_id: i8,
    },
    /// Reading failed; see [`DecodeError::io_error`].
    #[cfg(feature = "std")]
    Io,
    /// A message from serde (a type mismatch, a missing field, ...); see
    /// [`DecodeError::message`].
    Custom,
}

/// A decoding error: a [`DecodeErrorKind`] and the byte offset of the
/// object it concerns.
///
/// Offsets count from the start of the input slice, or of the stream for
/// readers and codecs. Errors raised by serde visitors get the offset of
/// the object being deserialized.
#[derive(Clone)]
pub struct DecodeError {
    kind: DecodeErrorKind,
    offset: Option<usize>,
    message: Option<Box<str>>,
    #[cfg(feature = "std")]
    io: Option<Arc<std::io::Error>>,
}

impl DecodeError {
    /// An error of `kind` at `offset`.
    #[must_use]
    pub fn new(kind: DecodeErrorKind, offset: usize) -> Self {
        DecodeError {
            kind,
            offset: Some(offset),
            message: None,
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// A [`DecodeErrorKind::Custom`] error with a message and no offset.
    #[must_use]
    pub fn custom_message(msg: impl fmt::Display) -> Self {
        DecodeError {
            kind: DecodeErrorKind::Custom,
            offset: None,
            message: Some(msg.to_string().into_boxed_str()),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// Wraps an I/O error that happened at `offset` bytes into a stream.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn io(err: std::io::Error, offset: usize) -> Self {
        DecodeError {
            kind: DecodeErrorKind::Io,
            offset: Some(offset),
            message: None,
            io: Some(Arc::new(err)),
        }
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> DecodeErrorKind {
        self.kind
    }

    /// The byte offset, when known.
    #[must_use]
    pub fn offset(&self) -> Option<usize> {
        self.offset
    }

    /// The message of a [`DecodeErrorKind::Custom`] or
    /// [`DecodeErrorKind::InvalidExtension`] error.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The I/O error of a [`DecodeErrorKind::Io`] error.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn io_error(&self) -> Option<&std::io::Error> {
        self.io.as_deref()
    }

    /// An [`DecodeErrorKind::InvalidExtension`] error without an offset.
    pub(crate) fn invalid_extension(type_id: i8, msg: &dyn fmt::Display) -> Self {
        DecodeError {
            kind: DecodeErrorKind::InvalidExtension { type_id },
            offset: None,
            message: Some(msg.to_string().into_boxed_str()),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// Sets the offset if it is not known yet.
    #[cfg(feature = "serde")]
    pub(crate) fn or_at(mut self, offset: usize) -> Self {
        if self.offset.is_none() {
            self.offset = Some(offset);
        }
        self
    }

    /// Moves the offset `base` bytes later (for stream positions).
    #[cfg(any(feature = "std", feature = "serde"))]
    pub(crate) fn shifted(mut self, base: usize) -> Self {
        self.offset = self.offset.map(|o| o.saturating_add(base));
        self
    }
}

impl PartialEq for DecodeError {
    /// Kinds, offsets and messages are compared; I/O errors by their
    /// `std::io::ErrorKind`.
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "std")]
        let io_eq = self.io.as_ref().map(|e| e.kind()) == other.io.as_ref().map(|e| e.kind());
        #[cfg(not(feature = "std"))]
        let io_eq = true;
        self.kind == other.kind
            && self.offset == other.offset
            && self.message == other.message
            && io_eq
    }
}

impl fmt::Debug for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("DecodeError");
        d.field("kind", &self.kind).field("offset", &self.offset);
        if let Some(m) = &self.message {
            d.field("message", m);
        }
        #[cfg(feature = "std")]
        if let Some(e) = &self.io {
            d.field("io", e);
        }
        d.finish()
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            DecodeErrorKind::UnexpectedEnd => {
                f.write_str("unexpected end of input in the object")?
            }
            DecodeErrorKind::ReservedMarker => f.write_str("reserved byte 0xc1")?,
            DecodeErrorKind::TrailingBytes => f.write_str("trailing bytes after the object")?,
            DecodeErrorKind::InvalidUtf8 => f.write_str("invalid UTF-8 in a string")?,
            DecodeErrorKind::InvalidTimestampLength { length } => write!(
                f,
                "timestamp (extension type -1) of length {length}; expected 4, 8 or 12"
            )?,
            DecodeErrorKind::TimestampNanosecondsOutOfRange { nanoseconds } => {
                write!(f, "timestamp nanoseconds {nanoseconds} exceed 999999999")?
            }
            DecodeErrorKind::DepthLimitExceeded { limit } => {
                write!(f, "nesting deeper than {limit}")?;
            }
            DecodeErrorKind::MessageTooLong { limit } => {
                write!(f, "message longer than {limit} bytes")?;
            }
            DecodeErrorKind::InvalidExtension { type_id } => {
                write!(f, "invalid extension of type {type_id}")?;
                if let Some(m) = &self.message {
                    write!(f, ": {m}")?;
                }
            }
            #[cfg(feature = "std")]
            DecodeErrorKind::Io => match &self.io {
                Some(e) => write!(f, "I/O error: {e}")?,
                None => f.write_str("I/O error")?,
            },
            DecodeErrorKind::Custom => f.write_str(self.message.as_deref().unwrap_or("error"))?,
        }
        if let Some(o) = self.offset {
            write!(f, " at byte {o}")?;
        }
        Ok(())
    }
}

impl core::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(e) = &self.io {
            return Some(&**e);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for DecodeError {
    /// An I/O error at an unknown offset.
    fn from(e: std::io::Error) -> Self {
        DecodeError {
            kind: DecodeErrorKind::Io,
            offset: None,
            message: None,
            io: Some(Arc::new(e)),
        }
    }
}

#[cfg(feature = "std")]
impl From<DecodeError> for std::io::Error {
    /// I/O errors keep their [`std::io::ErrorKind`]; truncation is
    /// `UnexpectedEof`; everything else is `InvalidData`.
    fn from(e: DecodeError) -> Self {
        let kind = match (&e.io, e.kind) {
            (Some(io), _) => io.kind(),
            (None, DecodeErrorKind::UnexpectedEnd) => std::io::ErrorKind::UnexpectedEof,
            _ => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, e)
    }
}

#[cfg(feature = "serde")]
impl serde::de::Error for DecodeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        DecodeError::custom_message(msg)
    }
}

/// What went wrong while encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EncodeErrorKind {
    /// A string, binary, array, map or extension longer than `2^32 - 1`
    /// (spec "Limitation").
    TooLong {
        /// The spec type name (`"string"`, `"binary"`, ...).
        what: &'static str,
        /// Its length (bytes, or elements / pairs).
        length: usize,
    },
    /// An integer outside `-(2^63)..=2^64 - 1` (serde `i128` / `u128`).
    IntegerOutOfRange,
    /// A value nested deeper than a serializer's depth guard.
    DepthLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// A String that is not valid UTF-8 (see
    /// [`EncodeOptions::allow_invalid_utf8`](crate::EncodeOptions::allow_invalid_utf8)).
    InvalidUtf8,
    /// An extension of type -1 whose payload is not a valid timestamp (see
    /// [`EncodeOptions::timestamps`](crate::EncodeOptions::timestamps)).
    InvalidTimestamp,
    /// A value larger than [`EncodeOptions::max_message_len`] where the
    /// whole encoding must be buffered (async serde writers).
    ///
    /// [`EncodeOptions::max_message_len`]: crate::EncodeOptions::max_message_len
    MessageTooLong {
        /// The limit in bytes.
        limit: usize,
    },
    /// An async `ValueWriter` was asked to finish an interrupted object
    /// with a value whose encoding is detectably different (see
    /// `ValueWriter`'s docs for how much is checked).
    ResumeMismatch {
        /// Bytes of the interrupted object already written.
        written: u64,
    },
    /// `skip_serializing_if` skipped a field of a struct written as an
    /// array ([`StructRepr::Array`](crate::StructRepr::Array)), which would
    /// shift every later field.
    SkippedFieldInArray,
    /// [`TokenWriter::write_as`](crate::TokenWriter::write_as) was given a
    /// format that is not one of the token type's formats, or that cannot
    /// hold its value or length (a fixext payload must have exactly the
    /// fixext's length).
    UnsuitableFormat {
        /// The format asked for.
        format: crate::Format,
    },
    /// [`TokenWriter::finish`](crate::TokenWriter::finish) was called
    /// while arrays or maps were still owed elements.
    Incomplete {
        /// Objects still owed, over all open containers.
        missing: u64,
    },
    /// Writing failed; see [`EncodeError::io_error`].
    #[cfg(feature = "std")]
    Io,
    /// A message from a `Serialize` implementation; see
    /// [`EncodeError::message`].
    Custom,
}

/// An encoding error.
#[derive(Clone)]
pub struct EncodeError {
    kind: EncodeErrorKind,
    message: Option<Box<str>>,
    #[cfg(feature = "std")]
    io: Option<Arc<std::io::Error>>,
}

impl EncodeError {
    /// An error of `kind`.
    #[must_use]
    pub fn new(kind: EncodeErrorKind) -> Self {
        EncodeError {
            kind,
            message: None,
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> EncodeErrorKind {
        self.kind
    }

    /// The message of a [`EncodeErrorKind::Custom`] error.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The I/O error of a [`EncodeErrorKind::Io`] error.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn io_error(&self) -> Option<&std::io::Error> {
        self.io.as_deref()
    }

    /// A [`EncodeErrorKind::Custom`] error with a message.
    #[cfg(feature = "tokio-util")]
    pub(crate) fn custom_message(msg: impl fmt::Display) -> Self {
        EncodeError {
            kind: EncodeErrorKind::Custom,
            message: Some(msg.to_string().into_boxed_str()),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    pub(crate) fn too_long(what: &'static str, length: usize) -> Self {
        Self::new(EncodeErrorKind::TooLong { what, length })
    }
}

impl PartialEq for EncodeError {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "std")]
        let io_eq = self.io.as_ref().map(|e| e.kind()) == other.io.as_ref().map(|e| e.kind());
        #[cfg(not(feature = "std"))]
        let io_eq = true;
        self.kind == other.kind && self.message == other.message && io_eq
    }
}

impl fmt::Debug for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("EncodeError");
        d.field("kind", &self.kind);
        if let Some(m) = &self.message {
            d.field("message", m);
        }
        #[cfg(feature = "std")]
        if let Some(e) = &self.io {
            d.field("io", e);
        }
        d.finish()
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            EncodeErrorKind::TooLong { what, length } => write!(
                f,
                "{what} of length {length} exceeds the MessagePack limit of 2^32-1"
            ),
            EncodeErrorKind::IntegerOutOfRange => {
                f.write_str("integer outside the MessagePack range -(2^63) to 2^64-1")
            }
            EncodeErrorKind::DepthLimitExceeded { limit } => {
                write!(f, "value nested deeper than {limit}")
            }
            EncodeErrorKind::InvalidUtf8 => f.write_str("string is not valid UTF-8"),
            EncodeErrorKind::InvalidTimestamp => {
                f.write_str("extension type -1 is not a valid timestamp")
            }
            EncodeErrorKind::MessageTooLong { limit } => {
                write!(f, "encoding longer than {limit} bytes")
            }
            EncodeErrorKind::ResumeMismatch { written } => write!(
                f,
                "{written} bytes of an interrupted object were written; this value does not continue them"
            ),
            EncodeErrorKind::SkippedFieldInArray => f.write_str(
                "a skipped struct field cannot be written in the array struct representation",
            ),
            EncodeErrorKind::UnsuitableFormat { format } => {
                write!(f, "the object cannot be written as {format}")
            }
            EncodeErrorKind::Incomplete { missing } => {
                write!(f, "{missing} objects still owed to open arrays or maps")
            }
            #[cfg(feature = "std")]
            EncodeErrorKind::Io => match &self.io {
                Some(e) => write!(f, "I/O error: {e}"),
                None => f.write_str("I/O error"),
            },
            EncodeErrorKind::Custom => f.write_str(self.message.as_deref().unwrap_or("error")),
        }
    }
}

impl core::error::Error for EncodeError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(e) = &self.io {
            return Some(&**e);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for EncodeError {
    fn from(e: std::io::Error) -> Self {
        EncodeError {
            kind: EncodeErrorKind::Io,
            message: None,
            io: Some(Arc::new(e)),
        }
    }
}

#[cfg(feature = "std")]
impl From<EncodeError> for std::io::Error {
    /// I/O errors keep their [`std::io::ErrorKind`]; everything else is
    /// `InvalidInput`.
    fn from(e: EncodeError) -> Self {
        let kind = match &e.io {
            Some(io) => io.kind(),
            None => std::io::ErrorKind::InvalidInput,
        };
        std::io::Error::new(kind, e)
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for EncodeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        EncodeError {
            kind: EncodeErrorKind::Custom,
            message: Some(msg.to_string().into_boxed_str()),
            #[cfg(feature = "std")]
            io: None,
        }
    }
}
