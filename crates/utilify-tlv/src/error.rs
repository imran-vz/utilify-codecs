//! Error type shared by every parser, encoder and reader in this crate.

use core::fmt;

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Which part of a tag-length-value object an error refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Field {
    /// The tag (type) field.
    Tag,
    /// The length field.
    Length,
    /// The value field.
    Value,
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Field::Tag => "tag",
            Field::Length => "length",
            Field::Value => "value",
        })
    }
}

/// What went wrong; see [`Error::kind`].
///
/// The position of the problem is [`Error::offset`]; the documentation of
/// each variant says which byte it points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The options are inconsistent (for example a zero tag size).
    InvalidOptions(&'static str),
    /// The input (or the enclosing constructed object) ended inside a tag
    /// or length field. Offset: the byte that was expected.
    UnexpectedEnd {
        /// Field being read.
        field: Field,
    },
    /// The value field extends past the end of the input, of the stream or
    /// of the enclosing constructed object. Offset: the first tag byte of
    /// the object.
    TruncatedValue {
        /// Length announced by the length field.
        length: u64,
        /// Bytes actually available for the value.
        available: u64,
    },
    /// A BER-TLV tag is longer than
    /// [`BerOptions::max_tag_len`](crate::ber::BerOptions::max_tag_len).
    /// Offset: the first tag byte.
    TagTooLong {
        /// Configured maximum tag length in bytes.
        max: usize,
    },
    /// A BER-TLV tag is not in its shortest form (X.690 §8.1.2.4, ISO/IEC
    /// 7816-4 §5.2.2.1). Offset: the first tag byte.
    NonMinimalTag,
    /// A BER-TLV tag is universal tag number 0 (`00` or `20`), reserved for
    /// the encoding rules (X.680 §8.6). `00 00` is the end-of-contents
    /// marker of indefinite lengths (X.690 §8.1.5), which ISO/IEC 7816-4
    /// and EMV do not use; a `00` that is not padding is this error.
    /// Offset: the tag byte.
    ReservedTag,
    /// A BER-TLV tag starts with a byte the options forbid: `FF` without
    /// [`BerOptions::allow_ff_tags`](crate::ber::BerOptions::allow_ff_tags)
    /// (ISO/IEC 7816-4 §5.2.2.1). Offset: the tag byte.
    InvalidTagByte {
        /// The offending byte.
        byte: u8,
    },
    /// A BER length field (in BER-TLV, or a fixed-size TLV with
    /// [`LengthEncoding::Ber`](crate::fixed::LengthEncoding::Ber)) uses the
    /// indefinite form `80` (X.690 §8.1.3.6), which ISO/IEC 7816-4 and EMV
    /// do not allow. Offset: the length byte.
    IndefiniteLength,
    /// The first byte of a BER length field announces more subsequent
    /// bytes than allowed (for example `85`..`FE` with the default maximum
    /// of 4, or `82` for most tags under the EMV length limits), or is the
    /// reserved value `FF` (X.690 §8.1.3.5 c).
    /// Offset: the length byte.
    InvalidLength {
        /// The offending byte.
        byte: u8,
    },
    /// A long-form length that could have been shorter, rejected because
    /// minimal lengths were required. Offset: the first length byte.
    NonMinimalLength,
    /// A length does not fit in `usize` on this platform (BER-TLV), or a
    /// length field wider than 8 bytes holds a value that does not fit in
    /// `u64` (fixed-size TLV, [`ber::decode_length`](crate::ber::decode_length)).
    /// Offset: the first length byte.
    LengthOverflow,
    /// A fixed-size TLV tag field wider than 8 bytes holds a value that
    /// does not fit in `u64`. Offset: the first tag byte.
    TagOverflow,
    /// A fixed-size TLV length that counts the header is smaller than the
    /// header. Offset: the first tag byte.
    LengthTooSmall {
        /// The length read.
        length: u64,
        /// Size of the tag and length fields.
        header: usize,
    },
    /// A value is longer than the configured `max_value_len`. Offset: the
    /// first tag byte.
    ValueLimit {
        /// The announced value length.
        length: u64,
        /// The configured limit.
        limit: usize,
    },
    /// A record's encoded size (header and value) is over the codec's
    /// `BerCodec::max_frame_len` (feature `tokio-util`). Offset: the first
    /// tag byte.
    FrameLimit {
        /// The encoded size of the record.
        length: u64,
        /// The configured limit.
        limit: usize,
    },
    /// More consecutive padding bytes between records than the codec's
    /// `BerCodec::max_padding_run` allows (feature `tokio-util`). Offset: the first padding byte over the limit.
    PaddingLimit {
        /// The configured limit.
        limit: usize,
    },
    /// Constructed objects are nested deeper than the configured limit.
    /// Offset: the object that would exceed the limit.
    DepthLimit {
        /// Configured limit.
        limit: usize,
    },
    /// Encoding: a tag does not fit in the configured tag field.
    TagOutOfRange {
        /// The tag that could not be encoded.
        tag: u64,
    },
    /// Encoding: a value is too long for the configured length field.
    ValueTooLong {
        /// The value length that could not be encoded.
        length: usize,
    },
    /// Encoding: [`BerWriter::end`](crate::ber::BerWriter::end) called with
    /// no open constructed object, or
    /// [`BerWriter::finish`](crate::ber::BerWriter::finish) called with
    /// objects still open.
    Unbalanced,
    /// An I/O error from the underlying reader or writer; the
    /// [`std::io::Error`] is the [`source`](core::error::Error::source).
    /// Offset: the stream position at which it happened.
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    Io(std::io::ErrorKind),
}

/// An error from a parser, encoder, reader or writer.
///
/// Carries an [`ErrorKind`] and, for errors about input, the byte offset
/// (in the input slice, or in the stream for readers and codecs; never
/// relative to an enclosing constructed object).
///
/// Equality compares the kind and the offset.
#[derive(Clone)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    offset: Option<u64>,
    #[cfg(feature = "std")]
    io: Option<std::sync::Arc<std::io::Error>>,
}

impl Error {
    /// An error with no position.
    pub(crate) const fn new(kind: ErrorKind) -> Self {
        Error {
            kind,
            offset: None,
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// An error at a byte offset.
    pub(crate) fn at(kind: ErrorKind, offset: usize) -> Self {
        Error::at_u64(kind, offset as u64)
    }

    /// An error at a stream offset.
    pub(crate) const fn at_u64(kind: ErrorKind, offset: u64) -> Self {
        Error {
            kind,
            offset: Some(offset),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// The same error, with its offset moved by `by` (for errors found in a
    /// buffer that starts `by` bytes into a stream).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn shift(mut self, by: u64) -> Self {
        self.offset = self.offset.map(|o| o.saturating_add(by));
        self
    }

    /// The same error without an offset.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn without_offset(mut self) -> Self {
        self.offset = None;
        self
    }

    /// Wraps an I/O error that happened at stream position `offset`.
    #[cfg(feature = "std")]
    pub(crate) fn io(err: std::io::Error, offset: u64) -> Self {
        Error {
            kind: ErrorKind::Io(err.kind()),
            offset: Some(offset),
            io: Some(std::sync::Arc::new(err)),
        }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The byte offset the error refers to, if it is about input.
    #[must_use]
    pub const fn offset(&self) -> Option<u64> {
        self.offset
    }

    /// The wrapped I/O error, for [`ErrorKind::Io`].
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    #[must_use]
    pub fn io_error(&self) -> Option<&std::io::Error> {
        self.io.as_deref()
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.offset == other.offset
    }
}

impl Eq for Error {}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Error::new(kind)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.kind).field("offset", &self.offset);
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            d.field("io", io);
        }
        d.finish()
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::InvalidOptions(why) => write!(f, "invalid options: {why}"),
            ErrorKind::UnexpectedEnd { field } => {
                write!(f, "unexpected end of data in {field} field")
            }
            ErrorKind::TruncatedValue { length, available } => write!(
                f,
                "object has length {length} but only {available} bytes are available"
            ),
            ErrorKind::TagTooLong { max } => write!(f, "tag is longer than {max} bytes"),
            ErrorKind::NonMinimalTag => f.write_str("tag is not minimally encoded"),
            ErrorKind::ReservedTag => f.write_str("reserved tag (universal 0, end-of-contents)"),
            ErrorKind::InvalidTagByte { byte } => {
                write!(f, "tag may not start with 0x{byte:02X}")
            }
            ErrorKind::IndefiniteLength => f.write_str("indefinite length (0x80) is not supported"),
            ErrorKind::InvalidLength { byte } => write!(f, "invalid length byte 0x{byte:02X}"),
            ErrorKind::NonMinimalLength => f.write_str("length is not minimally encoded"),
            ErrorKind::LengthOverflow => f.write_str("length does not fit in memory"),
            ErrorKind::TagOverflow => f.write_str("tag does not fit in 64 bits"),
            ErrorKind::LengthTooSmall { length, header } => write!(
                f,
                "length {length} is smaller than the {header}-byte header it includes"
            ),
            ErrorKind::ValueLimit { length, limit } => {
                write!(f, "value of {length} bytes exceeds the limit of {limit}")
            }
            ErrorKind::FrameLimit { length, limit } => {
                write!(
                    f,
                    "record of {length} bytes exceeds the frame limit of {limit}"
                )
            }
            ErrorKind::PaddingLimit { limit } => {
                write!(f, "more than {limit} consecutive padding bytes")
            }
            ErrorKind::DepthLimit { limit } => {
                write!(f, "object exceeds the nesting limit of {limit}")
            }
            ErrorKind::TagOutOfRange { tag } => {
                write!(f, "tag 0x{tag:X} does not fit in the tag field")
            }
            ErrorKind::ValueTooLong { length } => write!(
                f,
                "value of {length} bytes does not fit in the length field"
            ),
            ErrorKind::Unbalanced => f.write_str("unbalanced begin/end of constructed objects"),
            #[cfg(feature = "std")]
            ErrorKind::Io(kind) => write!(f, "I/O error: {kind}"),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(feature = "std")]
        if let Some(io) = &self.io {
            write!(f, "I/O error: {io}")?;
            if let Some(offset) = self.offset {
                write!(f, " at offset {offset}")?;
            }
            return Ok(());
        }
        fmt::Display::fmt(&self.kind, f)?;
        if let Some(offset) = self.offset {
            write!(f, " at offset {offset}")?;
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
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl From<std::io::Error> for Error {
    /// Wraps an I/O error with no known position.
    fn from(err: std::io::Error) -> Self {
        Error {
            kind: ErrorKind::Io(err.kind()),
            offset: None,
            io: Some(std::sync::Arc::new(err)),
        }
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl From<Error> for std::io::Error {
    /// I/O errors keep their [`std::io::ErrorKind`]; format errors become
    /// [`std::io::ErrorKind::InvalidData`] (or `InvalidInput` for encoding
    /// and option errors), with the [`Error`] as the payload.
    fn from(err: Error) -> Self {
        let kind = match err.kind {
            ErrorKind::Io(kind) => kind,
            ErrorKind::InvalidOptions(_)
            | ErrorKind::TagOutOfRange { .. }
            | ErrorKind::ValueTooLong { .. }
            | ErrorKind::Unbalanced => std::io::ErrorKind::InvalidInput,
            ErrorKind::UnexpectedEnd { .. } | ErrorKind::TruncatedValue { .. } => {
                std::io::ErrorKind::UnexpectedEof
            }
            _ => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync + 'static>() {}

    #[test]
    fn error_is_send_sync() {
        assert_send_sync::<Error>();
    }
}
