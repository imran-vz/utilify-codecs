//! The crate's error type.

use core::fmt;

/// Result type of this crate.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// What went wrong. Returned by [`Error::kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The encoded data is empty (every COBS encoding is at least one byte,
    /// §III.B), or a stream holds an empty frame between two delimiters.
    Empty,
    /// A `0x00` byte appears inside the encoded data (§III.A, Table 1: zero
    /// is never a code byte and never appears in a code block).
    ZeroByte,
    /// The final code byte announces more data bytes than remain in the
    /// frame. [`Error::position`] is the offset of that code byte.
    Truncated {
        /// The code byte; it announces `code - 1` data bytes.
        code: u8,
        /// Data bytes actually remaining after the code byte.
        available: usize,
    },
    /// A frame does not end with the `0x00` delimiter: the slice APIs with
    /// [`Options::delimiter`] got input that does not end in `0x00`, or a
    /// stream ended in the middle of a frame.
    ///
    /// [`Options::delimiter`]: crate::Options::delimiter
    MissingDelimiter,
    /// The output slice or buffer is too small.
    OutputTooSmall {
        /// Bytes needed.
        required: usize,
        /// Bytes available.
        capacity: usize,
    },
    /// A frame is longer than [`Options::max_frame_len`] (or than the
    /// buffer of a [`FrameDecoder`]).
    ///
    /// [`Options::max_frame_len`]: crate::Options::max_frame_len
    /// [`FrameDecoder`]: crate::FrameDecoder
    FrameTooLong {
        /// The limit in decoded bytes.
        limit: usize,
    },
    /// The underlying reader or writer failed; [`Error::source`] holds the
    /// [`std::io::Error`].
    ///
    /// [`Error::source`]: core::error::Error::source
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    Io(std::io::ErrorKind),
}

/// A COBS encoding, decoding or I/O error.
///
/// Carries an [`ErrorKind`] and, where it applies, the byte offset of the
/// problem: into the encoded input for the slice APIs, or into the current
/// frame (not counting earlier frames) for the streaming APIs.
///
/// Two errors are equal when their kinds and positions are equal; the wrapped
/// `std::io::Error` of an I/O error is compared by its kind only.
#[derive(Debug, Clone)]
pub struct Error {
    kind: ErrorKind,
    position: Option<usize>,
    #[cfg(feature = "std")]
    source: Option<std::sync::Arc<std::io::Error>>,
}

impl Error {
    pub(crate) const fn new(kind: ErrorKind, position: Option<usize>) -> Self {
        Self {
            kind,
            position,
            #[cfg(feature = "std")]
            source: None,
        }
    }

    pub(crate) const fn at(kind: ErrorKind, position: usize) -> Self {
        Self::new(kind, Some(position))
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Byte offset of the problem, if it has one: into the input for the
    /// slice APIs, into the current frame for the streaming APIs.
    #[must_use]
    pub const fn position(&self) -> Option<usize> {
        self.position
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.position == other.position
    }
}

impl Eq for Error {}

impl core::hash::Hash for Error {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
        self.position.hash(state);
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            ErrorKind::Empty => f.write_str("COBS data is empty")?,
            ErrorKind::ZeroByte => f.write_str("zero byte in COBS data")?,
            ErrorKind::Truncated { code, available } => write!(
                f,
                "COBS code 0x{code:02X} needs {} data bytes but only {available} remain",
                (code as usize).saturating_sub(1)
            )?,
            ErrorKind::MissingDelimiter => {
                f.write_str("COBS frame does not end with a 0x00 delimiter")?;
            }
            ErrorKind::OutputTooSmall { required, capacity } => write!(
                f,
                "output buffer too small: {required} bytes required, {capacity} available"
            )?,
            ErrorKind::FrameTooLong { limit } => {
                write!(f, "COBS frame longer than the {limit}-byte limit")?;
            }
            #[cfg(feature = "std")]
            ErrorKind::Io(kind) => match &self.source {
                Some(e) => write!(f, "I/O error: {e}")?,
                None => write!(f, "I/O error: {kind}")?,
            },
        }
        match self.position {
            Some(p) => write!(f, " at offset {p}"),
            None => Ok(()),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(e) = &self.source {
            return Some(&**e);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self {
            kind: ErrorKind::Io(e.kind()),
            position: None,
            source: Some(std::sync::Arc::new(e)),
        }
    }
}

/// Converts back to an [`std::io::Error`]: I/O errors give back the wrapped
/// error (or a copy of its kind and message if the [`Error`] was cloned).
/// Other errors are wrapped: [`ErrorKind::MissingDelimiter`] with kind
/// `UnexpectedEof`, [`ErrorKind::OutputTooSmall`] with `InvalidInput`, and
/// the rest with `InvalidData`.
#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    fn from(e: Error) -> Self {
        use std::io::ErrorKind as K;
        let kind = match e.kind {
            ErrorKind::Io(k) => match e.source {
                Some(src) => {
                    return std::sync::Arc::try_unwrap(src).unwrap_or_else(|shared| {
                        std::io::Error::new(
                            shared.kind(),
                            std::string::ToString::to_string(&*shared),
                        )
                    });
                }
                None => k,
            },
            ErrorKind::MissingDelimiter => K::UnexpectedEof,
            ErrorKind::OutputTooSmall { .. } => K::InvalidInput,
            _ => K::InvalidData,
        };
        std::io::Error::new(kind, e)
    }
}
