//! [`tokio_util::codec`] encoders and decoders for CBOR sequences
//! (RFC 8742): one data item per frame.
//!
//! `Decoder::decode` and `Encoder::encode` are synchronous by contract, so
//! each call processes one whole frame. Frames are therefore limited by
//! [`max_frame_size`](CborCodec::max_frame_size), default
//! [`DEFAULT_MAX_FRAME_SIZE`] (32 KiB: in the worst cases measured — one
//! item per byte, or maps of one-byte keys that must be sorted — about
//! 2 ms to decode and 4 ms to encode on a current desktop CPU in release
//! builds), in both directions: a decoder rejects a larger frame as soon as
//! its head says so, and an encoder fails before writing anything to
//! `dst`. For larger items, or to decode elsewhere (for example on a
//! blocking thread), use [`RawCodec`], which only frames (its work is
//! bounded per call by the bytes that arrived), or the cooperative async
//! readers in `tokio` / `futures`.
//!
//! The decoders keep the framer's state between calls, so a frame arriving
//! in many small pieces is scanned once (linear time).
//!
//! ```
//! use bytes::BytesMut;
//! use tokio_util::codec::{Decoder, Encoder};
//! use utilify_cbor::codec::CborCodec;
//! use utilify_cbor::Value;
//!
//! let mut codec = CborCodec::new();
//! let mut buf = BytesMut::new();
//! codec.encode(Value::from("hello"), &mut buf)?;
//! codec.encode(&Value::from(1), &mut buf)?;
//!
//! // The first item arrives in two pieces.
//! let mut input = BytesMut::from(&buf[..3]);
//! assert_eq!(codec.decode(&mut input)?, None);
//! input.extend_from_slice(&buf[3..]);
//! assert_eq!(codec.decode(&mut input)?, Some(Value::from("hello")));
//! assert_eq!(codec.decode(&mut input)?, Some(Value::from(1)));
//! assert_eq!(codec.decode_eof(&mut input)?, None);
//! # Ok::<(), utilify_cbor::Error>(())
//! ```

use bytes::{BufMut, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::error::{Error, ErrorKind};
use crate::framer::{Framer, Progress};
use crate::value::Value;

/// The default frame size limit of the codecs: 32 KiB.
pub const DEFAULT_MAX_FRAME_SIZE: usize = 32 * 1024;

/// Finds complete items in a growing `BytesMut`.
#[derive(Clone, Debug)]
struct FrameState {
    /// The decoding options, with the frame size limit applied.
    opts: DecodeOptions,
    framer: Framer,
    /// Stream offset of the start of the buffer.
    offset: u64,
    /// The effective frame limit (the smaller of the two below).
    max_frame: usize,
    /// The caller's `max_item_size`.
    item_limit: usize,
    utf8: bool,
}

impl FrameState {
    fn new(opts: DecodeOptions, max_frame: usize) -> Self {
        let item_limit = opts.item_size_limit();
        let limit = item_limit.min(max_frame);
        let opts = opts.max_item_size(limit);
        FrameState {
            framer: Framer::new(&opts),
            opts,
            offset: 0,
            max_frame: limit,
            item_limit,
            utf8: false,
        }
    }

    /// Frames also check that text is valid UTF-8.
    fn checking_utf8(mut self) -> Self {
        self.utf8 = true;
        self.framer = Framer::new(&self.opts).check_utf8(true);
        self
    }

    /// The same state with another frame limit (before any input).
    fn with_limit(&self, max_frame: usize) -> Self {
        let s = FrameState::new(self.opts.clone().max_item_size(self.item_limit), max_frame);
        if self.utf8 { s.checking_utf8() } else { s }
    }

    /// The next complete frame and its stream offset.
    fn next_frame(&mut self, src: &mut BytesMut) -> Result<Option<(BytesMut, u64)>, Error> {
        if src.is_empty() {
            return Ok(None);
        }
        match self.framer.advance(src) {
            Ok(Progress::Done(n)) => {
                self.framer.reset();
                let frame = src.split_to(n);
                let at = self.offset;
                self.offset += n as u64;
                Ok(Some((frame, at)))
            }
            // No speculative growth of the caller's buffer: it grows as
            // bytes arrive.
            // (`Pending` is not returned without a work limit.)
            Ok(Progress::Need(_) | Progress::Pending) => Ok(None),
            Err(e) => Err(self.canonical(e, src)),
        }
    }

    fn canonical(&self, e: Error, src: &BytesMut) -> Error {
        match self.opts.decode_prefix(src) {
            // The size limit is found from a head, before its payload
            // arrives; an error earlier in the item still comes first.
            Err(c) if c.is_eof() && matches!(e.kind(), ErrorKind::ItemTooLarge { .. }) => {
                e.shifted(self.offset)
            }
            Err(c) => c.shifted(self.offset),
            Ok(_) => e.shifted(self.offset),
        }
    }

    fn at_eof(&mut self, src: &mut BytesMut) -> Result<Option<(BytesMut, u64)>, Error> {
        if let Some(f) = self.next_frame(src)? {
            return Ok(Some(f));
        }
        if src.is_empty() {
            return Ok(None);
        }
        Err(match self.opts.decode_prefix(src) {
            Err(c) => c.shifted(self.offset),
            Ok(_) => Error::new(ErrorKind::UnexpectedEof, self.offset),
        })
    }
}

/// A codec for [`Value`]s: decodes with [`DecodeOptions`] (default
/// `STRICT`), encodes with [`EncodeOptions`] (default `PREFERRED`).
#[derive(Clone, Debug)]
pub struct CborCodec {
    state: FrameState,
    encode: EncodeOptions,
}

impl Default for CborCodec {
    fn default() -> Self {
        CborCodec::new()
    }
}

impl CborCodec {
    /// A codec with the default options.
    pub fn new() -> Self {
        CborCodec::with_options(DecodeOptions::STRICT, EncodeOptions::PREFERRED)
    }

    /// A codec with the given options (frames of at most
    /// [`DEFAULT_MAX_FRAME_SIZE`] bytes, or the decoding options'
    /// `max_item_size` when smaller).
    pub fn with_options(decode: DecodeOptions, encode: EncodeOptions) -> Self {
        CborCodec {
            state: FrameState::new(decode, DEFAULT_MAX_FRAME_SIZE),
            encode,
        }
    }

    /// The frame size limit, in both directions (default
    /// [`DEFAULT_MAX_FRAME_SIZE`]). Each `decode` or `encode` call
    /// processes one whole frame, so keep it small. The encoder also
    /// limits the work: a value's nodes, string chunks and payload bytes
    /// must total at most this, and it must nest no deeper than the
    /// decoding options' `max_depth`.
    #[must_use]
    pub fn max_frame_size(mut self, bytes: usize) -> Self {
        self.state = self.state.with_limit(bytes);
        self
    }

    /// The decoding options.
    pub fn decode_options(&self) -> &DecodeOptions {
        &self.state.opts
    }

    /// The encoding options.
    pub fn encode_options(&self) -> &EncodeOptions {
        &self.encode
    }
}

impl Decoder for CborCodec {
    type Item = Value;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Value>, Error> {
        match self.state.next_frame(src)? {
            Some((frame, at)) => crate::framer::decode_item(&self.state.opts, &frame, at).map(Some),
            None => Ok(None),
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Value>, Error> {
        match self.state.at_eof(src)? {
            Some((frame, at)) => crate::framer::decode_item(&self.state.opts, &frame, at).map(Some),
            None => Ok(None),
        }
    }
}

impl Encoder<&Value> for CborCodec {
    type Error = Error;

    /// Checks the item against the frame limits (its size, work and
    /// depth, see [`max_frame_size`](CborCodec::max_frame_size)), then
    /// encodes it into a local buffer of at most the frame size and appends
    /// it; a larger item fails with [`ErrorKind::ItemTooLarge`] (or
    /// [`ErrorKind::DepthLimitExceeded`]) and leaves `dst` as it was.
    fn encode(&mut self, item: &Value, dst: &mut BytesMut) -> Result<(), Error> {
        let limit = self.state.max_frame;
        check_frame(item, limit, self.state.opts.depth_limit())?;
        let mut e = crate::encode::ValueEncoder::new(&self.encode, item);
        let mut out = std::vec::Vec::new();
        loop {
            let done = e.fill(&mut out, crate::encode::STREAM_CHUNK);
            if out.len() > limit {
                return Err(Error::without_offset(ErrorKind::ItemTooLarge { limit }));
            }
            if done {
                break;
            }
        }
        // Encoding options can add structure (a self-described tag).
        check_one(&self.state.opts, &out, false)?;
        dst.put_slice(&out);
        Ok(())
    }
}

/// Checks, in at most about `limit` steps, that encoding `v` is one
/// frame's work: its nodes, string chunk heads and payload bytes total at
/// most `limit`, and its arrays, maps and tags nest at most `max_depth`
/// deep (what the decoder accepts). Each counts for at least a byte of
/// output, except chunk heads that are joined and a bignum's leading
/// zeros, so this only rejects items whose encoding is too large or whose
/// encoding work is.
fn check_frame(v: &Value, limit: usize, max_depth: usize) -> Result<(), Error> {
    let too_large = || Error::without_offset(ErrorKind::ItemTooLarge { limit });
    let mut work: usize = 0;
    let mut add = |n: usize| -> Result<(), Error> {
        work = work.saturating_add(n);
        if work > limit {
            Err(too_large())
        } else {
            Ok(())
        }
    };
    // Values still to visit, with the containers around them.
    // Each node is counted by its parent (the root here), before it is
    // queued.
    add(1)?;
    let mut stack: std::vec::Vec<(&Value, usize)> = std::vec![(v, 0)];
    while let Some((v, depth)) = stack.pop() {
        let open = || {
            if depth >= max_depth {
                Err(Error::without_offset(ErrorKind::DepthLimitExceeded {
                    limit: max_depth,
                }))
            } else {
                Ok(depth + 1)
            }
        };
        match v {
            Value::Bytes(b) => add(b.len())?,
            Value::Text(t) => add(t.len())?,
            Value::IndefiniteBytes(c) => {
                add(c.len())?;
                for b in c {
                    add(b.len())?;
                }
            }
            Value::IndefiniteText(c) => {
                add(c.len())?;
                for t in c {
                    add(t.len())?;
                }
            }
            Value::Array(a) | Value::IndefiniteArray(a) => {
                let d = open()?;
                // Each element is at least a byte: count them before
                // queueing any.
                add(a.len())?;
                stack.extend(a.iter().map(|x| (x, d)));
            }
            Value::Map(m) | Value::IndefiniteMap(m) => {
                let d = open()?;
                add(m.len().saturating_mul(2))?;
                for (k, x) in m.iter() {
                    stack.push((k, d));
                    stack.push((x, d));
                }
            }
            Value::Tag(t) => {
                let d = open()?;
                add(1)?;
                stack.push((&t.content, d));
            }
            _ => {}
        }
    }
    Ok(())
}

impl Encoder<Value> for CborCodec {
    type Error = Error;

    fn encode(&mut self, item: Value, dst: &mut BytesMut) -> Result<(), Error> {
        <Self as Encoder<&Value>>::encode(self, &item, dst)
    }
}

/// A codec for serde types: frames are deserialized as `T` and `T`s are
/// serialized (any `Serialize` type can be encoded).
///
/// The frame limit bounds what the codec accepts and emits, not the work
/// inside a `Serialize` implementation: `encode` runs `T`'s `Serialize`
/// synchronously, and its own cost (for example building or normalising
/// data before emitting it) is the caller's. That includes this crate's
/// [`Value`] used as `T`: for bounded encoding of a `Value`, use
/// [`CborCodec`], or wrap it with
/// [`Value::serialize_with`](crate::Value::serialize_with) /
/// write it with a writer's `write_value`.
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub struct SerdeCodec<T> {
    state: FrameState,
    encode: EncodeOptions,
    _t: core::marker::PhantomData<fn() -> T>,
}

#[cfg(feature = "serde")]
impl<T> core::fmt::Debug for SerdeCodec<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SerdeCodec")
            .field("decode", &self.state.opts)
            .field("encode", &self.encode)
            .finish()
    }
}

#[cfg(feature = "serde")]
impl<T> Clone for SerdeCodec<T> {
    fn clone(&self) -> Self {
        SerdeCodec {
            state: self.state.clone(),
            encode: self.encode.clone(),
            _t: core::marker::PhantomData,
        }
    }
}

#[cfg(feature = "serde")]
impl<T> Default for SerdeCodec<T> {
    fn default() -> Self {
        SerdeCodec::new()
    }
}

#[cfg(feature = "serde")]
impl<T> SerdeCodec<T> {
    /// A codec with the default options.
    pub fn new() -> Self {
        SerdeCodec::with_options(DecodeOptions::STRICT, EncodeOptions::PREFERRED)
    }

    /// A codec with the given options (frames of at most
    /// [`DEFAULT_MAX_FRAME_SIZE`] bytes, or the decoding options'
    /// `max_item_size` when smaller).
    pub fn with_options(decode: DecodeOptions, encode: EncodeOptions) -> Self {
        SerdeCodec {
            state: FrameState::new(decode, DEFAULT_MAX_FRAME_SIZE),
            encode,
            _t: core::marker::PhantomData,
        }
    }

    /// The frame size limit, in both directions (default
    /// [`DEFAULT_MAX_FRAME_SIZE`]).
    #[must_use]
    pub fn max_frame_size(mut self, bytes: usize) -> Self {
        self.state = self.state.with_limit(bytes);
        self
    }
}

#[cfg(feature = "serde")]
impl<T: serde::de::DeserializeOwned> Decoder for SerdeCodec<T> {
    type Item = T;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<T>, Error> {
        match self.state.next_frame(src)? {
            Some((frame, at)) => crate::serde_impl::from_slice_with(&frame, &self.state.opts)
                .map(Some)
                .map_err(|e| e.shifted(at)),
            None => Ok(None),
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<T>, Error> {
        match self.state.at_eof(src)? {
            Some((frame, at)) => crate::serde_impl::from_slice_with(&frame, &self.state.opts)
                .map(Some)
                .map_err(|e| e.shifted(at)),
            None => Ok(None),
        }
    }
}

#[cfg(feature = "serde")]
impl<T, U: serde::Serialize> Encoder<U> for SerdeCodec<T> {
    type Error = Error;

    /// Serializes into a local buffer limited to the frame size, then
    /// appends it; a larger item fails with [`ErrorKind::ItemTooLarge`]
    /// and leaves `dst` as it was.
    fn encode(&mut self, item: U, dst: &mut BytesMut) -> Result<(), Error> {
        let out = crate::serde_impl::to_vec_limited(
            &item,
            &self.encode,
            std::vec::Vec::new(),
            self.state.max_frame,
        )?;
        // The frame's depth (and size) as this codec's decoder checks it.
        check_one(&self.state.opts, &out, false)?;
        dst.put_slice(&out);
        Ok(())
    }
}

/// A frame-only codec: frames are the bytes of one data item (checked for
/// well-formedness, valid UTF-8 text and the limits, not decoded), for callers who decode
/// elsewhere. Its work per call is bounded by the bytes that arrived; the
/// frame size limit (default [`DEFAULT_MAX_FRAME_SIZE`]) bounds memory.
///
/// Its encoder appends bytes that frame as exactly one well-formed data
/// item (with valid UTF-8 text) within the limits, and rejects anything
/// else without touching `dst`.
///
/// ```
/// use bytes::{Bytes, BytesMut};
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_cbor::codec::RawCodec;
///
/// let mut codec = RawCodec::new();
/// let mut buf = BytesMut::new();
/// codec.encode(&[0x82, 0x01, 0x02][..], &mut buf)?;
/// assert!(codec.encode(&[0x82, 0x01][..], &mut buf).is_err()); // not one item
/// buf.extend_from_slice(&[0x61]);
/// assert_eq!(&codec.decode(&mut buf)?.unwrap()[..], [0x82, 0x01, 0x02]);
/// assert_eq!(codec.decode(&mut buf)?, None); // waiting for the rest
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct RawCodec {
    state: FrameState,
}

impl Default for RawCodec {
    fn default() -> Self {
        RawCodec::new()
    }
}

impl RawCodec {
    /// A codec with [`DecodeOptions::STRICT`]'s limits.
    pub fn new() -> Self {
        RawCodec::with_options(DecodeOptions::STRICT)
    }

    /// A codec with the limits (`max_depth`, `max_item_size`) of `opts`
    /// (frames are not decoded, so its validity checks do not apply).
    pub fn with_options(opts: DecodeOptions) -> Self {
        RawCodec {
            state: FrameState::new(opts, DEFAULT_MAX_FRAME_SIZE).checking_utf8(),
        }
    }

    /// The frame size limit, in both directions (default
    /// [`DEFAULT_MAX_FRAME_SIZE`]).
    #[must_use]
    pub fn max_frame_size(mut self, bytes: usize) -> Self {
        self.state = self.state.with_limit(bytes);
        self
    }

    fn check(&self, item: &[u8]) -> Result<(), Error> {
        check_one(&self.state.opts, item, true)
    }
}

/// Checks that `item` frames as exactly one well-formed data item within
/// the limits of `opts` (the frame limit is its `max_item_size`).
fn check_one(opts: &DecodeOptions, item: &[u8], utf8: bool) -> Result<(), Error> {
    let mut framer = Framer::new(opts).check_utf8(utf8);
    match framer.advance(item)? {
        Progress::Done(n) if n == item.len() => Ok(()),
        Progress::Done(n) => Err(Error::at(ErrorKind::TrailingData, n)),
        _ => Err(Error::new(ErrorKind::UnexpectedEof, 0)),
    }
}

impl Decoder for RawCodec {
    type Item = BytesMut;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>, Error> {
        Ok(self.state.next_frame(src)?.map(|(f, _)| f))
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>, Error> {
        Ok(self.state.at_eof(src)?.map(|(f, _)| f))
    }
}

impl Encoder<&[u8]> for RawCodec {
    type Error = Error;

    fn encode(&mut self, item: &[u8], dst: &mut BytesMut) -> Result<(), Error> {
        self.check(item)?;
        dst.put_slice(item);
        Ok(())
    }
}

impl Encoder<bytes::Bytes> for RawCodec {
    type Error = Error;

    fn encode(&mut self, item: bytes::Bytes, dst: &mut BytesMut) -> Result<(), Error> {
        <Self as Encoder<&[u8]>>::encode(self, &item, dst)
    }
}
