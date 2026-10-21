//! BER-TLV encoding: single objects and the nested [`BerWriter`].

use super::header::{encode_length, length_size};
use super::tag::Tag;
use crate::error::{Error, ErrorKind};
use alloc::vec::Vec;

/// Encodes one object with a minimal length (X.690 §8.1.3).
///
/// The value is written as given, so this also encodes a constructed
/// object whose children are already encoded.
///
/// ```
/// use utilify_tlv::ber::{self, Tag};
///
/// let pan = ber::encode(Tag::from_raw(0x5A).unwrap(), &[0x47, 0x61]);
/// assert_eq!(pan, [0x5A, 0x02, 0x47, 0x61]);
/// ```
#[must_use]
pub fn encode(tag: Tag, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded_len(tag, value.len()));
    encode_into(tag, value, &mut out);
    out
}

/// As [`encode`], appending to `out`.
pub fn encode_into(tag: Tag, value: &[u8], out: &mut Vec<u8>) {
    out.reserve(encoded_len(tag, value.len()));
    out.extend_from_slice(&tag.to_bytes());
    out.extend_from_slice(&encode_length(value.len()));
    out.extend_from_slice(value);
}

/// Size of the encoding of an object with a `len`-byte value.
#[must_use]
pub const fn encoded_len(tag: Tag, len: usize) -> usize {
    tag.byte_len()
        .saturating_add(length_size(len))
        .saturating_add(len)
}

/// Builds a BER-TLV stream with minimal length encodings.
///
/// Runs in time linear in the output size, whatever the nesting depth: the
/// length of a constructed object is only known at [`end`](Self::end), so
/// the writer records it and inserts all such lengths in one pass in
/// [`finish`](Self::finish).
///
/// ```
/// use utilify_tlv::ber::{BerWriter, Tag};
///
/// let mut w = BerWriter::new();
/// w.begin(Tag::from_raw(0x70).unwrap());
/// w.primitive(Tag::from_raw(0x5A).unwrap(), &[0x12, 0x34]);
/// w.end()?;
/// assert_eq!(w.finish()?, [0x70, 0x04, 0x5A, 0x02, 0x12, 0x34]);
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BerWriter {
    /// Output without the length fields of constructed objects.
    buf: Vec<u8>,
    /// One entry per [`begin`](Self::begin), in order (so sorted by
    /// position): where the length field goes in `buf` and the value
    /// length, filled in by [`end`](Self::end).
    holes: Vec<(usize, usize)>,
    /// Open constructed objects: index into `holes` and the number of
    /// length-field bytes of already closed objects nested inside it.
    open: Vec<(usize, usize)>,
}

impl BerWriter {
    /// An empty writer.
    #[must_use]
    pub fn new() -> Self {
        BerWriter::default()
    }

    /// An empty writer with room for `capacity` bytes of output.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        BerWriter {
            buf: Vec::with_capacity(capacity),
            ..BerWriter::default()
        }
    }

    /// Appends a primitive object (or a constructed one whose value is
    /// already encoded).
    pub fn primitive(&mut self, tag: Tag, value: &[u8]) {
        encode_into(tag, value, &mut self.buf);
    }

    /// Appends raw bytes (for example padding, or objects encoded
    /// elsewhere).
    pub fn raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Opens a constructed object; close it with [`end`](Self::end).
    ///
    /// The tag is written as given; it normally has the constructed bit set
    /// ([`Tag::is_constructed`]).
    pub fn begin(&mut self, tag: Tag) {
        self.buf.extend_from_slice(&tag.to_bytes());
        self.open.push((self.holes.len(), 0));
        self.holes.push((self.buf.len(), 0));
    }

    /// Closes the innermost open constructed object.
    pub fn end(&mut self) -> Result<(), Error> {
        let (hole, nested) = self.open.pop().ok_or(Error::new(ErrorKind::Unbalanced))?;
        let start = self.holes[hole].0;
        let len = self.buf.len() - start + nested;
        self.holes[hole].1 = len;
        if let Some(parent) = self.open.last_mut() {
            parent.1 += nested + length_size(len);
        }
        Ok(())
    }

    /// Number of constructed objects currently open.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.open.len()
    }

    /// Returns the encoded bytes; fails if objects are still open.
    pub fn finish(self) -> Result<Vec<u8>, Error> {
        if !self.open.is_empty() {
            return Err(Error::new(ErrorKind::Unbalanced));
        }
        if self.holes.is_empty() {
            return Ok(self.buf);
        }
        let mut out = Vec::new();
        self.finish_into(&mut out)?;
        Ok(out)
    }

    /// As [`finish`](Self::finish), appending to `out` (unchanged on error).
    pub fn finish_into(self, out: &mut Vec<u8>) -> Result<(), Error> {
        if !self.open.is_empty() {
            return Err(Error::new(ErrorKind::Unbalanced));
        }
        let extra: usize = self.holes.iter().map(|&(_, len)| length_size(len)).sum();
        out.reserve(self.buf.len() + extra);
        let mut copied = 0;
        for &(at, len) in &self.holes {
            out.extend_from_slice(&self.buf[copied..at]);
            out.extend_from_slice(&encode_length(len));
            copied = at;
        }
        out.extend_from_slice(&self.buf[copied..]);
        Ok(())
    }
}
