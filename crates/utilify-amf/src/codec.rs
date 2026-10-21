//! The framing shared by the `tokio_util` codecs (feature `tokio-util`).
//!
//! `Decoder::decode` and `Encoder::encode` are synchronous by contract, so
//! a codec processes at most one frame per call; frames are bounded by
//! [`DEFAULT_MAX_FRAME_LEN`](crate::DEFAULT_MAX_FRAME_LEN) (or the codec's
//! own `max_frame_len`) and by the decode options' value limits.

use alloc::vec::Vec;

use bytes::{Buf, BytesMut};

use crate::read::{Cursor, Short};
use crate::stream::Resumable;
use crate::{DecodeOptions, Error, ErrorKind, Result};

/// Default largest frame (one value's encoding) a codec decodes or encodes
/// in one call: 64 KiB, so one call's work stays small (about a
/// millisecond for a frame of one-byte values, the worst case). Set per
/// codec with `max_frame_len`; the decode
/// options' [`max_message_len`](DecodeOptions::max_message_len) caps it
/// too.
pub const DEFAULT_MAX_FRAME_LEN: usize = 64 * 1024;

/// Decodes frames (values) from a buffer, one per call at most, with all
/// progress kept between calls.
pub(crate) struct Framer<M> {
    machine: M,
    options: DecodeOptions,
    max_frame_len: usize,
    /// Offset of the next byte of the stream.
    base: u64,
    /// Offset where the current frame started.
    frame_start: u64,
    /// Offset of the field the partial value is waiting for.
    waiting_at: u64,
    /// The bytes of the current frame, when frames are returned raw.
    record: Option<Vec<u8>>,
}

impl<M: Resumable> Framer<M> {
    pub(crate) fn new(options: DecodeOptions, record: bool) -> Self {
        Framer {
            machine: M::fresh(&options),
            options,
            max_frame_len: DEFAULT_MAX_FRAME_LEN,
            base: 0,
            frame_start: 0,
            waiting_at: 0,
            record: record.then(Vec::new),
        }
    }

    pub(crate) fn set_max_frame_len(&mut self, n: usize) {
        self.max_frame_len = n;
    }

    /// The largest frame: the codec's limit, within `max_message_len`.
    pub(crate) fn limit(&self) -> usize {
        self.max_frame_len.min(self.options.max_message_len)
    }

    pub(crate) fn offset(&self) -> u64 {
        self.base
    }

    fn too_long(&self) -> Error {
        Error::at(
            ErrorKind::MessageTooLong {
                limit: self.limit(),
            },
            self.frame_start,
        )
    }

    /// Ends the current frame (after a value or an error).
    fn end_frame(&mut self) {
        self.machine.reset();
        self.frame_start = self.base;
        if let Some(r) = &mut self.record {
            r.clear();
        }
    }

    /// The next value and, when recording, its bytes; `None` until the
    /// frame is complete. Never looks past `limit` bytes of a frame, so
    /// the work of one call is bounded by the frame limit.
    pub(crate) fn decode(&mut self, src: &mut BytesMut) -> Result<Option<(M::Output, Vec<u8>)>> {
        let used = (self.base - self.frame_start) as usize;
        let window = (self.limit() - used.min(self.limit())).saturating_add(1);
        let visible = src.len().min(window);
        let mut cur = Cursor::new(&src[..visible], self.base);
        let result = loop {
            match self.machine.run(&mut cur) {
                Err(Short::Pause) => {}
                r => break r,
            }
        };
        let consumed = cur.pos();
        if let Some(r) = &mut self.record {
            r.extend_from_slice(&src[..consumed]);
        }
        src.advance(consumed);
        self.base += consumed as u64;
        match result {
            Ok(v) => {
                let len = (self.base - self.frame_start) as usize;
                if len > self.limit() {
                    let e = self.too_long();
                    self.end_frame();
                    return Err(e);
                }
                let bytes = self
                    .record
                    .as_mut()
                    .map(core::mem::take)
                    .unwrap_or_default();
                self.end_frame();
                Ok(Some((v, bytes)))
            }
            Err(Short::More { at, need }) => {
                self.waiting_at = at;
                // Everything buffered belongs to this frame (the value is
                // incomplete), and it needs `need` more.
                let least = (self.base - self.frame_start) as usize + src.len() + need;
                if least > self.limit() {
                    let e = self.too_long();
                    self.end_frame();
                    return Err(e);
                }
                Ok(None)
            }
            Err(Short::Pause) => Ok(None),
            Err(Short::Fail(e)) => {
                self.end_frame();
                Err(e)
            }
        }
    }

    pub(crate) fn decode_eof(
        &mut self,
        src: &mut BytesMut,
    ) -> Result<Option<(M::Output, Vec<u8>)>> {
        if let Some(v) = self.decode(src)? {
            return Ok(Some(v));
        }
        if src.is_empty() && !self.machine.in_value() {
            return Ok(None);
        }
        let at = self.waiting_at;
        self.end_frame();
        Err(Error::at(ErrorKind::UnexpectedEof, at))
    }

    /// Checks that `bytes` are exactly one value this framer would accept:
    /// within the frame limit and the decode options (value limits,
    /// externalizable classes). Before anything is written.
    pub(crate) fn check_frame(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > self.limit() {
            return Err(Error::new(ErrorKind::MessageTooLong {
                limit: self.limit(),
            }));
        }
        let mut m = M::fresh(&self.options);
        let mut cur = Cursor::new(bytes, 0);
        let result = loop {
            match m.run(&mut cur) {
                Err(Short::Pause) => {}
                r => break r,
            }
        };
        match result {
            Ok(_) if cur.pos() == bytes.len() => Ok(()),
            Ok(_) => Err(Error::at(ErrorKind::TrailingBytes, cur.pos() as u64)),
            Err(e) => Err(e.into_error()),
        }
    }
}

/// The `Codec` (values) and `MessageCodec` (raw frames) of one AMF
/// version.
macro_rules! codecs {
    (version: $v:ident, name: $name:literal, encode: $encode:path $(,)?) => {
        use alloc::vec::Vec;

        use bytes::BytesMut;

        use super::{Machine, Value};
        use crate::codec::Framer;
        use crate::{DecodeOptions, EncodeOptions, Error, Result};

        #[doc = concat!("Decodes and encodes a stream of ", $name, " values, one after another, each")]
        /// with its own reference tables (`tokio_util::codec::{Decoder, Encoder}`).
        ///
        /// **Synchronous, one frame per call:** `decode` and `encode` cannot
        /// pause, so each call processes at most one frame (one value's
        /// encoding). Frames are bounded by
        /// [`max_frame_len`](Self::max_frame_len) (default
        /// [`DEFAULT_MAX_FRAME_LEN`](crate::DEFAULT_MAX_FRAME_LEN), 64 KiB,
        /// within [`DecodeOptions::max_message_len`]) and by the decode
        /// options' [`max_value_nodes`](DecodeOptions::max_value_nodes) and
        /// [`max_value_bytes`](DecodeOptions::max_value_bytes), so the work
        /// of one call stays small by default. Longer frames fail with
        /// [`ErrorKind::MessageTooLong`](crate::ErrorKind::MessageTooLong).
        ///
        /// The decoder keeps a partly received value between calls and
        /// consumes its tokens as they complete, so a value arriving in
        /// many small chunks is decoded in linear time; error offsets are
        /// counted from the start of the stream. The encoder checks a value
        /// against the same limits (it encodes it, then frames the result
        /// with the decode options) before touching the destination, so it
        /// never emits a frame its decoder would reject. For raw frames
        /// (to decode elsewhere), use [`MessageCodec`].
        ///
        /// ```
        /// use bytes::BytesMut;
        /// use tokio_util::codec::{Decoder, Encoder};
        #[doc = concat!("use utilify_amf::", stringify!($v), "::{Codec, Value};")]
        ///
        /// let mut codec = Codec::default();
        /// let mut buf = BytesMut::new();
        /// codec.encode(&Value::from("hi"), &mut buf)?;
        /// let mut part = buf.split_to(3);
        /// assert_eq!(codec.decode(&mut part)?, None); // incomplete
        /// part.unsplit(buf);
        /// assert_eq!(codec.decode(&mut part)?, Some(Value::from("hi")));
        /// # Ok::<(), utilify_amf::Error>(())
        /// ```
        pub struct Codec {
            framer: Framer<Machine>,
            encode: EncodeOptions,
        }

        impl Codec {
            /// A codec with these options.
            #[must_use]
            pub fn new(decode: DecodeOptions, encode: EncodeOptions) -> Self {
                Codec {
                    framer: Framer::new(decode, false),
                    encode,
                }
            }

            /// The largest frame decoded or encoded in one call (capped by
            /// [`DecodeOptions::max_message_len`]).
            #[must_use]
            pub fn max_frame_len(mut self, n: usize) -> Self {
                self.framer.set_max_frame_len(n);
                self
            }
        }

        impl Default for Codec {
            fn default() -> Self {
                Codec::new(DecodeOptions::STRICT, EncodeOptions::DEFAULT)
            }
        }

        impl core::fmt::Debug for Codec {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct("Codec")
                    .field("offset", &self.framer.offset())
                    .field("max_frame_len", &self.framer.limit())
                    .finish_non_exhaustive()
            }
        }

        impl tokio_util::codec::Decoder for Codec {
            type Item = Value;
            type Error = Error;

            fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Value>> {
                Ok(self.framer.decode(src)?.map(|(v, _)| v))
            }

            fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Value>> {
                Ok(self.framer.decode_eof(src)?.map(|(v, _)| v))
            }
        }

        impl tokio_util::codec::Encoder<&Value> for Codec {
            type Error = Error;

            fn encode(&mut self, item: &Value, dst: &mut BytesMut) -> Result<()> {
                // Measured first: a value past the frame limit is not
                // encoded at all.
                let size = super::encode::check_within(item, &self.encode, self.framer.limit())?;
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(size).map_err(|_| {
                    crate::Error::unencodable("encoding larger than the memory available")
                })?;
                $encode(&mut bytes, item, &self.encode)?;
                // The frame as the decoder will see it; `dst` is untouched
                // (capacity included) unless it passes.
                self.framer.check_frame(&bytes)?;
                dst.extend_from_slice(&bytes);
                Ok(())
            }
        }

        impl tokio_util::codec::Encoder<Value> for Codec {
            type Error = Error;

            fn encode(&mut self, item: Value, dst: &mut BytesMut) -> Result<()> {
                tokio_util::codec::Encoder::<&Value>::encode(self, &item, dst)
            }
        }

        #[doc = concat!("A frame-only codec: the raw bytes of one ", $name, " value per frame.")]
        ///
        /// The decoder frames each value exactly as [`Codec`] does (the same
        /// checks, limits and one-frame-per-call contract) and returns its
        /// bytes, to deserialise elsewhere (for example in
        /// `spawn_blocking`, with
        #[doc = concat!("`", stringify!($v), "::from_slice_with` and feature `serde`). The encoder")]
        /// writes pre-encoded bytes after checking that they frame as
        /// exactly one value within the limits; anything else leaves the
        /// destination untouched.
        ///
        /// ```
        /// use bytes::BytesMut;
        /// use tokio_util::codec::{Decoder, Encoder};
        #[doc = concat!("use utilify_amf::", stringify!($v), "::{encode, MessageCodec, Value};")]
        ///
        /// let mut codec = MessageCodec::default();
        /// let frame = encode(&Value::from("hi"))?;
        /// let mut buf = BytesMut::new();
        /// codec.encode(&frame[..], &mut buf)?;
        /// assert_eq!(codec.decode(&mut buf)?, Some(frame));
        /// # Ok::<(), utilify_amf::Error>(())
        /// ```
        pub struct MessageCodec {
            framer: Framer<Machine>,
        }

        impl MessageCodec {
            /// A frame-only codec with these options.
            #[must_use]
            pub fn new(decode: DecodeOptions) -> Self {
                MessageCodec {
                    framer: Framer::new(decode, true),
                }
            }

            /// The largest frame decoded or encoded in one call (capped by
            /// [`DecodeOptions::max_message_len`]).
            #[must_use]
            pub fn max_frame_len(mut self, n: usize) -> Self {
                self.framer.set_max_frame_len(n);
                self
            }
        }

        impl Default for MessageCodec {
            fn default() -> Self {
                MessageCodec::new(DecodeOptions::STRICT)
            }
        }

        impl core::fmt::Debug for MessageCodec {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct("MessageCodec")
                    .field("offset", &self.framer.offset())
                    .field("max_frame_len", &self.framer.limit())
                    .finish_non_exhaustive()
            }
        }

        impl tokio_util::codec::Decoder for MessageCodec {
            type Item = Vec<u8>;
            type Error = Error;

            fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Vec<u8>>> {
                Ok(self.framer.decode(src)?.map(|(_, b)| b))
            }

            fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Vec<u8>>> {
                Ok(self.framer.decode_eof(src)?.map(|(_, b)| b))
            }
        }

        impl tokio_util::codec::Encoder<&[u8]> for MessageCodec {
            type Error = Error;

            fn encode(&mut self, item: &[u8], dst: &mut BytesMut) -> Result<()> {
                self.framer.check_frame(item)?;
                dst.extend_from_slice(item);
                Ok(())
            }
        }

        impl tokio_util::codec::Encoder<Vec<u8>> for MessageCodec {
            type Error = Error;

            fn encode(&mut self, item: Vec<u8>, dst: &mut BytesMut) -> Result<()> {
                tokio_util::codec::Encoder::<&[u8]>::encode(self, &item, dst)
            }
        }
    };
}

pub(crate) use codecs;
