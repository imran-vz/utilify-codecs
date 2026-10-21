//! Runtime-independent state shared by the sync and async frame readers and
//! writers.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use crate::decoder::{Decoder, Event, Fed};
use crate::encoder::Encoder;
use crate::{Error, ErrorKind, Options, Result};

/// Size of the read buffer of the frame readers.
const READ_BUF: usize = 8 * 1024;

/// Read side: a read buffer, the decoder and the frame being assembled.
#[derive(Debug)]
pub(crate) struct ReadCore {
    decoder: Decoder,
    buf: Box<[u8]>,
    start: usize,
    end: usize,
    frame: Vec<u8>,
    complete: bool,
}

/// What [`ReadCore::step`] found in the buffered bytes.
pub(crate) enum Step {
    /// The buffer is exhausted; read more into [`ReadCore::spare`].
    NeedInput,
    /// A frame is ready in [`ReadCore::frame`].
    Frame,
    /// A decoding error (the reader stays usable).
    Error(Error),
}

impl ReadCore {
    pub(crate) fn new(opts: Options) -> Self {
        Self {
            decoder: Decoder::new(opts),
            buf: vec![0u8; READ_BUF].into_boxed_slice(),
            start: 0,
            end: 0,
            frame: Vec::new(),
            complete: false,
        }
    }

    pub(crate) fn options(&self) -> &Options {
        self.decoder.options()
    }

    pub(crate) fn frame(&self) -> &[u8] {
        &self.frame
    }

    pub(crate) fn take_frame(&mut self) -> Vec<u8> {
        self.complete = false;
        core::mem::take(&mut self.frame)
    }

    /// Bytes read from the source but not yet decoded.
    pub(crate) fn buffered(&self) -> &[u8] {
        &self.buf[self.start..self.end]
    }

    /// Decode buffered input up to the next frame or error.
    pub(crate) fn step(&mut self) -> Step {
        if self.complete {
            self.complete = false;
            self.frame.clear();
        }
        if self.start == self.end {
            return Step::NeedInput;
        }
        let frame = &mut self.frame;
        let fed = self
            .decoder
            .feed_with(&self.buf[self.start..self.end], &mut |piece: &[u8]| {
                frame.extend_from_slice(piece);
            });
        match fed {
            Fed::More => {
                self.start = self.end;
                Step::NeedInput
            }
            Fed::Frame { consumed, trailing } => {
                self.start += consumed;
                self.frame.extend(trailing);
                self.complete = true;
                Step::Frame
            }
            Fed::Error { consumed, error } => {
                self.start += consumed;
                self.frame.clear();
                Step::Error(error)
            }
        }
    }

    /// Space to read into; only call after [`Step::NeedInput`].
    pub(crate) fn spare(&mut self) -> &mut [u8] {
        self.start = 0;
        self.end = 0;
        &mut self.buf
    }

    /// Record that `n` bytes were read into [`ReadCore::spare`].
    pub(crate) fn filled(&mut self, n: usize) {
        self.end = n.min(self.buf.len());
    }

    /// The source reported end of input. `Ok(true)`: a final frame (lenient
    /// only) is ready.
    pub(crate) fn eof(&mut self) -> Result<bool> {
        match self.decoder.finish() {
            Ok(Event::FrameEnd { trailing }) => {
                self.frame.extend(trailing);
                self.complete = true;
                Ok(true)
            }
            Ok(_) => {
                self.frame.clear();
                Ok(false)
            }
            Err(e) => {
                // A reader reports a cut-off final frame once; the source
                // is then at a clean end.
                self.decoder.reset();
                self.frame.clear();
                Err(e)
            }
        }
    }
}

/// Payload bytes encoded per refill of the write buffer.
const ENCODE_CHUNK: usize = 8 * 1024;

/// Capacity of the write buffer, reserved once: one refill's output is at
/// most `ENCODE_CHUNK` bytes, a code byte per 254 of them, a held-back
/// block (255 bytes) and the frame's end (`0x01` phantom and `0x00`).
const WRITE_BUF: usize = ENCODE_CHUNK + ENCODE_CHUNK / 254 + 255 + 3;

/// Write side: a frame being encoded piece by piece, and the encoded bytes
/// not yet accepted by the sink.
///
/// A frame is taken from the caller's `payload` slice as the sink accepts
/// its encoded bytes, never encoded whole into memory. If the call that
/// borrowed `payload` ends before the frame is complete (an I/O error after
/// part of it went out, or a cancelled future), [`Outgoing`] copies the
/// not-yet-encoded rest into the core, and later calls finish it from
/// there.
#[derive(Debug)]
pub(crate) struct WriteCore {
    opts: Options,
    encoder: Encoder,
    /// Encoded bytes; `buf[written..]` is not yet accepted by the sink.
    buf: Vec<u8>,
    written: usize,
    /// A frame is in progress: payload bytes from `pos` on are not encoded.
    open: bool,
    pos: usize,
    /// Copy of the open frame's payload once its caller has gone (`pos`
    /// indexes it); `None` while the caller's slice is still borrowed.
    retained: Option<Vec<u8>>,
    /// The sink has accepted bytes of the open (or just finished) frame.
    started: bool,
    /// Error of a frame that was accepted but not fully sent, reported by
    /// the next call (the `Write` contract: an `Err` accepts nothing).
    deferred: Option<Error>,
}

impl WriteCore {
    pub(crate) fn new(opts: Options) -> Self {
        Self {
            opts,
            encoder: Encoder::new(opts.delimiter(true)),
            buf: Vec::new(),
            written: 0,
            open: false,
            pos: 0,
            retained: None,
            started: false,
            deferred: None,
        }
    }

    /// Report the deferred error of an earlier call, once.
    pub(crate) fn take_deferred(&mut self) -> Result<()> {
        match self.deferred.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub(crate) fn options(&self) -> &Options {
        &self.opts
    }

    /// Encoded bytes still to be written (only the encoded part of an open
    /// frame).
    pub(crate) fn pending(&self) -> &[u8] {
        &self.buf[self.written..]
    }

    /// Whether any part of a frame is still to be written: encoded bytes or
    /// payload not yet encoded.
    pub(crate) fn has_pending(&self) -> bool {
        self.open || self.written < self.buf.len()
    }

    /// Whether [`WriteCore::refill`] is needed before anything can be
    /// written.
    pub(crate) fn needs_refill(&self) -> bool {
        self.open && self.written == self.buf.len()
    }

    pub(crate) fn advance(&mut self, n: usize) {
        self.written = (self.written + n).min(self.buf.len());
        self.started |= n > 0;
        if self.written == self.buf.len() {
            self.buf.clear();
            self.written = 0;
        }
    }

    /// Start `payload` as the next frame. Only call with nothing pending
    /// (`!has_pending()`). Checks the frame limit before anything else.
    pub(crate) fn begin(&mut self, payload: &[u8]) -> Result<()> {
        debug_assert!(!self.has_pending());
        if payload.len() > self.opts.max_frame_len {
            return Err(Error::new(
                ErrorKind::FrameTooLong {
                    limit: self.opts.max_frame_len,
                },
                None,
            ));
        }
        self.encoder.reset();
        self.buf.clear();
        self.written = 0;
        self.open = true;
        self.pos = 0;
        self.retained = None;
        self.started = false;
        Ok(())
    }

    /// Encode the next piece of the open frame (at most `limit` payload
    /// bytes, and [`ENCODE_CHUNK`]) into the empty write buffer, finishing
    /// the frame when its payload is used up. `borrowed` is the payload
    /// given to [`WriteCore::begin`]; it is ignored (pass `&[]`) once the
    /// rest was retained. Returns the payload bytes consumed.
    pub(crate) fn refill(&mut self, borrowed: &[u8], limit: usize) -> Result<usize> {
        debug_assert!(self.needs_refill());
        let src: &[u8] = match &self.retained {
            Some(rest) => rest,
            None => borrowed,
        };
        let rest = src.get(self.pos..).unwrap_or_default();
        let piece = &rest[..rest.len().min(limit.min(ENCODE_CHUNK))];
        let buf = &mut self.buf;
        if buf.capacity() < WRITE_BUF {
            buf.reserve_exact(WRITE_BUF);
        }
        let mut sink = |block: &[u8]| -> Result<()> {
            buf.extend_from_slice(block);
            Ok(())
        };
        let (n, r) = self.encoder.encode(piece, &mut sink);
        let finished = match r {
            Ok(()) if n == rest.len() => self.encoder.finish(&mut sink).map(|()| true),
            Ok(()) => Ok(false),
            Err(e) => Err(e),
        };
        self.pos += n;
        match finished {
            Ok(done) => {
                if done {
                    self.open = false;
                    self.pos = 0;
                    self.retained = None;
                }
                Ok(n)
            }
            Err(e) => {
                // Unreachable: `begin` checked the frame limit. Drop the
                // frame rather than send part of it.
                self.abandon();
                Err(e)
            }
        }
    }

    /// Drop the frame in progress and its encoded bytes.
    fn abandon(&mut self) {
        self.encoder.reset();
        self.buf.clear();
        self.written = 0;
        self.open = false;
        self.pos = 0;
        self.retained = None;
    }

    /// Sending the frame started by [`WriteCore::begin`] failed with `e`.
    /// If none of it was accepted, the frame is dropped and `e` returned
    /// (nothing accepted); otherwise the frame is accepted, its rest stays
    /// pending, and `e` is reported by the next call.
    pub(crate) fn frame_failed(&mut self, e: Error) -> Result<()> {
        if self.started {
            self.deferred = Some(e);
            Ok(())
        } else {
            self.abandon();
            Err(e)
        }
    }

    /// The call that borrowed `payload` is ending: keep the rest of an
    /// unfinished frame. Copies at most [`Options::max_frame_len`] bytes.
    fn retain(&mut self, payload: &[u8]) {
        if self.open && self.retained.is_none() {
            self.retained = Some(payload.get(self.pos..).unwrap_or_default().to_vec());
            self.pos = 0;
        }
    }
}

/// A frame write in progress: gives access to the [`WriteCore`] and, when
/// dropped (the call returned, failed or was cancelled), retains the rest of
/// an unfinished frame so that no torn frame is left on the wire.
pub(crate) struct Outgoing<'a> {
    pub(crate) core: &'a mut WriteCore,
    pub(crate) payload: &'a [u8],
}

impl Drop for Outgoing<'_> {
    fn drop(&mut self) {
        self.core.retain(self.payload);
    }
}

/// Inner calls (`poll_read`, `poll_write`, `poll_flush`, `poll_shutdown` /
/// `poll_close`, successful or `Interrupted`) allowed in one outer poll.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) const CALLS_PER_POLL: usize = 16;

/// Bytes handed to the inner writer in one outer poll.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) const BYTES_PER_POLL: usize = 64 * 1024;

/// Payload bytes encoded in one outer poll of an async writer. Encoding
/// stays ahead of the inner writer by at most one 8 KiB piece, so this
/// does not limit a fast writer below [`BYTES_PER_POLL`].
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) const ENCODE_PER_POLL: usize = 2 * BYTES_PER_POLL;

/// The work allowed in one outer poll of an async reader or writer. One
/// budget is created per poll of a public future and threaded through every
/// phase of it (draining an earlier frame, writing, flushing, shutting
/// down), so the total per poll is bounded (LIBRARY_STANDARD §3).
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) struct Budget {
    calls: usize,
    bytes: usize,
    encode: usize,
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
impl Budget {
    pub(crate) fn new() -> Self {
        Self {
            calls: CALLS_PER_POLL,
            bytes: BYTES_PER_POLL,
            encode: ENCODE_PER_POLL,
        }
    }

    /// Charge one inner call. `false` when the budget is spent: the caller
    /// must wake the task and return `Pending`.
    pub(crate) fn call(&mut self, cx: &core::task::Context<'_>) -> bool {
        if self.calls == 0 || self.bytes == 0 {
            cx.waker().wake_by_ref();
            return false;
        }
        self.calls -= 1;
        true
    }

    /// How many bytes the next write may offer.
    pub(crate) fn allowance(&self) -> usize {
        self.bytes
    }

    pub(crate) fn wrote(&mut self, n: usize) {
        self.bytes = self.bytes.saturating_sub(n);
    }

    /// How many payload bytes may still be encoded. `0` when that budget is
    /// spent: the task has been woken, and the caller must return `Pending`.
    pub(crate) fn encode_allowance(&self, cx: &core::task::Context<'_>) -> usize {
        if self.encode == 0 {
            cx.waker().wake_by_ref();
        }
        self.encode
    }

    pub(crate) fn encoded(&mut self, n: usize) {
        self.encode = self.encode.saturating_sub(n);
    }
}

/// Write the pending bytes of a [`WriteCore`] to an async writer within
/// `budget`, encoding the rest of an open frame piece by piece: every inner
/// call is charged, no call is offered more than the remaining byte
/// allowance, and encoding is charged to the encode allowance. `payload` is
/// as for [`WriteCore::refill`]. `write` performs one inner `poll_write`.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) fn drain(
    core: &mut WriteCore,
    payload: &[u8],
    cx: &mut core::task::Context<'_>,
    budget: &mut Budget,
    mut write: impl FnMut(
        &mut core::task::Context<'_>,
        &[u8],
    ) -> core::task::Poll<std::io::Result<usize>>,
) -> core::task::Poll<Result<()>> {
    use core::task::Poll;
    use std::io;
    loop {
        if core.needs_refill() {
            let allowed = budget.encode_allowance(cx);
            if allowed == 0 {
                return Poll::Pending;
            }
            match core.refill(payload, allowed) {
                Ok(n) => budget.encoded(n),
                Err(e) => return Poll::Ready(Err(e)),
            }
            continue;
        }
        if core.pending().is_empty() {
            return Poll::Ready(Ok(()));
        }
        if !budget.call(cx) {
            return Poll::Pending;
        }
        let pending = core.pending();
        let chunk = &pending[..pending.len().min(budget.allowance())];
        match write(cx, chunk) {
            Poll::Ready(Ok(0)) => {
                return Poll::Ready(Err(Error::from(io::Error::from(io::ErrorKind::WriteZero))));
            }
            Poll::Ready(Ok(n)) => {
                core.advance(n);
                budget.wrote(n);
            }
            Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
            Poll::Ready(Err(e)) => return Poll::Ready(Err(Error::from(e))),
            Poll::Pending => return Poll::Pending,
        }
    }
}
