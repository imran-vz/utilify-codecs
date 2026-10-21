//! [`tokio_util::codec`] support for MessagePack streams (objects
//! concatenated with no framing, as the spec's streaming use defines).
//!
//! - [`ValueCodec`] decodes and encodes [`Value`]s, [`SerdeCodec`] serde
//!   types, and [`MessageCodec`] passes raw message bytes (frame only).
//! - The decoders find message boundaries with a resumable scan, so each
//!   input byte is examined once however the stream is split.
//! - `Decoder::decode` and `Encoder::encode` are synchronous: **each call
//!   handles one whole frame**. Frames are bounded by
//!   [`DecodeOptions::max_message_len`], which the codecs set to
//!   [`DEFAULT_MAX_FRAME_LEN`] (64 KiB, about a millisecond of work) unless
//!   given options; raise it only if long calls are acceptable, or frame
//!   with [`MessageCodec`] and decode elsewhere (or use the async readers,
//!   which work in bounded steps).
//! - Encoders check a frame against the decoder's settings (length, depth,
//!   UTF-8, timestamps) before writing: they never emit a frame their own
//!   decoder rejects, and `dst` is unchanged when they fail.
//! - [`SerdeCodec`] runs the caller's `Serialize` / `Deserialize` code in
//!   the call; that work is the caller's and not bounded by the codec (for
//!   `Value`, use [`ValueCodec`]).
//! - After a decoding error the stream cannot be resynchronised: drop it.
//!
//! ```
//! use bytes::BytesMut;
//! use tokio_util::codec::{Decoder, Encoder};
//! use utilify_msgpack::{codec::ValueCodec, Value};
//!
//! let mut codec = ValueCodec::new();
//! let mut buf = BytesMut::new();
//! codec.encode(&Value::from("hi"), &mut buf).unwrap();
//! codec.encode(Value::from(1), &mut buf).unwrap();
//!
//! let mut part = buf.split_to(2); // a partial message
//! assert_eq!(codec.decode(&mut part).unwrap(), None);
//! part.unsplit(buf);
//! assert_eq!(codec.decode(&mut part).unwrap(), Some(Value::from("hi")));
//! assert_eq!(codec.decode(&mut part).unwrap(), Some(Value::from(1)));
//! assert_eq!(codec.decode_eof(&mut part).unwrap(), None);
//! ```

use bytes::{BufMut, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::error::{DecodeError, DecodeErrorKind, EncodeError, EncodeErrorKind};
use crate::frame::{Framer, Step};
use crate::value::{Children, Value};

/// Default frame limit of the codecs: 64 KiB, so one `decode` or `encode`
/// call stays around a millisecond of work.
pub const DEFAULT_MAX_FRAME_LEN: usize = 64 * 1024;

/// The decoding options the codecs use by default: strict, frames of at
/// most [`DEFAULT_MAX_FRAME_LEN`].
fn default_decode() -> DecodeOptions {
    DecodeOptions::new().max_message_len(DEFAULT_MAX_FRAME_LEN)
}

/// A decoder's verdict on bytes about to be encoded, as an encode error.
fn refused(e: DecodeError) -> EncodeError {
    EncodeError::new(match e.kind() {
        DecodeErrorKind::InvalidUtf8 => EncodeErrorKind::InvalidUtf8,
        DecodeErrorKind::InvalidTimestampLength { .. }
        | DecodeErrorKind::TimestampNanosecondsOutOfRange { .. } => {
            EncodeErrorKind::InvalidTimestamp
        }
        DecodeErrorKind::DepthLimitExceeded { limit } => {
            EncodeErrorKind::DepthLimitExceeded { limit }
        }
        DecodeErrorKind::MessageTooLong { limit } => EncodeErrorKind::MessageTooLong { limit },
        _ => return EncodeError::custom_message(e),
    })
}

/// Checks a `Value` frame as the decoder with `decode` would see it.
///
/// First a bounded preflight measures the encoded length and the nesting
/// depth node by node and stops as soon as either exceeds its limit (every
/// node takes at least a byte, so this costs at most about a frame's worth
/// of work however large the value). Only a value that fits is then
/// checked in full (UTF-8, timestamps, with the stricter of both settings).
fn check_value_frame(
    value: &Value,
    encode: &EncodeOptions,
    decode: &DecodeOptions,
) -> Result<(), EncodeError> {
    let opts = encode.for_decoder(decode);
    let max_len = decode.message_len_limit();
    let max_depth = decode.depth_limit();
    let too_long = || EncodeError::new(EncodeErrorKind::MessageTooLong { limit: max_len });
    let too_deep = || EncodeError::new(EncodeErrorKind::DepthLimitExceeded { limit: max_depth });
    let mut len = 0usize;
    // The encoded size of one value's header plus its payload.
    let mut measure = |v: &Value| -> Result<(), EncodeError> {
        let mut head = crate::encode::Counter(0);
        let payload = opts.write_head(&mut head, v)?;
        len = len.saturating_add(head.0).saturating_add(payload.len());
        if len > max_len {
            Err(too_long())
        } else {
            Ok(())
        }
    };
    measure(value)?;
    let mut stack: alloc::vec::Vec<Children<'_>> = alloc::vec::Vec::new();
    if let Some(c) = Children::of(value) {
        // A container's depth counts it and its open ancestors.
        if max_depth == 0 {
            return Err(too_deep());
        }
        stack.push(c);
    }
    while let Some(top) = stack.last_mut() {
        match top.next() {
            Some(child) => {
                measure(child)?;
                if let Some(c) = Children::of(child) {
                    if stack.len() >= max_depth {
                        return Err(too_deep());
                    }
                    stack.push(c);
                }
            }
            None => {
                stack.pop();
            }
        }
    }
    // The value fits in a frame: the full check is bounded by it.
    opts.check(value)
}

/// Splits off the next complete message, if the buffer holds one.
#[derive(Debug, Clone, Default)]
struct Splitter {
    framer: Framer,
    /// Bytes of the stream already returned as messages.
    consumed: usize,
}

impl Splitter {
    /// The next message's bytes and its stream offset.
    fn split(
        &mut self,
        src: &mut BytesMut,
        opts: &DecodeOptions,
    ) -> Result<Option<(BytesMut, usize)>, DecodeError> {
        match self.framer.advance(src, opts.message_len_limit()) {
            Ok(Step::Done(n)) => {
                let at = self.consumed;
                self.consumed += n;
                self.framer = Framer::default();
                Ok(Some((src.split_to(n), at)))
            }
            // The framed source grows its own buffer as bytes arrive.
            Ok(Step::More(_)) => Ok(None),
            Err(e) => Err(e.shifted(self.consumed)),
        }
    }

    fn eof(&self, src: &BytesMut) -> Result<(), DecodeError> {
        if src.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::new(
                DecodeErrorKind::UnexpectedEnd,
                self.consumed + self.framer.truncated_at(),
            ))
        }
    }
}

/// Encodes and decodes [`Value`]s, one frame per call (see the module
/// docs; frames of at most [`DEFAULT_MAX_FRAME_LEN`] by default).
#[derive(Debug, Clone)]
pub struct ValueCodec {
    decode: DecodeOptions,
    encode: EncodeOptions,
    splitter: Splitter,
}

impl Default for ValueCodec {
    fn default() -> Self {
        Self::with_options(default_decode(), EncodeOptions::SMALLEST)
    }
}

impl ValueCodec {
    /// Strict decoding of frames up to [`DEFAULT_MAX_FRAME_LEN`], smallest
    /// encoding.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A codec with the given options; `decode.max_message_len` is the
    /// frame limit for both directions.
    #[must_use]
    pub fn with_options(decode: DecodeOptions, encode: EncodeOptions) -> Self {
        ValueCodec {
            decode,
            encode,
            splitter: Splitter::default(),
        }
    }
}

impl Decoder for ValueCodec {
    type Item = Value;
    type Error = DecodeError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Value>, DecodeError> {
        match self.splitter.split(src, &self.decode)? {
            Some((msg, at)) => self
                .decode
                .decode(&msg)
                .map(Some)
                .map_err(|e| e.shifted(at)),
            None => Ok(None),
        }
    }

    /// As `decode`, and a partial message at the end of the stream is
    /// [`DecodeErrorKind::UnexpectedEnd`].
    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Value>, DecodeError> {
        match self.decode(src)? {
            Some(v) => Ok(Some(v)),
            None => self.splitter.eof(src).map(|()| None),
        }
    }
}

impl Encoder<&Value> for ValueCodec {
    type Error = EncodeError;

    /// Checks the frame against the decoder's settings, then writes it;
    /// `dst` is unchanged on error.
    fn encode(&mut self, item: &Value, dst: &mut BytesMut) -> Result<(), EncodeError> {
        check_value_frame(item, &self.encode, &self.decode)?;
        self.encode
            .for_decoder(&self.decode)
            .encode_to_writer(&mut dst.writer(), item)
    }
}

impl Encoder<Value> for ValueCodec {
    type Error = EncodeError;

    fn encode(&mut self, item: Value, dst: &mut BytesMut) -> Result<(), EncodeError> {
        <Self as Encoder<&Value>>::encode(self, &item, dst)
    }
}

/// The frame-only codec: decodes to the raw bytes of each message (framed
/// and length-checked, not decoded), and encodes raw message bytes after
/// checking that they are exactly one message its decoder accepts. One
/// frame per call; frames of at most [`DEFAULT_MAX_FRAME_LEN`] by default.
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_msgpack::codec::MessageCodec;
///
/// let mut codec = MessageCodec::new();
/// let mut buf = BytesMut::from(&b"\x92\x01\xa1x\xc0"[..]);
/// assert_eq!(&codec.decode(&mut buf).unwrap().unwrap()[..], b"\x92\x01\xa1x");
/// let mut out = BytesMut::new();
/// assert!(codec.encode(&b"\x92\x01"[..], &mut out).is_err()); // incomplete
/// assert!(out.is_empty());
/// ```
#[derive(Debug, Clone)]
pub struct MessageCodec {
    decode: DecodeOptions,
    splitter: Splitter,
}

impl Default for MessageCodec {
    fn default() -> Self {
        Self::with_options(default_decode())
    }
}

impl MessageCodec {
    /// Frames of at most [`DEFAULT_MAX_FRAME_LEN`], checked strictly when
    /// encoding.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A codec with `decode` (its `max_message_len` is the frame limit; the
    /// rest applies to the encoder's check).
    #[must_use]
    pub fn with_options(decode: DecodeOptions) -> Self {
        MessageCodec {
            decode,
            splitter: Splitter::default(),
        }
    }
}

impl Decoder for MessageCodec {
    type Item = BytesMut;
    type Error = DecodeError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>, DecodeError> {
        Ok(self.splitter.split(src, &self.decode)?.map(|(msg, _)| msg))
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>, DecodeError> {
        match self.decode(src)? {
            Some(v) => Ok(Some(v)),
            None => self.splitter.eof(src).map(|()| None),
        }
    }
}

impl Encoder<&[u8]> for MessageCodec {
    type Error = EncodeError;

    /// Writes `item` if it is exactly one message the decoder accepts;
    /// `dst` is unchanged otherwise.
    fn encode(&mut self, item: &[u8], dst: &mut BytesMut) -> Result<(), EncodeError> {
        check_bytes_frame(item, &self.decode)?;
        dst.extend_from_slice(item);
        Ok(())
    }
}

impl Encoder<bytes::Bytes> for MessageCodec {
    type Error = EncodeError;

    fn encode(&mut self, item: bytes::Bytes, dst: &mut BytesMut) -> Result<(), EncodeError> {
        <Self as Encoder<&[u8]>>::encode(self, &item, dst)
    }
}

/// Checks that `bytes` is exactly one message the decoder with `decode`
/// accepts: within the frame limit, complete, nothing after it, and valid.
fn check_bytes_frame(bytes: &[u8], decode: &DecodeOptions) -> Result<(), EncodeError> {
    let limit = decode.message_len_limit();
    if bytes.len() > limit {
        return Err(EncodeError::new(EncodeErrorKind::MessageTooLong { limit }));
    }
    match Framer::default().advance(bytes, limit).map_err(refused)? {
        Step::Done(n) if n == bytes.len() => {}
        _ => {
            return Err(EncodeError::custom_message(
                "not exactly one complete MessagePack object",
            ));
        }
    }
    crate::decode::validate_message(bytes, decode).map_err(refused)
}

/// Encodes any `Serialize` type and decodes `T` with serde, one frame per
/// call (frames of at most [`DEFAULT_MAX_FRAME_LEN`] by default). The
/// caller's `Serialize` / `Deserialize` code runs in the call and is not
/// bounded by the codec; for `Value` use [`ValueCodec`].
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_msgpack::codec::SerdeCodec;
///
/// let mut codec = SerdeCodec::<(u8, String)>::new();
/// let mut buf = BytesMut::new();
/// codec.encode(&(1u8, "a".to_string()), &mut buf).unwrap();
/// assert_eq!(codec.decode(&mut buf).unwrap(), Some((1, "a".to_string())));
/// ```
#[cfg(feature = "serde")]
#[derive(Debug)]
pub struct SerdeCodec<T> {
    decode: DecodeOptions,
    encode: EncodeOptions,
    splitter: Splitter,
    _type: core::marker::PhantomData<fn() -> T>,
}

#[cfg(feature = "serde")]
impl<T> Clone for SerdeCodec<T> {
    fn clone(&self) -> Self {
        SerdeCodec {
            decode: self.decode,
            encode: self.encode,
            splitter: self.splitter.clone(),
            _type: core::marker::PhantomData,
        }
    }
}

#[cfg(feature = "serde")]
impl<T> Default for SerdeCodec<T> {
    fn default() -> Self {
        Self::with_options(default_decode(), EncodeOptions::SMALLEST)
    }
}

#[cfg(feature = "serde")]
impl<T> SerdeCodec<T> {
    /// Strict decoding, smallest encoding.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A codec with the given options (struct and variant representation
    /// included).
    #[must_use]
    pub fn with_options(decode: DecodeOptions, encode: EncodeOptions) -> Self {
        SerdeCodec {
            decode,
            encode,
            splitter: Splitter::default(),
            _type: core::marker::PhantomData,
        }
    }
}

#[cfg(feature = "serde")]
impl<T: serde::de::DeserializeOwned> Decoder for SerdeCodec<T> {
    type Item = T;
    type Error = DecodeError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<T>, DecodeError> {
        match self.splitter.split(src, &self.decode)? {
            Some((msg, at)) => crate::from_slice_with(&msg, &self.decode)
                .map(Some)
                .map_err(|e| e.shifted(at)),
            None => Ok(None),
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<T>, DecodeError> {
        match self.decode(src)? {
            Some(v) => Ok(Some(v)),
            None => self.splitter.eof(src).map(|()| None),
        }
    }
}

#[cfg(feature = "serde")]
impl<T, U: serde::Serialize + ?Sized> Encoder<&U> for SerdeCodec<T> {
    type Error = EncodeError;

    /// Serializes into memory (at most the frame limit), checks the frame
    /// against the decoder's settings, then writes it; `dst` is unchanged
    /// on error. The caller's `Serialize` runs in the call, unbounded by the
    /// codec.
    fn encode(&mut self, item: &U, dst: &mut BytesMut) -> Result<(), EncodeError> {
        let opts = self.encode.for_decoder(&self.decode);
        let bytes = crate::serde_impl::ser::serialize_limited(item, &opts)?;
        check_bytes_frame(&bytes, &self.decode)?;
        dst.extend_from_slice(&bytes);
        Ok(())
    }
}
