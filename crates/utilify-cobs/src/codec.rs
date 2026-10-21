//! `tokio_util::codec` support.

use bytes::{Buf, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

use crate::slice::{decode_in_place, decoded_len, encode_to_buf, max_encoded_len};
use crate::{Error, ErrorKind, Options, Result};

/// A [`tokio_util::codec`] codec for `0x00`-delimited COBS frames.
///
/// This is a frame-only codec: decoding yields the raw decoded bytes of each
/// frame as a [`BytesMut`], decoded in place in the read buffer (no copy),
/// and does nothing else with them. Encoding accepts anything that is
/// `AsRef<[u8]>` (`&[u8]`, `Vec<u8>`, `Bytes`, …) and appends the encoded
/// frame and its `0x00` delimiter.
///
/// The options are applied as in [`Decoder`](crate::Decoder):
/// [`Options::lenient`], [`Options::skip_empty_frames`] and
/// [`Options::max_frame_len`] (default 1 MiB, applied in both directions:
/// the encoder refuses payloads its decoder would reject).
///
/// # Work per call
///
/// `tokio_util` calls [`Decoder::decode`] and [`Encoder::encode`]
/// synchronously, so each call handles at most one frame, and the frame
/// limit bounds the work:
///
/// - `decode` searches for the delimiter only within the first `W =
///   max_frame_len * 255 / 254 + 2` (about) bytes of the frame, the most any
///   frame within the limit can take. With no delimiter there, it reports
///   [`ErrorKind::FrameTooLong`] and discards the frame up to its delimiter,
///   at most `D = max(W, 64 KiB)` more bytes per call; if more of that frame
///   is buffered, the next call continues discarding and reports the error
///   again (with no position), so a call never runs on.
/// - With [`Options::skip_empty_frames`], `decode` skips at most
///   [`CobsCodec::MAX_SKIPPED_EMPTY_FRAMES`] empty frames per call. If more
///   follow, the next one is returned as an empty frame instead of skipped,
///   so the call returns (`tokio_util` calls `decode` again right away, and
///   `decode_eof` at the end of input) and no input is left waiting.
///   Without the option, each empty frame is its own call
///   ([`ErrorKind::Empty`], or an empty frame under [`Options::lenient`]).
/// - `encode` encodes one payload of at most `max_frame_len` bytes.
///
/// So one call looks at no more than about `W + D` bytes plus 64 Ki
/// delimiters. With the default 1 MiB limit that is at most about 3 ms on a
/// current desktop CPU (release build; about 1 ms for a full 1 MiB frame).
/// The work grows with the limit: raise it with care.
///
/// The read buffer never holds more than about `W` bytes of an unfinished
/// frame after `decode` returns `Ok(None)`: past that, the codec reports
/// [`ErrorKind::FrameTooLong`] and discards input up to the next delimiter.
///
/// Note that `tokio_util::codec::FramedRead` ends the stream after the first
/// error; use `utilify_cobs::tokio::FrameReader` (feature `tokio`) to keep reading
/// after bad frames.
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_cobs::{CobsCodec, Options};
///
/// let mut codec = CobsCodec::new(Options::STANDARD);
/// let mut wire = BytesMut::new();
/// codec.encode(&b"\x11\x00"[..], &mut wire).unwrap();
/// assert_eq!(&wire[..], b"\x02\x11\x01\x00");
/// let frame = codec.decode(&mut wire).unwrap().unwrap();
/// assert_eq!(&frame[..], b"\x11\x00");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CobsCodec {
    opts: Options,
    /// Bytes of the read buffer already searched for a delimiter.
    scanned: usize,
    /// Discarding up to the next delimiter after an over-long frame.
    discard: bool,
}

impl Default for CobsCodec {
    fn default() -> Self {
        Self::new(Options::STANDARD)
    }
}

impl CobsCodec {
    /// A codec with the given options ([`Options::delimiter`] is ignored:
    /// frames are always `0x00`-delimited).
    #[must_use]
    pub const fn new(opts: Options) -> Self {
        Self {
            opts,
            scanned: 0,
            discard: false,
        }
    }

    /// The options in use.
    #[must_use]
    pub const fn options(&self) -> &Options {
        &self.opts
    }

    fn too_long(&self, position: Option<usize>) -> Error {
        Error::new(
            ErrorKind::FrameTooLong {
                limit: self.opts.max_frame_len,
            },
            position,
        )
    }

    /// Decode one frame body (without its delimiter) in place.
    fn finish_frame(&self, mut frame: BytesMut) -> Result<Option<BytesMut>> {
        // Report an over-long frame before its other errors, as the
        // streaming `Decoder` does: count the bytes decoded before the end
        // of the frame. Only needed when the frame could be too long.
        if frame.len() > self.opts.max_frame_len {
            let before_end = decoded_len(&frame, &Options::STANDARD.lenient(true))?;
            if before_end > self.opts.max_frame_len {
                return Err(self.too_long(None));
            }
        }
        let n = decode_in_place(&mut frame, &self.opts.delimiter(false))?;
        if n > self.opts.max_frame_len {
            return Err(self.too_long(None));
        }
        frame.truncate(n);
        Ok(Some(frame))
    }
}

/// Fewest decoded bytes that `encoded` bytes of any frame can produce: each
/// `0xFF` block (255 bytes) loses its code byte, and every other code byte
/// but the last is replaced by an implied zero.
const fn min_decoded_len(encoded: usize) -> usize {
    encoded.saturating_sub(encoded / 255 + 1)
}

/// The shortest frame body (without delimiter) that cannot decode to
/// `max` bytes or fewer: the delimiter search window.
fn frame_window(max: usize) -> usize {
    let mut n = max.saturating_add(max / 254).saturating_add(1);
    while n > 0 && min_decoded_len(n - 1) > max {
        n -= 1;
    }
    while n < usize::MAX && min_decoded_len(n) <= max {
        n += 1;
    }
    n
}

/// Position of the first `0x00` in `hay`.
fn find_zero(hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == 0)
}

impl CobsCodec {
    /// Most empty frames [`Decoder::decode`] skips in one call under
    /// [`Options::skip_empty_frames`]; the one after them is returned as an
    /// empty frame.
    pub const MAX_SKIPPED_EMPTY_FRAMES: usize = 64 * 1024;

    /// Bytes of an over-long frame discarded per call when the frame limit
    /// is small (otherwise the search window).
    const MIN_DISCARD: usize = 64 * 1024;

    /// Discard the rest of an over-long frame, at most `window` bytes.
    /// `true` when its delimiter was found (and dropped).
    fn discard_rest(&mut self, src: &mut BytesMut, window: usize) -> bool {
        let n = src.len().min(window);
        match find_zero(&src[..n]) {
            Some(i) => {
                src.advance(i + 1);
                self.discard = false;
                true
            }
            None => {
                src.advance(n);
                false
            }
        }
    }
}

impl Decoder for CobsCodec {
    type Item = BytesMut;
    type Error = Error;

    /// Decode the next frame; see [`CobsCodec`] for the work done per call.
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>> {
        let window = frame_window(self.opts.max_frame_len);
        let discard = window.max(Self::MIN_DISCARD);
        if self.discard && !self.discard_rest(src, discard) {
            if src.is_empty() {
                return Ok(None);
            }
            // More of the over-long frame is buffered than one call
            // discards: report it again rather than run on.
            return Err(self.too_long(None));
        }
        if self.opts.skip_empty_frames && self.scanned == 0 {
            let limit = Self::MAX_SKIPPED_EMPTY_FRAMES;
            let head = &src[..src.len().min(limit + 1)];
            let zeros = head.iter().position(|&b| b != 0).unwrap_or(head.len());
            if zeros > limit {
                // Return the next empty frame rather than skip on.
                src.advance(limit + 1);
                return Ok(Some(BytesMut::new()));
            }
            src.advance(zeros);
        }
        let from = self.scanned.min(src.len());
        let end = src.len().min(window);
        let Some(found) = find_zero(&src[from..end.max(from)]) else {
            if src.len() >= window {
                // No delimiter where a frame within the limit would have
                // one: this frame cannot fit. Drop it up to its delimiter.
                self.scanned = 0;
                src.advance(window);
                self.discard = true;
                self.discard_rest(src, discard);
                return Err(self.too_long(Some(window)));
            }
            self.scanned = src.len();
            return Ok(None);
        };
        let end = from + found;
        self.scanned = 0;
        let mut frame = src.split_to(end + 1);
        frame.truncate(end);
        self.finish_frame(frame)
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>> {
        if let Some(frame) = self.decode(src)? {
            return Ok(Some(frame));
        }
        self.scanned = 0;
        if self.discard || src.is_empty() {
            self.discard = false;
            src.clear();
            return Ok(None);
        }
        let frame = src.split_to(src.len());
        if self.opts.lenient {
            return self.finish_frame(frame);
        }
        // As in `Decoder`, an over-long frame is reported as such even when
        // it is also cut off.
        if frame.len() > self.opts.max_frame_len
            && decoded_len(&frame, &Options::STANDARD.lenient(true))? > self.opts.max_frame_len
        {
            return Err(self.too_long(None));
        }
        Err(Error::at(ErrorKind::MissingDelimiter, frame.len()))
    }
}

impl<T: AsRef<[u8]>> Encoder<T> for CobsCodec {
    type Error = Error;

    /// Encode one payload of at most [`Options::max_frame_len`] bytes.
    fn encode(&mut self, item: T, dst: &mut BytesMut) -> Result<()> {
        let payload = item.as_ref();
        if payload.len() > self.opts.max_frame_len {
            return Err(self.too_long(None));
        }
        let opts = self.opts.delimiter(true);
        dst.reserve(max_encoded_len(payload.len(), &opts));
        encode_to_buf(payload, dst, &opts).map(|_| ())
    }
}
