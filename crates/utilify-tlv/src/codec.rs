//! [`tokio_util::codec`] support: TLV record streams as `FramedRead` /
//! `FramedWrite` / `Framed` items.
//!
//! The decoders apply exactly the checks of [`ber::parse`] and
//! [`fixed::parse`] to each top-level record, with stream offsets in
//! errors, and split each value off the read buffer without copying
//! ([`Bytes`]). The decoders never reserve buffer space: the read buffer
//! grows only as the framing layer (`FramedRead`) receives data, and a
//! partial record is kept only after its header passed the checks, so it
//! is at most one header plus `max_value_len` bytes.
//!
//! A [`Decoder`] or [`Encoder`] call is synchronous and cannot yield, so
//! each call processes at most one record, in one step: the decoder skips
//! padding (at most [`BerCodec::max_padding_run`] bytes), parses one header
//! and, with [`BerOptions::parse_constructed`], checks every nested object
//! of a constructed value; the encoder does the same check before writing.
//! That work is linear in the record, so [`BerCodec`] bounds the encoded
//! size of a record by [`BerCodec::max_frame_len`] (default
//! [`DEFAULT_MAX_FRAME_LEN`], 1 MiB, a few milliseconds of checking at
//! worst in a release build), in addition to the options'
//! `max_value_len`. To accept larger records without checking them in the
//! codec, use the frame-only [`BerCodec::frame_only`], which only frames
//! (constant work per record) and yields the raw value bytes, and check
//! them elsewhere (for example in `spawn_blocking`). [`FixedCodec`] does
//! constant work per record (values are not interpreted).
//!
//! ```
//! use futures_util::{SinkExt, StreamExt};
//! use tokio_util::codec::{FramedRead, FramedWrite};
//! use utilify_tlv::ber::{BerOptions, Record, Tag};
//! use utilify_tlv::codec::BerCodec;
//!
//! # tokio_test::block_on(async {
//! let mut out = FramedWrite::new(Vec::new(), BerCodec::new(&BerOptions::EMV));
//! out.send((Tag::from_raw(0x5A).unwrap(), &[0x47, 0x61][..])).await?;
//! out.send(Record::new(Tag::from_raw(0x9F36).unwrap(), vec![0x00, 0x01])).await?;
//! let bytes = out.into_inner();
//!
//! let mut records = FramedRead::new(&bytes[..], BerCodec::new(&BerOptions::EMV));
//! let pan = records.next().await.unwrap()?;
//! assert_eq!(&pan.value[..], [0x47, 0x61]);
//! let atc = records.next().await.unwrap()?;
//! assert_eq!((atc.tag.to_string().as_str(), atc.offset), ("9F36", 4));
//! assert!(records.next().await.is_none());
//! # Ok::<(), utilify_tlv::Error>(())
//! # }).unwrap();
//! ```

use crate::ber::{self, BerOptions, Record, Step, Tag};
use crate::error::{Error, ErrorKind};
use crate::fixed::{self, FixedOptions};
use crate::io::ber_header;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

/// A [`Decoder`] and [`Encoder`] for top-level BER-TLV records.
///
/// Decodes to [`Record<Bytes>`](Record); encodes [`Record<V>`](Record) and
/// `(Tag, V)` for any `V: AsRef<[u8]>`, with minimal lengths, after checking
/// that the decoder would accept the record under the same options (the
/// destination is untouched on error).
///
/// Decoding errors are final: once `decode` or `decode_eof` has returned an
/// error, every later call returns the same error.
///
/// # Limits
///
/// Each `decode` / `encode` call handles at most one record, in one step
/// (see the [module docs](self)). Records whose encoded size (header and
/// value) is over [`max_frame_len`](Self::max_frame_len) (default
/// [`DEFAULT_MAX_FRAME_LEN`], 1 MiB) are an [`ErrorKind::FrameLimit`]
/// error when decoding and are refused when encoding, so per-call work
/// stays at a few milliseconds by default; `max_value_len` from the options
/// applies too. [`frame_only`](Self::frame_only) builds a codec that does
/// constant work per record whatever its size.
///
/// # Fairness
///
/// A [`Decoder`] cannot return `Pending`, so while it skips padding
/// `FramedRead` keeps reading for as long as the reader is ready. Tokio's
/// own I/O types take part in tokio's cooperative budget and yield; a
/// custom always-ready reader does not. To bound the work per frame, a run
/// of more than [`max_padding_run`](Self::max_padding_run) padding bytes
/// (default [`DEFAULT_MAX_PADDING_RUN`], 64 KiB) is an
/// [`ErrorKind::PaddingLimit`] error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BerCodec {
    opts: BerOptions,
    pos: u64,
    padding_run: usize,
    max_padding_run: usize,
    max_frame_len: usize,
    failed: Option<Error>,
}

/// Default [`BerCodec::max_padding_run`]: 64 KiB.
pub const DEFAULT_MAX_PADDING_RUN: usize = 64 * 1024;

/// Default [`BerCodec::max_frame_len`]: 1 MiB, the encoded size of the
/// largest record a codec call checks in one step. Checking the nested
/// objects of a constructed value of this size, the worst case, takes a
/// few milliseconds in a release build.
pub const DEFAULT_MAX_FRAME_LEN: usize = 1024 * 1024;

impl Default for BerCodec {
    fn default() -> Self {
        BerCodec::new(&BerOptions::default())
    }
}

impl BerCodec {
    /// A codec with the given options, accepting records of at most
    /// [`DEFAULT_MAX_FRAME_LEN`] bytes (see [Limits](Self#limits)).
    #[must_use]
    pub fn new(opts: &BerOptions) -> Self {
        BerCodec {
            opts: *opts,
            pos: 0,
            padding_run: 0,
            max_padding_run: DEFAULT_MAX_PADDING_RUN,
            max_frame_len: DEFAULT_MAX_FRAME_LEN,
            failed: None,
        }
    }

    /// A frame-only codec: it frames top-level records (padding, header,
    /// limits) without checking the nested objects of constructed values,
    /// whose raw bytes it yields as the record value. Decoding then does
    /// constant framing work per call apart from skipping padding (encoding
    /// still copies the value, linear in its length), so there is no frame
    /// limit beyond the options' `max_value_len`.
    ///
    /// The same as `BerCodec::new(&opts.parse_constructed(false))
    /// .max_frame_len(usize::MAX)`. Check a record later (for example in
    /// `spawn_blocking`) with [`ber::validate`] on
    /// [`Record::to_vec`], or walk it lazily with [`Record::children`];
    /// the encoder likewise does not check nested objects.
    ///
    /// ```
    /// use bytes::BytesMut;
    /// use tokio_util::codec::Decoder;
    /// use utilify_tlv::ber::{self, BerOptions};
    /// use utilify_tlv::codec::BerCodec;
    ///
    /// let mut codec = BerCodec::frame_only(&BerOptions::STRICT);
    /// let mut buf = BytesMut::from(&[0x70, 0x02, 0x5A, 0x05][..]); // truncated child
    /// let rec = codec.decode(&mut buf)?.unwrap();
    /// assert_eq!(&rec.value[..], [0x5A, 0x05]);
    /// assert!(ber::validate(&rec.to_vec(), &BerOptions::STRICT).is_err());
    /// # Ok::<(), utilify_tlv::Error>(())
    /// ```
    #[must_use]
    pub fn frame_only(opts: &BerOptions) -> Self {
        BerCodec::new(&opts.parse_constructed(false)).max_frame_len(usize::MAX)
    }

    /// Sets the largest encoded record (header and value) accepted when
    /// decoding and produced when encoding (see [Limits](Self#limits)).
    /// The work of one call grows linearly with it when constructed values
    /// are checked.
    #[must_use]
    pub fn max_frame_len(mut self, n: usize) -> Self {
        self.max_frame_len = n;
        self
    }

    /// The frame limit (see [`max_frame_len`](Self::max_frame_len)).
    #[must_use]
    pub fn frame_limit(&self) -> usize {
        self.max_frame_len
    }

    fn check_frame(&self, total: u64) -> Result<(), Error> {
        if total > self.max_frame_len as u64 {
            return Err(Error::new(ErrorKind::FrameLimit {
                length: total,
                limit: self.max_frame_len,
            }));
        }
        Ok(())
    }

    /// Sets the longest run of padding bytes accepted between records
    /// (see [Fairness](Self#fairness)). Padding inside templates is part of
    /// a record and not counted.
    #[must_use]
    pub fn max_padding_run(mut self, n: usize) -> Self {
        self.max_padding_run = n;
        self
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> &BerOptions {
        &self.opts
    }

    /// Stream offset of the next byte to decode (bytes consumed so far).
    #[must_use]
    pub fn position(&self) -> u64 {
        self.pos
    }

    fn skip_padding(&mut self, src: &mut BytesMut) -> Result<(), Error> {
        let allowed = self.max_padding_run.saturating_sub(self.padding_run);
        // Scan at most one byte past the allowance.
        let n = src
            .iter()
            .take(allowed.saturating_add(1))
            .take_while(|&&b| self.opts.skips(b, 0))
            .count();
        if n > allowed {
            src.advance(allowed);
            self.pos += allowed as u64;
            return Err(Error::at_u64(
                ErrorKind::PaddingLimit {
                    limit: self.max_padding_run,
                },
                self.pos,
            ));
        }
        src.advance(n);
        self.pos += n as u64;
        self.padding_run += n;
        if !src.is_empty() {
            self.padding_run = 0;
        }
        Ok(())
    }
}

impl Decoder for BerCodec {
    type Item = Record<Bytes>;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Record<Bytes>>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let r = self.decode_inner(src);
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        r
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Record<Bytes>>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let r = self.decode_eof_inner(src);
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        r
    }
}

impl BerCodec {
    fn decode_inner(&mut self, src: &mut BytesMut) -> Result<Option<Record<Bytes>>, Error> {
        self.opts.validate()?;
        self.skip_padding(src)?;
        if src.is_empty() {
            return Ok(None);
        }
        let pos = self.pos;
        let h = match ber::step(src, &self.opts).map_err(|e| e.shift(pos))? {
            Step::Need { .. } => return Ok(None),
            Step::Done(h) => h,
        };
        let len = ber::check(&h, 0, &self.opts).map_err(|e| e.shift(pos))?;
        // A hostile header can declare a length near `u64::MAX`; the
        // encoded size must not wrap past the frame limit.
        let Some(encoded) = (h.header_len as u64).checked_add(h.length) else {
            return Err(Error::at_u64(
                ErrorKind::FrameLimit {
                    length: u64::MAX,
                    limit: self.max_frame_len,
                },
                pos,
            ));
        };
        self.check_frame(encoded)
            .map_err(|e| Error::at_u64(e.kind(), pos))?;
        let have = src.len() - h.header_len;
        if have < len {
            return Ok(None);
        }
        let total = h.header_len + len;
        src.advance(h.header_len);
        let value = src.split_to(len).freeze();
        self.pos += total as u64;
        if h.tag.is_constructed() && self.opts.parse_constructed {
            ber::validate_children(&value, &self.opts)
                .map_err(|e| e.shift(pos + h.header_len as u64))?;
        }
        Ok(Some(Record {
            tag: h.tag,
            value,
            offset: pos,
        }))
    }

    fn decode_eof_inner(&mut self, src: &mut BytesMut) -> Result<Option<Record<Bytes>>, Error> {
        if let Some(rec) = self.decode_inner(src)? {
            return Ok(Some(rec));
        }
        if src.is_empty() {
            return Ok(None);
        }
        let pos = self.pos;
        Err(
            match ber::step(src, &self.opts).map_err(|e| e.shift(pos))? {
                Step::Need { field, .. } => {
                    Error::at_u64(ErrorKind::UnexpectedEnd { field }, pos + src.len() as u64)
                }
                Step::Done(h) => Error::at_u64(
                    ErrorKind::TruncatedValue {
                        length: h.length,
                        available: (src.len() - h.header_len) as u64,
                    },
                    pos,
                ),
            },
        )
    }
}

fn put_ber(codec: &BerCodec, tag: Tag, value: &[u8], dst: &mut BytesMut) -> Result<(), Error> {
    let opts = &codec.opts;
    let children = ber::check_header(tag, value.len(), opts)?;
    let (header, len) = ber_header(tag, value.len());
    codec.check_frame((len + value.len()) as u64)?;
    if children {
        ber::validate_children(value, opts)?;
    }
    dst.reserve(len + value.len());
    dst.put_slice(&header[..len]);
    dst.put_slice(value);
    Ok(())
}

impl<V: AsRef<[u8]>> Encoder<Record<V>> for BerCodec {
    type Error = Error;

    fn encode(&mut self, rec: Record<V>, dst: &mut BytesMut) -> Result<(), Error> {
        put_ber(self, rec.tag, rec.value.as_ref(), dst)
    }
}

impl<V: AsRef<[u8]>> Encoder<(Tag, V)> for BerCodec {
    type Error = Error;

    fn encode(&mut self, (tag, value): (Tag, V), dst: &mut BytesMut) -> Result<(), Error> {
        put_ber(self, tag, value.as_ref(), dst)
    }
}

/// A [`Decoder`] and [`Encoder`] for fixed-size TLV records.
///
/// Decodes to [`fixed::Record<Bytes>`](fixed::Record); encodes
/// [`fixed::Record<V>`](fixed::Record) and `(u64, V)` for any
/// `V: AsRef<[u8]>`.
///
/// Decoding errors are final: once `decode` or `decode_eof` has returned an
/// error, every later call returns the same error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedCodec {
    opts: FixedOptions,
    pos: u64,
    failed: Option<Error>,
}

impl Default for FixedCodec {
    fn default() -> Self {
        FixedCodec::new(&FixedOptions::default())
    }
}

impl FixedCodec {
    /// A codec with the given options.
    #[must_use]
    pub fn new(opts: &FixedOptions) -> Self {
        FixedCodec {
            opts: *opts,
            pos: 0,
            failed: None,
        }
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> &FixedOptions {
        &self.opts
    }

    /// Stream offset of the next byte to decode (bytes consumed so far).
    #[must_use]
    pub fn position(&self) -> u64 {
        self.pos
    }

    fn put(&self, tag: u64, value: &[u8], dst: &mut BytesMut) -> Result<(), Error> {
        let header = fixed::encode_header(tag, value.len(), &self.opts)?;
        dst.reserve(header.len() + value.len());
        dst.put_slice(&header);
        dst.put_slice(value);
        Ok(())
    }
}

impl Decoder for FixedCodec {
    type Item = fixed::Record<Bytes>;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<fixed::Record<Bytes>>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let r = self.decode_inner(src);
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        r
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<fixed::Record<Bytes>>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let r = self.decode_eof_inner(src);
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        r
    }
}

impl FixedCodec {
    fn decode_inner(&mut self, src: &mut BytesMut) -> Result<Option<fixed::Record<Bytes>>, Error> {
        self.opts.validate()?;
        let pos = self.pos;
        let (tag, hl, len) = match fixed::step(src, &self.opts).map_err(|e| e.shift(pos))? {
            fixed::Step::Need { .. } => return Ok(None),
            fixed::Step::Done {
                tag,
                header_len,
                value_len,
            } => (tag, header_len, value_len),
        };
        let have = src.len() - hl;
        if have < len {
            return Ok(None);
        }
        let total = hl + len;
        src.advance(hl);
        let value = src.split_to(len).freeze();
        self.pos += total as u64;
        Ok(Some(fixed::Record {
            tag,
            value,
            offset: pos,
        }))
    }

    fn decode_eof_inner(
        &mut self,
        src: &mut BytesMut,
    ) -> Result<Option<fixed::Record<Bytes>>, Error> {
        if let Some(rec) = self.decode_inner(src)? {
            return Ok(Some(rec));
        }
        if src.is_empty() {
            return Ok(None);
        }
        let pos = self.pos;
        let (hl, len) = match fixed::step(src, &self.opts).map_err(|e| e.shift(pos))? {
            fixed::Step::Need { field, .. } => {
                return Err(Error::at_u64(
                    ErrorKind::UnexpectedEnd { field },
                    pos + src.len() as u64,
                ));
            }
            fixed::Step::Done {
                header_len,
                value_len,
                ..
            } => (header_len, value_len),
        };
        let mut length = len as u64;
        if self.opts.length_includes_header {
            length += hl as u64;
        }
        Err(Error::at_u64(
            ErrorKind::TruncatedValue {
                length,
                available: (src.len() - hl) as u64,
            },
            pos,
        ))
    }
}

impl<V: AsRef<[u8]>> Encoder<fixed::Record<V>> for FixedCodec {
    type Error = Error;

    fn encode(&mut self, rec: fixed::Record<V>, dst: &mut BytesMut) -> Result<(), Error> {
        self.put(rec.tag, rec.value.as_ref(), dst)
    }
}

impl<V: AsRef<[u8]>> Encoder<(u64, V)> for FixedCodec {
    type Error = Error;

    fn encode(&mut self, (tag, value): (u64, V), dst: &mut BytesMut) -> Result<(), Error> {
        self.put(tag, value.as_ref(), dst)
    }
}
