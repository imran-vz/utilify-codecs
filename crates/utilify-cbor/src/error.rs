//! The crate's error type.

use alloc::boxed::Box;
use alloc::string::String;
#[cfg(feature = "std")]
use alloc::string::ToString;
use core::fmt;

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// What went wrong.
///
/// The well-formedness kinds are those of RFC 8949 Appendix F (see
/// [`Error::is_well_formedness_error`]); the validity kinds those of §5.3.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The input ended inside a data item ("too little data", Appendix F).
    UnexpectedEof,
    /// Bytes remain after the data item ("too much data", Appendix F).
    TrailingData,
    /// Additional information 28, 29 or 30 (reserved, §3).
    ReservedAdditionalInfo {
        /// The initial byte.
        byte: u8,
    },
    /// Additional information 31 with major type 0, 1 or 6 (§3.2.4).
    InvalidIndefiniteLength {
        /// The major type (0, 1 or 6).
        major: u8,
    },
    /// A "break" stop code outside an indefinite-length item, or in a
    /// definite-length array, map or tag (§3.2.1).
    UnexpectedBreak,
    /// An indefinite-length map ended after a key (odd number of items).
    MissingMapValue,
    /// A chunk of an indefinite-length string is not a definite-length
    /// string of the same major type (§3.2.3).
    InvalidChunk,
    /// Simple value encoded in two bytes with a value below 32 (§3.3).
    InvalidSimpleEncoding {
        /// The value byte.
        value: u8,
    },
    /// A length that does not fit this platform's `usize`.
    LengthTooLarge,
    /// Nesting deeper than the configured limit.
    DepthLimitExceeded {
        /// The configured limit.
        limit: usize,
    },
    /// A data item larger than the configured size limit.
    ItemTooLarge {
        /// The configured limit in bytes.
        limit: usize,
    },
    /// A text string (or chunk) that is not valid UTF-8 (§5.3.1).
    InvalidUtf8,
    /// A map with two equal keys (§5.3.1, §5.6.1).
    DuplicateMapKey,
    /// Tag content of an inadmissible type or value (§5.3.2).
    InvalidTagContent {
        /// The tag number.
        tag: u64,
        /// What is wrong.
        reason: &'static str,
    },
    /// The encoding is well-formed but not in the required serialization
    /// (preferred, §4.1, or deterministic, §4.2).
    NotPreferred {
        /// What is not preferred.
        reason: &'static str,
    },
    /// Map keys out of the required deterministic order (§4.2.1, §4.2.3).
    UnsortedMapKeys,
    /// An I/O error; [`source`](core::error::Error::source) has it.
    Io,
    /// A message from a `Serialize` or `Deserialize` implementation, or a
    /// serde type mismatch; see [`Error::message`].
    Message,
    /// Something this crate cannot represent or was asked not to do.
    Unsupported {
        /// What.
        reason: &'static str,
    },
    /// Invalid diagnostic notation (RFC 8949 §8).
    Syntax {
        /// What is wrong.
        reason: &'static str,
    },
    /// A JSON string holds an unpaired surrogate, which CBOR text strings
    /// cannot carry (RFC 8949 §6.2).
    LoneSurrogate {
        /// The unpaired code unit.
        code_unit: u16,
    },
    /// Two map keys would get the same name: converting to JSON, two CBOR
    /// keys convert to the same member name; converting from JSON with
    /// `LoneSurrogates::Replace`, two member names become the same text
    /// string. [`Error::message`] has the name.
    DuplicateJsonKey,
    /// A map key that the selected conversion cannot turn into a JSON name.
    UnsupportedKey,
    /// An integer that is not exactly representable as a JSON number (only
    /// with `ToJsonOptions::exact_integers`).
    InexactInteger,
}

#[derive(Debug, Clone)]
enum Detail {
    Message(String),
    #[cfg(feature = "std")]
    Io(alloc::sync::Arc<std::io::Error>),
}

/// Everything that can go wrong while decoding, encoding, validating or
/// converting.
///
/// [`kind`](Self::kind) says what; [`offset`](Self::offset) says where: the
/// byte offset from the start of the decoder's input (or stream). Errors
/// that come from converting an in-memory [`Value`](crate::Value) have no
/// offset.
///
/// ```
/// use utilify_cbor::{decode, ErrorKind};
///
/// let e = decode(&[0xa2, 0x01, 0x00, 0x01, 0x00]).unwrap_err();
/// assert_eq!(e.kind(), &ErrorKind::DuplicateMapKey);
/// assert_eq!(e.offset(), Some(3));
/// assert_eq!(e.to_string(), "duplicate map key at offset 3");
/// ```
#[derive(Clone)]
#[non_exhaustive]
pub struct Error(Box<Inner>);

/// Boxed so that `Result<T, Error>` stays small (the serde paths recurse).
#[derive(Clone)]
struct Inner {
    kind: ErrorKind,
    offset: Option<u64>,
    line_column: Option<(usize, usize)>,
    detail: Option<Detail>,
}

impl Error {
    /// An error of `kind` at byte `offset`.
    pub fn new(kind: ErrorKind, offset: u64) -> Self {
        Error(Box::new(Inner {
            kind,
            offset: Some(offset),
            line_column: None,
            detail: None,
        }))
    }

    /// An error of `kind` without a position.
    pub fn without_offset(kind: ErrorKind) -> Self {
        Error(Box::new(Inner {
            kind,
            offset: None,
            line_column: None,
            detail: None,
        }))
    }

    pub(crate) fn at(kind: ErrorKind, offset: usize) -> Self {
        Error::new(kind, offset as u64)
    }

    /// A [`ErrorKind::Message`] error.
    pub fn message_error(msg: impl Into<String>) -> Self {
        Error::without_offset(ErrorKind::Message).with_message(msg)
    }

    pub(crate) fn with_message(mut self, msg: impl Into<String>) -> Self {
        self.0.detail = Some(Detail::Message(msg.into()));
        self
    }

    pub(crate) fn with_line_column(mut self, line: usize, column: usize) -> Self {
        self.0.line_column = Some((line, column));
        self
    }

    /// Moves the offset by `base` (for items read from inside a larger
    /// input or a stream).
    pub(crate) fn shifted(mut self, base: u64) -> Self {
        if let Some(o) = self.0.offset.as_mut() {
            *o = o.saturating_add(base);
        }
        self
    }

    /// Sets the offset if the error has none.
    pub(crate) fn or_at(mut self, offset: u64) -> Self {
        if self.0.offset.is_none() {
            self.0.offset = Some(offset);
        }
        self
    }

    /// What went wrong.
    pub fn kind(&self) -> &ErrorKind {
        &self.0.kind
    }

    /// The byte offset the error refers to, if it has one.
    pub fn offset(&self) -> Option<u64> {
        self.0.offset
    }

    /// For diagnostic notation input: the 1-based line and column (in
    /// characters) of the error.
    pub fn line_column(&self) -> Option<(usize, usize)> {
        self.0.line_column
    }

    /// The message of an [`ErrorKind::Message`] error, or the colliding name
    /// of an [`ErrorKind::DuplicateJsonKey`] error.
    pub fn message(&self) -> Option<&str> {
        match &self.0.detail {
            Some(Detail::Message(m)) => Some(m),
            _ => None,
        }
    }

    /// Whether this is a well-formedness error (RFC 8949 Appendix F), as
    /// opposed to a validity, serialization or conversion error.
    pub fn is_well_formedness_error(&self) -> bool {
        matches!(
            self.0.kind,
            ErrorKind::UnexpectedEof
                | ErrorKind::TrailingData
                | ErrorKind::ReservedAdditionalInfo { .. }
                | ErrorKind::InvalidIndefiniteLength { .. }
                | ErrorKind::UnexpectedBreak
                | ErrorKind::MissingMapValue
                | ErrorKind::InvalidChunk
                | ErrorKind::InvalidSimpleEncoding { .. }
        )
    }

    /// Whether the input ended inside a data item (more input could make it
    /// complete).
    pub fn is_eof(&self) -> bool {
        self.0.kind == ErrorKind::UnexpectedEof
    }

    /// The I/O error, for [`ErrorKind::Io`].
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn io_error(&self) -> Option<&std::io::Error> {
        match &self.0.detail {
            Some(Detail::Io(e)) => Some(e),
            _ => None,
        }
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Error) -> bool {
        let detail_eq = match (&self.0.detail, &other.0.detail) {
            (None, None) => true,
            (Some(Detail::Message(a)), Some(Detail::Message(b))) => a == b,
            #[cfg(feature = "std")]
            (Some(Detail::Io(a)), Some(Detail::Io(b))) => {
                a.kind() == b.kind() && a.to_string() == b.to_string()
            }
            #[allow(unreachable_patterns)]
            _ => false,
        };
        self.0.kind == other.0.kind
            && self.0.offset == other.0.offset
            && self.0.line_column == other.0.line_column
            && detail_eq
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.0.kind);
        if let Some(o) = self.0.offset {
            d.field("offset", &o);
        }
        if let Some(lc) = self.0.line_column {
            d.field("line_column", &lc);
        }
        if let Some(detail) = &self.0.detail {
            match detail {
                Detail::Message(m) => d.field("message", m),
                #[cfg(feature = "std")]
                Detail::Io(e) => d.field("io", e),
            };
        }
        d.finish()
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::UnexpectedEof => f.write_str("unexpected end of input in data item"),
            ErrorKind::TrailingData => f.write_str("unexpected data after the data item"),
            ErrorKind::ReservedAdditionalInfo { byte } => write!(
                f,
                "reserved additional information {} in initial byte 0x{byte:02x}",
                byte & 0x1f
            ),
            ErrorKind::InvalidIndefiniteLength { major } => {
                write!(f, "indefinite length is not allowed for major type {major}")
            }
            ErrorKind::UnexpectedBreak => f.write_str("unexpected \"break\" stop code"),
            ErrorKind::MissingMapValue => f.write_str("map ended after a key without a value"),
            ErrorKind::InvalidChunk => f.write_str(
                "indefinite-length string chunk is not a definite-length string of the same type",
            ),
            ErrorKind::InvalidSimpleEncoding { value } => {
                write!(f, "simple value {value} must not use the two-byte encoding")
            }
            ErrorKind::LengthTooLarge => f.write_str("length too large for this platform"),
            ErrorKind::DepthLimitExceeded { limit } => {
                write!(f, "nesting deeper than {limit} levels")
            }
            ErrorKind::ItemTooLarge { limit } => {
                write!(f, "data item larger than the limit of {limit} bytes")
            }
            ErrorKind::InvalidUtf8 => f.write_str("text string is not valid UTF-8"),
            ErrorKind::DuplicateMapKey => f.write_str("duplicate map key"),
            ErrorKind::InvalidTagContent { tag, reason } => {
                write!(f, "invalid content for tag {tag}: {reason}")
            }
            ErrorKind::NotPreferred { reason } => {
                write!(f, "not in the required serialization: {reason}")
            }
            ErrorKind::UnsortedMapKeys => f.write_str("map keys are not in deterministic order"),
            ErrorKind::Io => f.write_str("I/O error"),
            ErrorKind::Message => f.write_str("serde error"),
            ErrorKind::Unsupported { reason } => write!(f, "unsupported: {reason}"),
            ErrorKind::Syntax { reason } => write!(f, "invalid diagnostic notation: {reason}"),
            ErrorKind::LoneSurrogate { code_unit } => write!(
                f,
                "string contains the unpaired surrogate U+{code_unit:04X}, which CBOR text cannot hold"
            ),
            ErrorKind::DuplicateJsonKey => f.write_str("two map keys convert to the same name"),
            ErrorKind::UnsupportedKey => {
                f.write_str("map key cannot be converted to a JSON member name")
            }
            ErrorKind::InexactInteger => {
                f.write_str("integer cannot be represented exactly as a JSON number")
            }
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.0.kind, &self.0.detail) {
            (ErrorKind::Message, Some(Detail::Message(m))) => f.write_str(m)?,
            (ErrorKind::DuplicateJsonKey, Some(Detail::Message(m))) => {
                write!(f, "two map keys convert to the same name {m:?}")?
            }
            #[cfg(feature = "std")]
            (ErrorKind::Io, Some(Detail::Io(e))) => write!(f, "I/O error: {e}")?,
            (kind, _) => fmt::Display::fmt(kind, f)?,
        }
        if let Some((line, column)) = self.0.line_column {
            write!(f, " at line {line}, column {column}")?;
        } else if let Some(o) = self.0.offset {
            write!(f, " at offset {o}")?;
        }
        Ok(())
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match &self.0.detail {
            #[cfg(feature = "std")]
            Some(Detail::Io(e)) => Some(&**e),
            _ => None,
        }
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Error::without_offset(kind)
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error(Box::new(Inner {
            kind: ErrorKind::Io,
            offset: None,
            line_column: None,
            detail: Some(Detail::Io(alloc::sync::Arc::new(e))),
        }))
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// I/O errors come back as they were (if not shared); everything else
    /// is `InvalidData` (or `UnexpectedEof`).
    fn from(e: Error) -> Self {
        if e.0.kind == ErrorKind::Io {
            if let Some(Detail::Io(arc)) = e.0.detail {
                return match alloc::sync::Arc::try_unwrap(arc) {
                    Ok(io) => io,
                    Err(arc) => std::io::Error::new(arc.kind(), arc.to_string()),
                };
            }
            return std::io::Error::other("I/O error");
        }
        let kind = if e.is_eof() {
            std::io::ErrorKind::UnexpectedEof
        } else {
            std::io::ErrorKind::InvalidData
        };
        std::io::Error::new(kind, e)
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::message_error(alloc::format!("{msg}"))
    }
}

#[cfg(feature = "serde")]
impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::message_error(alloc::format!("{msg}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;

    fn assert_traits<T: Send + Sync + 'static + Clone + PartialEq + core::error::Error>() {}

    #[test]
    fn error_traits() {
        assert_traits::<Error>();
    }
}
