//! Zero-copy, lazy BER-TLV parsing: [`Tlv`] views and the sibling
//! iterator [`Iter`]. Works without `alloc`.

use super::header::{self, Step};
use super::options::BerOptions;
use super::tag::Tag;
use crate::error::{Error, ErrorKind};
use core::fmt;
use core::iter::FusedIterator;

/// One BER-TLV object, borrowed from the input.
///
/// Offsets are positions in the slice given to [`iter`] or
/// [`parse`](crate::ber::parse), whatever the depth.
#[derive(Clone, Copy)]
pub struct Tlv<'a> {
    input: &'a [u8],
    offset: usize,
    header_len: usize,
    value_end: usize,
    tag: Tag,
    depth: usize,
    opts: BerOptions,
}

impl<'a> Tlv<'a> {
    #[cfg(feature = "alloc")]
    pub(crate) fn from_parts(
        input: &'a [u8],
        offset: usize,
        header_len: usize,
        value_end: usize,
        tag: Tag,
        depth: usize,
        opts: BerOptions,
    ) -> Self {
        Tlv {
            input,
            offset,
            header_len,
            value_end,
            tag,
            depth,
            opts,
        }
    }

    /// The tag.
    #[must_use]
    pub fn tag(&self) -> Tag {
        self.tag
    }

    /// Offset of the first tag byte.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Offset of the first value byte.
    #[must_use]
    pub fn value_offset(&self) -> usize {
        self.offset + self.header_len
    }

    /// Size of the tag and length fields.
    #[must_use]
    pub fn header_len(&self) -> usize {
        self.header_len
    }

    /// The decoded length (number of value bytes).
    #[must_use]
    pub fn length(&self) -> usize {
        self.value_end - self.value_offset()
    }

    /// The value bytes (for constructed objects, the encoded children).
    #[must_use]
    pub fn value(&self) -> &'a [u8] {
        &self.input[self.value_offset()..self.value_end]
    }

    /// The whole encoded object (tag, length and value).
    #[must_use]
    pub fn raw(&self) -> &'a [u8] {
        &self.input[self.offset..self.value_end]
    }

    /// Number of enclosing constructed objects (0 for top-level objects).
    #[must_use]
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Whether the tag marks the object as constructed (X.690 §8.1.2.5).
    #[must_use]
    pub fn is_constructed(&self) -> bool {
        self.tag.is_constructed()
    }

    /// The options this object was parsed with.
    #[must_use]
    pub fn options(&self) -> &BerOptions {
        &self.opts
    }

    /// The objects in the value of a constructed object, parsed on demand
    /// with the same options (padding inside templates only with
    /// [`BerOptions::padding_in_constructed`]) and one level deeper, so
    /// [`BerOptions::max_depth`] applies. Empty for primitive objects.
    #[must_use]
    pub fn children(&self) -> Iter<'a> {
        let start = if self.is_constructed() {
            self.value_offset()
        } else {
            self.value_end
        };
        Iter {
            input: self.input,
            pos: start,
            end: self.value_end,
            depth: self.depth + 1,
            opts: self.opts,
            done: false,
        }
    }

    /// The first direct child with the given tag; an error if a child
    /// before it is malformed.
    pub fn find(&self, tag: Tag) -> Result<Option<Tlv<'a>>, Error> {
        for child in self.children() {
            let child = child?;
            if child.tag == tag {
                return Ok(Some(child));
            }
        }
        Ok(None)
    }

    /// An owned copy, with [`offset`](Self::offset) as the record offset.
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    #[must_use]
    pub fn to_record(&self) -> super::Record {
        super::Record {
            tag: self.tag,
            value: self.value().to_vec(),
            offset: self.offset as u64,
        }
    }
}

impl fmt::Debug for Tlv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tlv")
            .field("offset", &self.offset)
            .field("tag", &self.tag)
            .field("length", &self.length())
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

/// Reads the next object of a sibling sequence `input[*pos..end]` at
/// `depth`, skipping padding allowed there. Returns `None` at `end`. On
/// success `*pos` is past the object (its value is not descended into).
///
/// The single place where BER-TLV objects are recognised: the lazy
/// iterator, the tree parser, the validator, the stream readers and the
/// codecs all go through it or through [`header::step`] and
/// [`header::check`] in the same order.
pub(crate) fn next_object<'a>(
    input: &'a [u8],
    pos: &mut usize,
    end: usize,
    depth: usize,
    opts: &BerOptions,
) -> Option<Result<Tlv<'a>, Error>> {
    while *pos < end && opts.skips(input[*pos], depth) {
        *pos += 1;
    }
    if *pos >= end {
        return None;
    }
    let offset = *pos;
    let avail = &input[offset..end];
    let h = match header::step(avail, opts) {
        Ok(Step::Done(h)) => h,
        Ok(Step::Need { field, .. }) => {
            return Some(Err(Error::at(ErrorKind::UnexpectedEnd { field }, end)));
        }
        Err(e) => return Some(Err(e.shift(offset as u64))),
    };
    let len = match header::check(&h, depth, opts) {
        Ok(len) => len,
        Err(e) => return Some(Err(e.shift(offset as u64))),
    };
    let available = avail.len() - h.header_len;
    if len > available {
        return Some(Err(Error::at(
            ErrorKind::TruncatedValue {
                length: h.length,
                available: available as u64,
            },
            offset,
        )));
    }
    let value_end = offset + h.header_len + len;
    *pos = value_end;
    Some(Ok(Tlv {
        input,
        offset,
        header_len: h.header_len,
        value_end,
        tag: h.tag,
        depth,
        opts: *opts,
    }))
}

/// Iterator over sibling BER-TLV objects, borrowing the input.
///
/// Created by [`iter`] (top-level objects) and [`Tlv::children`]. Yields
/// each object without looking inside it; yields `Err` once and then stops
/// if the input is malformed.
#[derive(Debug, Clone)]
pub struct Iter<'a> {
    input: &'a [u8],
    pos: usize,
    end: usize,
    depth: usize,
    opts: BerOptions,
    done: bool,
}

impl<'a> Iter<'a> {
    /// Iterates over `value` as the children of a constructed object at
    /// `depth - 1` (offsets relative to `value`).
    #[cfg(feature = "alloc")]
    pub(crate) fn nested(value: &'a [u8], depth: usize, opts: &BerOptions) -> Self {
        Iter {
            input: value,
            pos: 0,
            end: value.len(),
            depth,
            opts: *opts,
            done: false,
        }
    }

    /// The bytes not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> &'a [u8] {
        &self.input[self.pos.min(self.end)..self.end]
    }
}

impl<'a> Iterator for Iter<'a> {
    type Item = Result<Tlv<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if let Err(e) = self.opts.validate() {
            self.done = true;
            return Some(Err(e));
        }
        let r = next_object(self.input, &mut self.pos, self.end, self.depth, &self.opts);
        match &r {
            None | Some(Err(_)) => self.done = true,
            Some(Ok(_)) => {}
        }
        r
    }
}

impl FusedIterator for Iter<'_> {}

/// Iterates over the top-level BER-TLV objects of `input`, lazily and
/// without allocating.
///
/// Only the objects yielded are checked; descend with [`Tlv::children`].
/// To check a whole input at once, use [`parse`](crate::ber::parse) or
/// [`validate`](crate::ber::validate).
///
/// ```
/// use utilify_tlv::ber::{self, BerOptions, Tag};
///
/// // EMV READ RECORD response: template 70 holding the PAN (5A) and expiry (5F24).
/// let record = [
///     0x70, 0x0D, 0x5A, 0x05, 0x47, 0x61, 0x73, 0x90, 0x01,
///     0x5F, 0x24, 0x03, 0x30, 0x12, 0x31, 0x00,
/// ];
/// let mut top = ber::iter(&record, &BerOptions::EMV);
/// let template = top.next().unwrap()?;
/// let expiry = template.find(Tag::from_raw(0x5F24).unwrap())?.unwrap();
/// assert_eq!(expiry.value(), [0x30, 0x12, 0x31]);
/// assert_eq!((expiry.offset(), expiry.depth()), (9, 1));
/// assert!(top.next().is_none()); // the trailing 00 is padding
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
#[must_use]
pub fn iter<'a>(input: &'a [u8], opts: &BerOptions) -> Iter<'a> {
    Iter {
        input,
        pos: 0,
        end: input.len(),
        depth: 0,
        opts: *opts,
        done: false,
    }
}
