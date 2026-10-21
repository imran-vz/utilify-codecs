//! The crate's error type.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

#[cfg(feature = "std")]
use alloc::sync::Arc;

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Which implicit reference table a reference points into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TableKind {
    /// The AMF 0 table of complex objects (AMF 0 §2.9).
    Amf0Object,
    /// The AMF 3 object table (AMF 3 §2.2).
    Amf3Object,
    /// The AMF 3 string table (AMF 3 §1.3.2).
    Amf3String,
    /// The AMF 3 traits table (AMF 3 §3.12).
    Amf3Traits,
}

impl fmt::Display for TableKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TableKind::Amf0Object => "AMF 0 object",
            TableKind::Amf3Object => "AMF 3 object",
            TableKind::Amf3String => "AMF 3 string",
            TableKind::Amf3Traits => "AMF 3 traits",
        })
    }
}

/// What went wrong; see [`Error::kind`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The input ended inside a value.
    UnexpectedEof,
    /// A type marker that the format does not define.
    UnknownMarker {
        /// The marker byte.
        marker: u8,
    },
    /// A type marker that is defined but reserved or not allowed here: the
    /// AMF 0 movieclip (0x04) and recordset (0x0E) markers, which are "not
    /// supported" (AMF 0 §2.6, §2.16), and an object-end marker (0x09)
    /// outside the end of an object (AMF 0 §2.11).
    UnsupportedMarker {
        /// The marker byte.
        marker: u8,
    },
    /// A string is not valid UTF-8 (AMF 0 §1.3.1, AMF 3 §1.3.2).
    InvalidUtf8,
    /// A reference to a table entry that does not exist (yet).
    InvalidReference {
        /// The table.
        table: TableKind,
        /// The index that was referenced.
        index: u32,
    },
    /// An AMF 3 object reference (AMF 3 §2.2) whose type marker differs
    /// from the marker of the value it points to, for example a date
    /// reference (0x08) to a byte array (0x0C).
    ReferenceTypeMismatch {
        /// The marker of the reference.
        marker: u8,
        /// The marker the referenced value was read with.
        target_marker: u8,
        /// The object-table index.
        index: u32,
    },
    /// A boolean flag byte (fixed-vector, weak-keys) other than 0 or 1
    /// (AMF 3 §3.15, §3.16).
    InvalidFlag {
        /// The byte.
        value: u8,
    },
    /// Values are nested deeper than the configured limit.
    DepthLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// Bytes follow the value (use a `decode_prefix` function to allow
    /// that).
    TrailingBytes,
    /// An externalizable AMF 3 object (AMF 3 §3.12) whose class is not
    /// registered: its body is in a private format, so it cannot be read.
    Externalizable {
        /// The class name.
        class_name: String,
    },
    /// A value cannot be encoded: a length or count is beyond what the
    /// format can express, a number cannot be represented, or a structure
    /// is inconsistent (for example an object with a different number of
    /// sealed values than sealed member names).
    Unencodable {
        /// What is wrong.
        reason: &'static str,
    },
    /// A JavaScript string with a lone surrogate cannot become UTF-8.
    LoneSurrogate {
        /// Index (in UTF-16 code units) of the lone surrogate.
        index: usize,
    },
    /// Expanding references (JSON conversion, serde) met a reference to an
    /// object that contains it.
    CyclicReference {
        /// The table.
        table: TableKind,
        /// The index of the object.
        index: u32,
    },
    /// Expanding references would produce more values than the configured
    /// limit (references can repeat large objects many times).
    ExpansionLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// Expanding references would produce more bytes of strings and keys
    /// than the configured limit (references can repeat long strings many
    /// times).
    StringExpansionLimitExceeded {
        /// The limit, in UTF-8 bytes.
        limit: usize,
    },
    /// A value took more decoding steps than
    /// [`DecodeOptions::max_value_nodes`](crate::DecodeOptions::max_value_nodes).
    NodeLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// A value would retain more bytes than
    /// [`DecodeOptions::max_value_bytes`](crate::DecodeOptions::max_value_bytes).
    ValueSizeLimitExceeded {
        /// The limit, in bytes.
        limit: usize,
    },
    /// An AMF packet (AMF 0 §4) with a version other than 0 or 3.
    UnsupportedVersion {
        /// The version field.
        version: u16,
    },
    /// An AMF packet header or message whose length field (AMF 0 §4) is
    /// neither the length of its value nor `0xFFFFFFFF` (unknown).
    LengthMismatch {
        /// The length field.
        declared: u32,
        /// The length of the value.
        actual: u64,
    },
    /// A message buffered whole (serde `from_reader`, async `deserialize`,
    /// `read_message`) is longer than
    /// [`DecodeOptions::max_message_len`](crate::DecodeOptions::max_message_len).
    MessageTooLong {
        /// The limit, in bytes.
        limit: usize,
    },
    /// An async writer holds a partly written value (an earlier write
    /// failed with an I/O error, or its future was dropped, after part of
    /// the value was accepted): only writing that same value again can
    /// complete the stream, so other writes and `flush` fail.
    PartialWrite,
    /// An I/O error from the reader or writer (see
    /// `std::error::Error::source` for the error itself).
    Io(IoErrorKind),
    /// A message from a serde `Serialize` or `Deserialize` implementation,
    /// or from an [`Externalizable`](crate::Externalizable) handler.
    Message(String),
    /// The JSON text given to an encoder could not be parsed.
    #[cfg(feature = "utilify-js-json")]
    #[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
    Json(utilify_js_json::Error),
}

/// The kind of an I/O error: `std::io::ErrorKind` with `std`.
#[cfg(feature = "std")]
pub type IoErrorKind = std::io::ErrorKind;

/// The kind of an I/O error (no I/O without `std`).
#[cfg(not(feature = "std"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoErrorKind {}

/// An error from decoding, encoding, converting or (de)serialising AMF.
///
/// [`kind`](Error::kind) says what went wrong; decoding errors carry the
/// byte [`offset`](Error::offset) (from the start of the input) of the
/// field that could not be read. I/O errors keep the original
/// `std::io::Error` as their `source` (with `std`).
#[derive(Clone)]
pub struct Error {
    inner: Box<Inner>,
}

#[derive(Clone)]
struct Inner {
    kind: ErrorKind,
    offset: Option<u64>,
    #[cfg(feature = "std")]
    io: Option<Arc<std::io::Error>>,
}

impl Error {
    /// An error of `kind`, without an offset.
    #[must_use]
    pub fn new(kind: ErrorKind) -> Error {
        Error {
            inner: Box::new(Inner {
                kind,
                offset: None,
                #[cfg(feature = "std")]
                io: None,
            }),
        }
    }

    /// An [`ErrorKind::Message`] error.
    #[must_use]
    pub fn message(msg: impl fmt::Display) -> Error {
        Error::new(ErrorKind::Message(alloc::format!("{msg}")))
    }

    /// The same error at byte `offset` of the input.
    #[must_use]
    pub fn with_offset(mut self, offset: u64) -> Error {
        self.inner.offset = Some(offset);
        self
    }

    pub(crate) fn at(kind: ErrorKind, offset: u64) -> Error {
        Error::new(kind).with_offset(offset)
    }

    pub(crate) fn unencodable(reason: &'static str) -> Error {
        Error::new(ErrorKind::Unencodable { reason })
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> &ErrorKind {
        &self.inner.kind
    }

    /// The byte offset in the input where a decoding error was detected.
    #[must_use]
    pub fn offset(&self) -> Option<u64> {
        self.inner.offset
    }

    /// Whether the input ended inside a value (more input could complete
    /// it).
    #[must_use]
    pub fn is_eof(&self) -> bool {
        matches!(self.inner.kind, ErrorKind::UnexpectedEof)
    }

    /// Whether this is an I/O error of the reader or writer.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(self.inner.kind, ErrorKind::Io(_))
    }

    #[cfg(feature = "std")]
    pub(crate) fn io(e: std::io::Error) -> Error {
        Error {
            inner: Box::new(Inner {
                kind: ErrorKind::Io(e.kind()),
                offset: None,
                io: Some(Arc::new(e)),
            }),
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.inner.kind);
        if let Some(o) = self.inner.offset {
            d.field("offset", &o);
        }
        #[cfg(feature = "std")]
        if let Some(io) = &self.inner.io {
            d.field("io", io);
        }
        d.finish()
    }
}

/// Errors are equal when their kinds and offsets are (for I/O errors, the
/// `std::io::ErrorKind`).
impl PartialEq for Error {
    fn eq(&self, other: &Error) -> bool {
        self.inner.kind == other.inner.kind && self.inner.offset == other.inner.offset
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Error::new(kind)
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::UnexpectedEof => f.write_str("unexpected end of input"),
            ErrorKind::UnknownMarker { marker } => write!(f, "unknown type marker 0x{marker:02X}"),
            ErrorKind::UnsupportedMarker { marker } => {
                write!(f, "type marker 0x{marker:02X} is not allowed here")
            }
            ErrorKind::InvalidUtf8 => f.write_str("invalid UTF-8"),
            ErrorKind::InvalidReference { table, index } => {
                write!(f, "reference to missing {table} table entry {index}")
            }
            ErrorKind::ReferenceTypeMismatch {
                marker,
                target_marker,
                index,
            } => write!(
                f,
                "reference with marker 0x{marker:02X} to AMF 3 object table entry {index}, \
                 which has marker 0x{target_marker:02X}"
            ),
            ErrorKind::InvalidFlag { value } => {
                write!(f, "flag byte 0x{value:02X} is neither 0 nor 1")
            }
            ErrorKind::DepthLimitExceeded { limit } => write!(f, "nesting deeper than {limit}"),
            ErrorKind::TrailingBytes => f.write_str("unexpected bytes after the value"),
            ErrorKind::Externalizable { class_name } => write!(
                f,
                "externalizable object of unregistered class {class_name:?}"
            ),
            ErrorKind::Unencodable { reason } => write!(f, "cannot encode: {reason}"),
            ErrorKind::LoneSurrogate { index } => write!(
                f,
                "lone surrogate at code unit {index} cannot be encoded as UTF-8"
            ),
            ErrorKind::CyclicReference { table, index } => {
                write!(f, "cyclic reference to {table} table entry {index}")
            }
            ErrorKind::ExpansionLimitExceeded { limit } => {
                write!(f, "expanding references would exceed {limit} values")
            }
            ErrorKind::StringExpansionLimitExceeded { limit } => write!(
                f,
                "expanding references would exceed {limit} bytes of strings"
            ),
            ErrorKind::NodeLimitExceeded { limit } => {
                write!(f, "value of more than {limit} decoding steps")
            }
            ErrorKind::ValueSizeLimitExceeded { limit } => {
                write!(f, "value larger than {limit} bytes")
            }
            ErrorKind::MessageTooLong { limit } => {
                write!(f, "message longer than {limit} bytes")
            }
            ErrorKind::PartialWrite => {
                f.write_str("an earlier value was only partly written; the stream is incomplete")
            }
            ErrorKind::UnsupportedVersion { version } => {
                write!(f, "AMF packet version {version} (expected 0 or 3)")
            }
            ErrorKind::LengthMismatch { declared, actual } => write!(
                f,
                "length field {declared} differs from the value's length {actual}"
            ),
            #[cfg(feature = "std")]
            ErrorKind::Io(kind) => write!(f, "I/O error: {kind}"),
            #[cfg(not(feature = "std"))]
            ErrorKind::Io(kind) => match *kind {},
            ErrorKind::Message(m) => f.write_str(m),
            #[cfg(feature = "utilify-js-json")]
            ErrorKind::Json(e) => write!(f, "invalid JSON: {e}"),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(feature = "std")]
        if let Some(io) = &self.inner.io {
            return write!(f, "I/O error: {io}");
        }
        fmt::Display::fmt(&self.inner.kind, f)?;
        match self.inner.offset {
            Some(o) => write!(f, " at offset {o}"),
            None => Ok(()),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(io) = &self.inner.io {
            return Some(&**io);
        }
        #[cfg(feature = "utilify-js-json")]
        if let ErrorKind::Json(e) = &self.inner.kind {
            return Some(e);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::io(e)
    }
}

/// I/O errors convert back to themselves; others become
/// [`std::io::ErrorKind::InvalidData`] (or `UnexpectedEof`) wrapping the
/// error.
#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    fn from(e: Error) -> Self {
        if let Some(io) = &e.inner.io {
            match Arc::try_unwrap(io.clone()) {
                Ok(io) => return io,
                Err(shared) => return std::io::Error::new(shared.kind(), e),
            }
        }
        let kind = if e.is_eof() {
            std::io::ErrorKind::UnexpectedEof
        } else {
            std::io::ErrorKind::InvalidData
        };
        std::io::Error::new(kind, e)
    }
}

#[cfg(feature = "utilify-js-json")]
impl From<utilify_js_json::Error> for Error {
    fn from(e: utilify_js_json::Error) -> Self {
        Error::new(ErrorKind::Json(e))
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::message(msg)
    }
}

#[cfg(feature = "serde")]
impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::message(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn errors_are_send_sync_static_and_small() {
        fn check<T: Send + Sync + 'static>() {}
        check::<Error>();
        assert_eq!(core::mem::size_of::<Error>(), core::mem::size_of::<usize>());
    }

    #[test]
    fn display_has_offset() {
        let e = Error::at(ErrorKind::UnknownMarker { marker: 0xFF }, 3);
        assert_eq!(e.to_string(), "unknown type marker 0xFF at offset 3");
        assert_eq!(e.offset(), Some(3));
    }

    #[cfg(feature = "std")]
    #[test]
    fn io_errors_round_trip() {
        use core::error::Error as _;
        let e = Error::from(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "x"));
        assert!(e.is_io());
        assert!(e.source().is_some());
        assert_eq!(e.kind(), &ErrorKind::Io(std::io::ErrorKind::BrokenPipe));
        let io: std::io::Error = e.into();
        assert_eq!(io.kind(), std::io::ErrorKind::BrokenPipe);
        let eof: std::io::Error = Error::at(ErrorKind::UnexpectedEof, 1).into();
        assert_eq!(eof.kind(), std::io::ErrorKind::UnexpectedEof);
    }
}
