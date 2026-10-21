//! Incremental (streaming) decoder: a state machine fed one byte or one
//! chunk at a time, and a frame buffer on top of it.

use crate::slice::MAX_CODE;
use crate::{Error, ErrorKind, Options, Result, Variant};

/// What one input byte produced. Returned by [`Decoder::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Event {
    /// The byte was consumed and produced no output (a code byte, a skipped
    /// empty frame, or a byte discarded while resynchronising).
    Pending,
    /// One decoded byte of the current frame.
    Byte(u8),
    /// The `0x00` delimiter: the current frame is complete.
    FrameEnd {
        /// A final decoded byte to append before the frame is complete: under
        /// [`Variant::CobsR`] the last code byte can be the last data byte,
        /// which is only known once the frame ends.
        trailing: Option<u8>,
    },
}

/// Incremental COBS decoder for `0x00`-delimited frames: a state machine
/// that takes input one byte ([`push`](Self::push)) or one chunk at a time
/// and needs no buffer of its own. Works without `std` or `alloc`.
///
/// Decoding follows the paper exactly as the slice API does, frame by frame,
/// with [`Options::lenient`], [`Options::skip_empty_frames`] and
/// [`Options::max_frame_len`] applied. [`Options::delimiter`] is ignored:
/// frames always end at `0x00`.
///
/// After an error the decoder resynchronises: an error at a delimiter
/// affects only that frame; an over-long frame is reported as soon as it
/// crosses the limit and its remaining bytes are skipped up to the next
/// delimiter. Error positions are offsets into the current frame.
///
/// ```
/// use utilify_cobs::{Decoder, Event, Options};
/// let mut dec = Decoder::new(Options::STANDARD);
/// let mut frame = Vec::new();
/// for &b in b"\x03\x11\x22\x02\x33\x00" {
///     match dec.push(b).unwrap() {
///         Event::Pending => {}
///         Event::Byte(x) => frame.push(x),
///         Event::FrameEnd { trailing } => {
///             frame.extend(trailing);
///             assert_eq!(frame, b"\x11\x22\x00\x33");
///         }
///     }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Decoder {
    opts: Options,
    /// Encoded bytes of the current frame consumed so far.
    pos: usize,
    /// Decoded bytes emitted so far in the current frame.
    len: usize,
    /// Code of the current block; 0 before the first code byte of a frame.
    code: u8,
    /// Offset of the current code byte in the frame.
    code_pos: usize,
    /// Data bytes still expected in the current block.
    remaining: u8,
    /// Skipping to the next delimiter after an over-long frame.
    discard: bool,
    /// Terminal error of a failed [`Decoder::finish`], kept until reset.
    failed: Option<Error>,
}

/// How a chunk fed to [`Decoder::feed_with`] ended.
pub(crate) enum Fed {
    /// The whole chunk was consumed; the frame continues.
    More,
    /// A frame ended after `consumed` bytes; `trailing` is a last byte to
    /// append (COBS/R).
    Frame {
        consumed: usize,
        trailing: Option<u8>,
    },
    /// An error after `consumed` bytes.
    Error { consumed: usize, error: Error },
}

impl Decoder {
    /// A new decoder at the start of a frame.
    #[must_use]
    pub const fn new(opts: Options) -> Self {
        Self {
            opts,
            pos: 0,
            len: 0,
            code: 0,
            code_pos: 0,
            remaining: 0,
            discard: false,
            failed: None,
        }
    }

    /// The options in use.
    #[must_use]
    pub const fn options(&self) -> &Options {
        &self.opts
    }

    /// Forget the frame in progress (and any resynchronisation), so the
    /// next byte starts a new frame.
    pub fn reset(&mut self) {
        let opts = self.opts;
        *self = Self::new(opts);
    }

    /// `true` between frames: no bytes of a frame have been consumed since
    /// the last delimiter, and the decoder is not skipping input.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        self.pos == 0 && !self.discard
    }

    /// Decoded bytes produced so far in the current frame.
    #[must_use]
    pub const fn frame_len(&self) -> usize {
        self.len
    }

    /// Feed one byte.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Empty`], [`ErrorKind::Truncated`] (at the delimiter that
    /// ends a bad frame) or [`ErrorKind::FrameTooLong`]. The decoder stays
    /// usable.
    pub fn push(&mut self, byte: u8) -> Result<Event> {
        let mut out = None;
        match self.feed_with(&[byte], &mut |piece: &[u8]| out = piece.first().copied()) {
            Fed::More => Ok(out.map_or(Event::Pending, Event::Byte)),
            Fed::Frame { trailing, .. } => Ok(Event::FrameEnd { trailing }),
            Fed::Error { error, .. } => Err(error),
        }
    }

    /// Signal the end of input. A frame in progress is an error
    /// ([`ErrorKind::MissingDelimiter`]) unless [`Options::lenient`] is on, in
    /// which case it is completed as if the delimiter had arrived. Returns
    /// [`Event::Pending`] when there was no frame in progress, and leaves the
    /// decoder ready for new input.
    ///
    /// An error here is terminal: `finish`, [`push`](Self::push) and
    /// [`FrameDecoder::feed`] keep returning it (discarding their input)
    /// until [`reset`](Self::reset).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::MissingDelimiter`], or under [`Options::lenient`] the
    /// errors of [`Decoder::push`] for a frame end.
    pub fn finish(&mut self) -> Result<Event> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.discard || self.pos == 0 {
            self.reset();
            return Ok(Event::Pending);
        }
        let r = if self.opts.lenient {
            match self.end_frame() {
                Ok(Some(trailing)) => Ok(Event::FrameEnd { trailing }),
                Ok(None) => Ok(Event::Pending),
                Err(e) => Err(e),
            }
        } else {
            let position = self.pos;
            self.reset();
            Err(Error::at(ErrorKind::MissingDelimiter, position))
        };
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        r
    }

    fn limit_error(&mut self, position: usize) -> Error {
        self.discard = true;
        Error::at(
            ErrorKind::FrameTooLong {
                limit: self.opts.max_frame_len,
            },
            position,
        )
    }

    /// Handle a delimiter (or a lenient end of input). `Ok(None)` means the
    /// frame was an empty frame that is skipped.
    fn end_frame(&mut self) -> Result<Option<Option<u8>>> {
        let state = (self.code, self.remaining, self.code_pos, self.len);
        self.reset();
        let (code, remaining, code_pos, len) = state;
        if code == 0 {
            if self.opts.skip_empty_frames {
                return Ok(None);
            }
            if self.opts.lenient {
                return Ok(Some(None));
            }
            return Err(Error::at(ErrorKind::Empty, 0));
        }
        if remaining == 0 {
            // The final block's implied zero is the phantom zero (§III.B).
            return Ok(Some(None));
        }
        if self.opts.variant == Variant::CobsR {
            // COBS/R: the final code byte is the final data byte.
            if len >= self.opts.max_frame_len {
                return Err(Error::at(
                    ErrorKind::FrameTooLong {
                        limit: self.opts.max_frame_len,
                    },
                    code_pos,
                ));
            }
            return Ok(Some(Some(code)));
        }
        if self.opts.lenient {
            return Ok(Some(None));
        }
        let available = usize::from(code - 1 - remaining);
        Err(Error::at(
            ErrorKind::Truncated { code, available },
            code_pos,
        ))
    }

    /// Feed a chunk, passing decoded pieces to `emit`. Stops after the first
    /// completed frame or error.
    pub(crate) fn feed_with(&mut self, input: &[u8], emit: &mut impl FnMut(&[u8])) -> Fed {
        if let Some(e) = &self.failed {
            return Fed::Error {
                consumed: input.len(),
                error: e.clone(),
            };
        }
        let mut i = 0usize;
        while i < input.len() {
            let rest = &input[i..];
            if self.discard {
                match rest.iter().position(|&b| b == 0) {
                    Some(z) => {
                        i += z + 1;
                        self.reset();
                        continue;
                    }
                    None => return Fed::More,
                }
            }
            let b = rest[0];
            if b == 0 {
                i += 1;
                match self.end_frame() {
                    Ok(None) => continue,
                    Ok(Some(trailing)) => {
                        return Fed::Frame {
                            consumed: i,
                            trailing,
                        };
                    }
                    Err(error) => return Fed::Error { consumed: i, error },
                }
            }
            if self.remaining == 0 {
                // A code byte. The previous block's implied zero is real,
                // since more data follows (§III.A).
                if self.code != 0 && self.code != MAX_CODE {
                    if self.len >= self.opts.max_frame_len {
                        let error = self.limit_error(self.pos);
                        return Fed::Error {
                            consumed: i + 1,
                            error,
                        };
                    }
                    emit(&[0]);
                    self.len += 1;
                }
                self.code = b;
                self.remaining = b - 1;
                self.code_pos = self.pos;
                self.pos += 1;
                i += 1;
                continue;
            }
            // A run of data bytes, up to the end of the block or a zero.
            let max = rest.len().min(usize::from(self.remaining));
            let run = rest[..max].iter().position(|&x| x == 0).unwrap_or(max);
            let room = self.opts.max_frame_len.saturating_sub(self.len);
            if run > room {
                let error = self.limit_error(self.pos + room);
                return Fed::Error {
                    consumed: i + room + 1,
                    error,
                };
            }
            emit(&rest[..run]);
            self.len += run;
            self.pos += run;
            // `run <= remaining`, which is a u8.
            self.remaining -= run as u8;
            i += run;
        }
        Fed::More
    }
}

/// A [`Decoder`] with a frame buffer: collects each decoded frame in a
/// caller-provided buffer (`[u8; N]`, `&mut [u8]`, `Vec<u8>`, …) and hands
/// it out when the delimiter arrives. Works without `std` or `alloc`.
///
/// Frames longer than the buffer (or than [`Options::max_frame_len`], if
/// smaller) give [`ErrorKind::FrameTooLong`] and are skipped.
///
/// ```
/// use utilify_cobs::{FrameDecoder, Options};
/// let mut dec = FrameDecoder::new([0u8; 64], Options::STANDARD);
/// let mut input: &[u8] = b"\x02\x11\x01\x00\x04abc\x00";
/// let mut frames = Vec::new();
/// while !input.is_empty() {
///     let (used, frame) = dec.feed(input);
///     input = &input[used..];
///     if let Some(frame) = frame {
///         frames.push(frame.unwrap().to_vec());
///     }
/// }
/// assert_eq!(frames, [&b"\x11\x00"[..], b"abc"]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrameDecoder<B> {
    decoder: Decoder,
    buf: B,
    len: usize,
    complete: bool,
}

impl<B: AsMut<[u8]>> FrameDecoder<B> {
    /// A frame decoder writing frames into `buf`.
    pub fn new(mut buf: B, opts: Options) -> Self {
        let cap = buf.as_mut().len();
        let opts = opts.max_frame_len(if cap < opts.max_frame_len {
            cap
        } else {
            opts.max_frame_len
        });
        Self {
            decoder: Decoder::new(opts),
            buf,
            len: 0,
            complete: false,
        }
    }

    /// The options in use; [`Options::get_max_frame_len`] reflects the
    /// buffer size.
    #[must_use]
    pub const fn options(&self) -> &Options {
        self.decoder.options()
    }

    /// Forget the frame in progress.
    pub fn reset(&mut self) {
        self.decoder.reset();
        self.len = 0;
        self.complete = false;
    }

    /// Give back the buffer.
    pub fn into_inner(self) -> B {
        self.buf
    }

    fn begin(&mut self) {
        if self.complete {
            self.complete = false;
            self.len = 0;
        }
    }

    /// Feed one byte. Returns the decoded frame when this byte is its
    /// delimiter.
    ///
    /// # Errors
    ///
    /// As [`Decoder::push`]. The decoder stays usable.
    pub fn push(&mut self, byte: u8) -> Result<Option<&[u8]>> {
        match self.feed(&[byte]) {
            (_, None) => Ok(None),
            (_, Some(r)) => r.map(Some),
        }
    }

    /// Feed a chunk. Consumes input up to and including the delimiter of the
    /// first complete frame (or the byte that caused an error) and returns
    /// the number of bytes consumed together with that frame or error.
    /// Returns `(input.len(), None)` when the whole chunk was consumed and no
    /// frame completed; call again with the unconsumed rest otherwise.
    pub fn feed(&mut self, input: &[u8]) -> (usize, Option<Result<&[u8]>>) {
        self.begin();
        let buf = self.buf.as_mut();
        let len = &mut self.len;
        let fed = self.decoder.feed_with(input, &mut |piece: &[u8]| {
            // The decoder never emits past `max_frame_len`, which is at most
            // the buffer length; `get_mut` keeps this panic-free anyway.
            if let Some(dst) = buf.get_mut(*len..*len + piece.len()) {
                dst.copy_from_slice(piece);
            }
            *len += piece.len();
        });
        match fed {
            Fed::More => (input.len(), None),
            Fed::Frame { consumed, trailing } => (consumed, Some(Ok(self.complete(trailing)))),
            Fed::Error { consumed, error } => {
                self.len = 0;
                (consumed, Some(Err(error)))
            }
        }
    }

    fn complete(&mut self, trailing: Option<u8>) -> &[u8] {
        let buf = self.buf.as_mut();
        if let Some(b) = trailing {
            if let Some(slot) = buf.get_mut(self.len) {
                *slot = b;
            }
            self.len += 1;
        }
        self.complete = true;
        buf.get(..self.len).unwrap_or_default()
    }

    /// Signal the end of input; see [`Decoder::finish`]. Returns a final
    /// frame only under [`Options::lenient`].
    ///
    /// # Errors
    ///
    /// As [`Decoder::finish`].
    pub fn finish(&mut self) -> Result<Option<&[u8]>> {
        self.begin();
        match self.decoder.finish() {
            Ok(Event::FrameEnd { trailing }) => Ok(Some(self.complete(trailing))),
            Ok(_) => {
                self.len = 0;
                Ok(None)
            }
            Err(e) => {
                self.len = 0;
                Err(e)
            }
        }
    }
}
