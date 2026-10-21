//! The crate's error type.

use core::fmt;

#[cfg(feature = "alloc")]
use alloc::boxed::Box;
#[cfg(feature = "std")]
use alloc::sync::Arc;

/// What went wrong. Returned by [`Error::kind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The input ended inside an element (identifier, length or contents),
    /// or was empty where an element was required.
    UnexpectedEnd,
    /// Input remained after the element(s) that were asked for.
    TrailingData,
    /// Malformed identifier octets (X.690 8.1.2).
    InvalidTag,
    /// Malformed length octets (X.690 8.1.3), or an element that extends
    /// past the end of its parent.
    InvalidLength,
    /// Contents that are not a valid encoding of the element's type under
    /// the basic rules (X.690 clause 8).
    InvalidValue,
    /// An encoding that BER allows but the selected canonical rules forbid
    /// (CER, X.690 clauses 9 and 11; DER, clauses 10 and 11).
    NotCanonical,
    /// Nesting deeper than [`DecodeOptions::max_depth`](crate::DecodeOptions)
    /// or [`EncodeOptions::max_depth`](crate::EncodeOptions).
    DepthLimit,
    /// A buffer or element limit was exceeded
    /// ([`DecodeOptions::max_buffered_len`](crate::DecodeOptions),
    /// [`DecodeOptions::max_element_len`](crate::DecodeOptions)).
    LengthLimit,
    /// A valid element of a different type than the one asked for (typed
    /// decoding and serde).
    UnexpectedTag,
    /// The value given to the encoder cannot be encoded (for example a
    /// PrintableString with a character outside its repertoire).
    InvalidInput,
    /// The operation is not supported (for example a serde map).
    Unsupported,
    /// A custom message from a `Serialize` / `Deserialize` implementation.
    Message,
    /// An I/O error from the underlying reader or writer; see
    /// [`core::error::Error::source`].
    Io,
}

impl ErrorKind {
    fn as_str(self) -> &'static str {
        match self {
            ErrorKind::UnexpectedEnd => "unexpected end of input",
            ErrorKind::TrailingData => "trailing data",
            ErrorKind::InvalidTag => "invalid tag",
            ErrorKind::InvalidLength => "invalid length",
            ErrorKind::InvalidValue => "invalid value",
            ErrorKind::NotCanonical => "not canonical",
            ErrorKind::DepthLimit => "nesting limit exceeded",
            ErrorKind::LengthLimit => "length limit exceeded",
            ErrorKind::UnexpectedTag => "unexpected tag",
            ErrorKind::InvalidInput => "invalid input",
            ErrorKind::Unsupported => "unsupported",
            ErrorKind::Message => "error",
            ErrorKind::Io => "I/O error",
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Reason {
    Static(&'static str),
    #[cfg(feature = "alloc")]
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    Owned(Box<str>),
}

/// Every error this crate returns.
///
/// [`kind`](Error::kind) says what went wrong, [`offset`](Error::offset)
/// where (the byte offset in the input, counted from the start of the
/// stream for the streaming readers), and [`reason`](Error::reason) which
/// rule was broken, citing the X.690 clause.
///
/// `PartialEq` compares kind, offset and reason; for I/O errors it compares
/// the [`std::io::ErrorKind`] of the wrapped error.
#[derive(Clone)]
pub struct Error {
    kind: ErrorKind,
    offset: Option<u64>,
    reason: Reason,
    #[cfg(feature = "std")]
    io: Option<Arc<std::io::Error>>,
}

/// `Result` with [`Error`] as the default error type.
pub type Result<T, E = Error> = core::result::Result<T, E>;

impl Error {
    pub(crate) const fn new(kind: ErrorKind, offset: Option<u64>, reason: &'static str) -> Error {
        Error {
            kind,
            offset,
            reason: Reason::Static(reason),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    pub(crate) const fn at(kind: ErrorKind, offset: u64, reason: &'static str) -> Error {
        Error::new(kind, Some(offset), reason)
    }

    #[cfg(feature = "alloc")]
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    pub(crate) fn message(
        kind: ErrorKind,
        offset: Option<u64>,
        text: alloc::string::String,
    ) -> Error {
        Error {
            kind,
            offset,
            reason: Reason::Owned(text.into_boxed_str()),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    #[cfg(feature = "std")]
    pub(crate) fn io(err: std::io::Error, offset: Option<u64>) -> Error {
        Error {
            kind: ErrorKind::Io,
            offset,
            reason: Reason::Static("I/O error"),
            io: Some(Arc::new(err)),
        }
    }

    /// The category of the error.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The byte offset where the problem was found, if the error refers to
    /// a place in the input.
    #[must_use]
    pub fn offset(&self) -> Option<u64> {
        self.offset
    }

    /// The rule that was broken or other detail, usually citing a clause of
    /// X.690.
    #[must_use]
    pub fn reason(&self) -> &str {
        match &self.reason {
            Reason::Static(s) => s,
            #[cfg(feature = "alloc")]
            Reason::Owned(s) => s,
        }
    }

    /// The same error at another offset (used when a check is run on a
    /// value whose position is known to the caller).
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    pub(crate) fn with_offset(mut self, offset: u64) -> Error {
        self.offset = Some(offset);
        self
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Error) -> bool {
        #[cfg(feature = "std")]
        {
            let a = self.io.as_ref().map(|e| e.kind());
            let b = other.io.as_ref().map(|e| e.kind());
            if a != b {
                return false;
            }
        }
        self.kind == other.kind && self.offset == other.offset && self.reason == other.reason
    }
}

impl Eq for Error {}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.kind)
            .field("offset", &self.offset)
            .field("reason", &self.reason());
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            d.field("io", io);
        }
        d.finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.as_str())?;
        if let Some(offset) = self.offset {
            write!(f, " at offset {offset}")?;
        }
        let reason = self.reason();
        if !reason.is_empty() && reason != self.kind.as_str() {
            write!(f, ": {reason}")?;
        }
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            write!(f, ": {io}")?;
        }
        Ok(())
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
    fn from(err: std::io::Error) -> Error {
        Error::io(err, None)
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// I/O errors are unwrapped (when not shared); everything else becomes
    /// [`std::io::ErrorKind::InvalidData`] (or `UnexpectedEof` for
    /// [`ErrorKind::UnexpectedEnd`]) with the error as its payload.
    fn from(mut err: Error) -> std::io::Error {
        if let Some(io) = err.io.take() {
            match Arc::try_unwrap(io) {
                Ok(io) => return io,
                Err(shared) => {
                    let kind = shared.kind();
                    err.io = Some(shared);
                    return std::io::Error::new(kind, err);
                }
            }
        }
        let kind = match err.kind {
            ErrorKind::UnexpectedEnd => std::io::ErrorKind::UnexpectedEof,
            ErrorKind::Io => std::io::ErrorKind::Other,
            _ => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, err)
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error {
        Error::message(ErrorKind::Message, None, alloc::format!("{msg}"))
    }
}

#[cfg(feature = "serde")]
impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error {
        Error::message(ErrorKind::Message, None, alloc::format!("{msg}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_traits<T: Send + Sync + 'static + Clone + core::error::Error>() {}

    #[test]
    fn traits() {
        assert_traits::<Error>();
    }

    #[cfg(feature = "alloc")]
    #[test]
    fn display() {
        use alloc::string::ToString;
        let e = Error::at(ErrorKind::NotCanonical, 4, "indefinite length (10.1)");
        assert_eq!(
            e.to_string(),
            "not canonical at offset 4: indefinite length (10.1)"
        );
    }
}
