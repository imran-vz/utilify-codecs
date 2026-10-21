//! Whole-input `std::io` helpers.
//!
//! Radix conversion cannot stream: every output symbol depends on every
//! input byte. These helpers read the whole input, bounded by
//! [`Options::max_input_len`], then convert it.

use std::io::{self, Read, Write};
use std::string::String;
use std::vec::Vec;

use crate::error::{Error, ErrorKind};
use crate::options::Options;

impl Options {
    /// Reads at most `max_input_len + 1` bytes, failing with
    /// [`ErrorKind::InputTooLong`] if there are more than `max_input_len`.
    fn read_limited<R: Read>(&self, reader: R) -> io::Result<Vec<u8>> {
        let limit = self.max_input_len();
        let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
        let mut buf = Vec::new();
        reader.take(cap).read_to_end(&mut buf)?;
        if buf.len() > limit {
            return Err(Error::at(ErrorKind::InputTooLong { limit }, limit).into());
        }
        Ok(buf)
    }

    /// Reads all of `reader` and encodes it, if the text fits in
    /// [`max_input_len`](Options::max_input_len), so that the decoder with
    /// the same options accepts the result.
    ///
    /// # Errors
    ///
    /// Errors of `reader`; as [`io::ErrorKind::InvalidData`] wrapping the
    /// crate's [`Error`]: [`ErrorKind::InputTooLong`] if the reader yields
    /// more than `max_input_len` bytes (no more than the limit plus one byte
    /// is read; such input always encodes longer than the limit, except
    /// leading zeros under [`LeadingZeros::Integer`](crate::LeadingZeros::Integer)),
    /// and [`ErrorKind::OutputTooLong`] if the text would exceed the limit.
    ///
    /// ```
    /// use utilify_base62::Options;
    /// let text = Options::new().encode_from_reader(&b"Hello"[..])?;
    /// assert_eq!(text, "5TP3P3v");
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn encode_from_reader<R: Read>(&self, reader: R) -> io::Result<String> {
        let data = self.read_limited(reader)?;
        Ok(self.encode_limited(&data)?)
    }

    /// Encodes `input` and writes the text to `writer`, if it fits in
    /// [`max_input_len`](Options::max_input_len), so that the decoder with
    /// the same options accepts it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::OutputTooLong`] (as [`io::ErrorKind::InvalidData`],
    /// before anything is written), and errors of `writer`.
    pub fn encode_to_writer<W: Write>(&self, input: &[u8], mut writer: W) -> io::Result<()> {
        writer.write_all(self.encode_limited(input)?.as_bytes())
    }

    /// Reads all of `reader` (at most [`max_input_len`](Options::max_input_len)
    /// bytes) and decodes it.
    ///
    /// # Errors
    ///
    /// Errors of `reader`; decoding errors (including
    /// [`ErrorKind::InputTooLong`]) as [`io::ErrorKind::InvalidData`]
    /// wrapping the crate's [`Error`], which `get_ref()` returns.
    ///
    /// ```
    /// use utilify_base62::{Error, ErrorKind, Options};
    ///
    /// let opts = Options::new().with_max_input_len(4);
    /// assert_eq!(opts.decode_from_reader(&b"48"[..])?, [1, 0]);
    /// let e = opts.decode_from_reader(&b"12345"[..]).unwrap_err();
    /// let inner = e.get_ref().and_then(|e| e.downcast_ref::<Error>());
    /// assert_eq!(inner.map(Error::kind), Some(ErrorKind::InputTooLong { limit: 4 }));
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn decode_from_reader<R: Read>(&self, reader: R) -> io::Result<Vec<u8>> {
        let data = self.read_limited(reader)?;
        Ok(self.decode(&data)?)
    }

    /// Decodes `input` and writes the bytes to `writer`.
    ///
    /// # Errors
    ///
    /// Decoding errors as [`io::ErrorKind::InvalidData`] (nothing is written
    /// then), and errors of `writer`.
    pub fn decode_to_writer<W: Write>(
        &self,
        input: impl AsRef<[u8]>,
        mut writer: W,
    ) -> io::Result<()> {
        writer.write_all(&self.decode(input)?)
    }
}
