//! Owned BER-TLV records, as produced by the stream readers and codecs.

use super::options::BerOptions;
use super::parse::Iter;
use super::tag::Tag;
use super::write::{encode_into, encoded_len};
use alloc::vec::Vec;

/// One top-level BER-TLV object with an owned value.
///
/// Produced by the stream readers ([`io::BerReader`](crate::io::BerReader)
/// and the async mirrors) with `V = Vec<u8>`, and by
/// [`BerCodec`](crate::codec::BerCodec) with `V = bytes::Bytes`; accepted
/// by the writers and encoders.
///
/// ```
/// use utilify_tlv::ber::{BerOptions, Record, Tag};
///
/// let rec = Record::new(Tag::from_raw(0x70).unwrap(), vec![0x5A, 0x01, 0x11]);
/// assert_eq!(rec.to_vec(), [0x70, 0x03, 0x5A, 0x01, 0x11]);
/// let pan = rec.children(&BerOptions::EMV).next().unwrap()?;
/// assert_eq!((pan.tag().raw(), pan.offset(), pan.value()), (0x5A, 0, &[0x11][..]));
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Record<V = Vec<u8>> {
    /// The tag.
    pub tag: Tag,
    /// The value bytes (for constructed objects, the encoded children).
    pub value: V,
    /// Offset of the first tag byte in the stream it was read from; `0` for
    /// records built with [`Record::new`].
    pub offset: u64,
}

impl<V> Record<V> {
    /// A record with offset 0.
    #[must_use]
    pub const fn new(tag: Tag, value: V) -> Self {
        Record {
            tag,
            value,
            offset: 0,
        }
    }

    /// Sets the offset.
    #[must_use]
    pub fn with_offset(mut self, offset: u64) -> Self {
        self.offset = offset;
        self
    }

    /// Converts the value storage (for example `Bytes` to `Vec<u8>`).
    #[must_use]
    pub fn map_value<W>(self, f: impl FnOnce(V) -> W) -> Record<W> {
        Record {
            tag: self.tag,
            value: f(self.value),
            offset: self.offset,
        }
    }
}

impl<V: AsRef<[u8]>> Record<V> {
    /// Whether the tag marks the object as constructed.
    #[must_use]
    pub fn is_constructed(&self) -> bool {
        self.tag.is_constructed()
    }

    /// The objects in the value of a constructed record, parsed on demand
    /// one level below the top (so padding inside templates follows
    /// [`BerOptions::padding_in_constructed`] and the depth limit counts
    /// the record). Offsets are relative to the start of the value. Empty
    /// for primitive records.
    #[must_use]
    pub fn children<'s>(&'s self, opts: &BerOptions) -> Iter<'s> {
        let value = if self.is_constructed() {
            self.value.as_ref()
        } else {
            &[]
        };
        Iter::nested(value, 1, opts)
    }

    /// Size of the encoded record.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        encoded_len(self.tag, self.value.as_ref().len())
    }

    /// Appends the encoded record (minimal length) to `out`.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        encode_into(self.tag, self.value.as_ref(), out);
    }

    /// The encoded record (minimal length).
    #[must_use]
    pub fn to_vec(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        self.encode_into(&mut out);
        out
    }
}

impl From<super::Tlv<'_>> for Record {
    fn from(tlv: super::Tlv<'_>) -> Self {
        tlv.to_record()
    }
}
