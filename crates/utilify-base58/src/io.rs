//! `std::io` conveniences.
//!
//! Base58 is one big integer: the first output symbol depends on every input
//! byte, so nothing can be emitted before the whole input is known. These
//! functions therefore buffer the whole input (readers stop at
//! [`Limits::max_input_len`]) and write the whole output at once.

use std::io::{self, Read, Write};
use std::string::String;
use std::vec::Vec;

use core::fmt;

use crate::error::{DecodeError, EncodeError, EncodeErrorKind};
use crate::{Alphabet, Limits};

/// What went wrong in an I/O function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IoErrorKind {
    /// Reading or writing failed; see [`IoError::io_error`].
    Io,
    /// The input is not valid Base58; see [`IoError::decode_error`].
    Decode,
    /// The input could not be encoded (limit exceeded); see
    /// [`IoError::encode_error`].
    Encode,
}

/// Error from the `std::io` functions: an I/O failure, or a decode or encode
/// error with its position. The wrapped error is the [`source`](std::error::Error::source).
#[derive(Debug)]
pub struct IoError {
    repr: Repr,
}

#[derive(Debug)]
enum Repr {
    Io(io::Error),
    Decode(DecodeError),
    Encode(EncodeError),
}

impl IoError {
    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> IoErrorKind {
        match self.repr {
            Repr::Io(_) => IoErrorKind::Io,
            Repr::Decode(_) => IoErrorKind::Decode,
            Repr::Encode(_) => IoErrorKind::Encode,
        }
    }

    /// The I/O error, if reading or writing failed.
    #[must_use]
    pub fn io_error(&self) -> Option<&io::Error> {
        match &self.repr {
            Repr::Io(e) => Some(e),
            _ => None,
        }
    }

    /// The decode error, if the input was invalid.
    #[must_use]
    pub fn decode_error(&self) -> Option<&DecodeError> {
        match &self.repr {
            Repr::Decode(e) => Some(e),
            _ => None,
        }
    }

    /// The encode error, if the input could not be encoded.
    #[must_use]
    pub fn encode_error(&self) -> Option<&EncodeError> {
        match &self.repr {
            Repr::Encode(e) => Some(e),
            _ => None,
        }
    }

    /// Converts into a [`std::io::Error`]: the I/O error itself, or an
    /// [`InvalidData`](io::ErrorKind::InvalidData) error wrapping the decode
    /// or encode error.
    #[must_use]
    pub fn into_io_error(self) -> io::Error {
        match self.repr {
            Repr::Io(e) => e,
            Repr::Decode(e) => io::Error::new(io::ErrorKind::InvalidData, e),
            Repr::Encode(e) => io::Error::new(io::ErrorKind::InvalidData, e),
        }
    }
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.repr {
            Repr::Io(e) => write!(f, "I/O error: {e}"),
            Repr::Decode(e) => e.fmt(f),
            Repr::Encode(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for IoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.repr {
            Repr::Io(e) => Some(e),
            Repr::Decode(e) => Some(e),
            Repr::Encode(e) => Some(e),
        }
    }
}

impl From<io::Error> for IoError {
    fn from(e: io::Error) -> Self {
        Self { repr: Repr::Io(e) }
    }
}

impl From<DecodeError> for IoError {
    fn from(e: DecodeError) -> Self {
        Self {
            repr: Repr::Decode(e),
        }
    }
}

impl From<EncodeError> for IoError {
    fn from(e: EncodeError) -> Self {
        Self {
            repr: Repr::Encode(e),
        }
    }
}

impl From<IoError> for io::Error {
    fn from(e: IoError) -> Self {
        e.into_io_error()
    }
}

impl From<DecodeError> for io::Error {
    /// An [`InvalidData`](io::ErrorKind::InvalidData) error.
    fn from(e: DecodeError) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, e)
    }
}

impl From<EncodeError> for io::Error {
    /// An [`InvalidData`](io::ErrorKind::InvalidData) error.
    fn from(e: EncodeError) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, e)
    }
}

/// Reads all of `reader`, failing once more than `limit` bytes arrive (at
/// most `limit + 1` bytes are buffered).
fn read_limited<R: Read>(reader: R, limit: usize) -> Result<Result<Vec<u8>, usize>, io::Error> {
    let mut buf = Vec::new();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    reader.take(cap).read_to_end(&mut buf)?;
    if buf.len() > limit {
        Ok(Err(limit))
    } else {
        Ok(Ok(buf))
    }
}

impl Alphabet {
    /// Encodes `bytes` and writes the text to `writer` with one
    /// `write_all`. Returns the number of bytes written.
    pub fn encode_to_writer<W: Write>(
        &self,
        bytes: &[u8],
        mut writer: W,
    ) -> Result<usize, IoError> {
        let text = self.encode(bytes);
        writer.write_all(text.as_bytes())?;
        Ok(text.len())
    }

    /// Decodes `input` and writes the bytes to `writer` with one
    /// `write_all`. Returns the number of bytes written. Nothing is written
    /// if the input is invalid.
    pub fn decode_to_writer<W: Write>(
        &self,
        input: impl AsRef<[u8]>,
        mut writer: W,
    ) -> Result<usize, IoError> {
        let bytes = self.decode(input)?;
        writer.write_all(&bytes)?;
        Ok(bytes.len())
    }

    /// Reads all of `reader` (at most `limits.max_input_len()` bytes) and
    /// encodes it.
    ///
    /// ```
    /// use utilify_base58::{Alphabet, Limits};
    ///
    /// let text = Alphabet::BITCOIN.encode_from_reader(&b"Hello World!"[..], Limits::DEFAULT)?;
    /// assert_eq!(text, "2NEpo7TZRRrLZSi2U");
    /// # Ok::<(), utilify_base58::IoError>(())
    /// ```
    pub fn encode_from_reader<R: Read>(
        &self,
        reader: R,
        limits: Limits,
    ) -> Result<String, IoError> {
        match read_limited(reader, limits.max_input_len())? {
            Ok(bytes) => Ok(self.encode(&bytes)),
            Err(limit) => Err(EncodeError::new(EncodeErrorKind::InputTooLong { limit }).into()),
        }
    }

    /// Reads all of `reader` (at most `limits.max_input_len()` bytes) and
    /// decodes it strictly, like [`decode`](Self::decode); positions in
    /// errors are offsets in the stream.
    ///
    /// ```
    /// use utilify_base58::{Alphabet, IoErrorKind, Limits};
    ///
    /// let bytes = Alphabet::BITCOIN.decode_from_reader(&b"11233QC4"[..], Limits::DEFAULT)?;
    /// assert_eq!(bytes, [0, 0, 0x28, 0x7f, 0xb4, 0xcd]);
    ///
    /// let tight = Limits::new().with_max_input_len(4);
    /// let err = Alphabet::BITCOIN.decode_from_reader(&b"11233QC4"[..], tight).unwrap_err();
    /// assert_eq!(err.kind(), IoErrorKind::Decode);
    /// # Ok::<(), utilify_base58::IoError>(())
    /// ```
    pub fn decode_from_reader<R: Read>(
        &self,
        reader: R,
        limits: Limits,
    ) -> Result<Vec<u8>, IoError> {
        match read_limited(reader, limits.max_input_len())? {
            Ok(text) => Ok(self.decode(&text)?),
            Err(limit) => Err(DecodeError::too_long(limit).into()),
        }
    }
}
