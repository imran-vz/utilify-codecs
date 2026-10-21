//! Async adapters over tokio's [`AsyncRead`] / [`AsyncWrite`], mirroring
//! [`DecodeReader`](crate::DecodeReader) and
//! [`EncodeWriter`](crate::EncodeWriter): same buffering, limits and error
//! reporting. They never spawn tasks. Both require the wrapped stream to be
//! [`Unpin`]; wrap a `!Unpin` stream in `Box::pin(…)` first.
//!
//! # Cancellation and polling
//!
//! All progress lives in the adapters, not in the futures that poll them,
//! so every method is cancel-safe: dropping a `read`, `write`, `flush` or
//! `shutdown` future loses nothing and duplicates nothing.
//!
//! * Reading (`poll_read`, `poll_fill_buf`): input already read from the
//!   wrapped reader stays in the adapter until it is read. Read input is
//!   decoded in steps of at most 64 KiB, and for `poll_read` of no more
//!   than the caller's buffer has room for (at least 16 bytes), whatever
//!   the capacity; a poll returns once a step produced text. After 64 steps
//!   (inner reads and conversions) without text in one poll, the reader
//!   wakes the task and returns `Pending`.
//! * `poll_write`: `Pending` means none of the buffer was accepted;
//!   `Ready(Ok(n))` means its first `n` bytes were, and their output is
//!   written now or by later calls.
//! * `poll_flush`: writes all output so far, including characters the
//!   encoder holds back ([`Encoder::flush`](crate::Encoder::flush)).
//! * `poll_shutdown`: the first call requests finishing; from then on writes are
//!   rejected, also if the future is dropped. It returns `Ok` only once all
//!   output has been written and the wrapped writer has finished too. A
//!   data error (text ending inside a UTF-8 character, unencodable held-back
//!   text) is the terminal state: every later call returns it. An error of
//!   the wrapped writer is returned as is and may be retried.
//! * Each `poll_*` call of the writer makes at most 64 calls to the wrapped
//!   writer or encoding steps (successful short writes, `Interrupted`, the
//!   final inner flush, shutdown or close, and the encoding of at most
//!   64 KiB of `poll_write` input included) before it wakes the task and
//!   returns `Pending`.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> std::io::Result<()> {
//! use tokio::io::{AsyncReadExt, AsyncWriteExt};
//! use utilify_codepages::{CodePage, Options};
//! use utilify_codepages::tokio::{DecodeReader, EncodeWriter};
//!
//! let utf16 = CodePage::new(1201).unwrap();
//! let mut w = EncodeWriter::new(Vec::new(), utf16.encoder(Options::STRICT));
//! w.write_all("hé".as_bytes()).await?;
//! w.shutdown().await?;
//! let bytes = w.into_inner();
//! assert_eq!(bytes, b"\x00h\x00\xe9");
//!
//! let mut text = String::new();
//! DecodeReader::new(&bytes[..], utf16.decoder(Options::STRICT))
//!     .read_to_string(&mut text)
//!     .await?;
//! assert_eq!(text, "hé");
//! # Ok(())
//! # }
//! ```

use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use ::tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, ReadBuf};

use crate::io::{DEFAULT_CAPACITY, DecodeCore, EncodeCore, STEP};

/// Steps (an inner read, or the conversion of at most 64 KiB of read input)
/// per public `poll_*` call of the reader before it yields: input that
/// decodes to nothing, such as escape sequences, or a large buffer of read
/// input must not keep one poll running.
const STEPS_PER_POLL: usize = 64;
/// Inner write calls per public `poll_*` call of the writer before it
/// yields (a writer that accepts a few bytes at a time must not keep one
/// poll running).
const WRITES_PER_POLL: usize = 64;
use crate::{Decoder, Encoder};

/// Reads bytes in a code page from `R` and yields them as UTF-8 text
/// (async [`DecodeReader`](crate::DecodeReader)).
pub struct DecodeReader<R> {
    inner: R,
    core: DecodeCore,
}

impl<R: AsyncRead + Unpin> DecodeReader<R> {
    /// Wraps `inner`, decoding with `decoder`.
    pub fn new(inner: R, decoder: Decoder) -> Self {
        Self::with_capacity(DEFAULT_CAPACITY, inner, decoder)
    }

    /// As [`DecodeReader::new`], reading `capacity` bytes (at least 16) of
    /// input at a time; they are decoded in steps of at most 64 KiB.
    pub fn with_capacity(capacity: usize, inner: R, decoder: Decoder) -> Self {
        DecodeReader {
            inner,
            core: DecodeCore::new(capacity, decoder),
        }
    }
}

impl<R> DecodeReader<R> {
    /// The wrapped reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The wrapped reader.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The decoder.
    pub fn decoder(&self) -> &Decoder {
        &self.core.decoder
    }

    /// Unwraps the reader; text decoded but not yet read is lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: AsyncRead + Unpin> DecodeReader<R> {
    /// Fills the text buffer, converting at most `limit` bytes of input per
    /// step; one budget of [`STEPS_PER_POLL`] reads and conversions.
    fn poll_fill(&mut self, cx: &mut Context<'_>, limit: usize) -> Poll<io::Result<()>> {
        let mut budget = STEPS_PER_POLL;
        loop {
            if let Some(r) = self.core.ready() {
                return Poll::Ready(r);
            }
            if budget == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            budget -= 1;
            if !self.core.step(limit) {
                let mut buf = ReadBuf::new(self.core.input_buf());
                ready!(Pin::new(&mut self.inner).poll_read(cx, &mut buf))?;
                let n = buf.filled().len();
                self.core.feed(n);
            }
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncBufRead for DecodeReader<R> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        let this = self.get_mut();
        ready!(this.poll_fill(cx, STEP))?;
        Poll::Ready(Ok(this.core.available()))
    }

    fn consume(self: Pin<&mut Self>, amt: usize) {
        self.get_mut().core.consume(amt);
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for DecodeReader<R> {
    /// Decodes no more input per step than `buf` has room for (at least 16
    /// bytes, at most 64 KiB), so the work of a poll follows what it can
    /// return.
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_fill(cx, buf.remaining()))?;
        // Initialise no more of `buf` than the text that fits.
        let room = this.core.available().len().min(buf.remaining());
        let n = this.core.copy_to(buf.initialize_unfilled_to(room));
        buf.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl<R> fmt::Debug for DecodeReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodeReader")
            .field("decoder", &self.core.decoder)
            .finish_non_exhaustive()
    }
}

/// Takes UTF-8 text and writes it to `W` encoded in a code page (async
/// [`EncodeWriter`](crate::EncodeWriter)). `poll_shutdown` (`shutdown()`)
/// ends the encoding's shift state, then shuts `W` down; `poll_flush`
/// writes everything encoded so far.
pub struct EncodeWriter<W> {
    inner: W,
    core: EncodeCore,
}

impl<W: AsyncWrite + Unpin> EncodeWriter<W> {
    /// Wraps `inner`, encoding with `encoder`.
    pub fn new(inner: W, encoder: Encoder) -> Self {
        Self::with_capacity(DEFAULT_CAPACITY, inner, encoder)
    }

    /// As [`EncodeWriter::new`], encoding at most `capacity` bytes (at
    /// least 16, at most 64 KiB) of input per write.
    pub fn with_capacity(capacity: usize, inner: W, encoder: Encoder) -> Self {
        EncodeWriter {
            inner,
            core: EncodeCore::new(capacity, encoder),
        }
    }

    /// Charges one inner call to `budget`; when it is spent, wakes the task
    /// and returns `Pending`.
    fn charge(&mut self, cx: &mut Context<'_>, budget: &mut usize) -> Poll<()> {
        if *budget == 0 {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        *budget -= 1;
        Poll::Ready(())
    }

    /// Writes pending output, charging `budget` for every inner call
    /// (successful short writes and `Interrupted` included). When the
    /// budget is spent, wakes the task and returns `Pending`, keeping the
    /// rest pending.
    fn poll_pending(&mut self, cx: &mut Context<'_>, budget: &mut usize) -> Poll<io::Result<()>> {
        while !self.core.pending().is_empty() {
            if *budget == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            *budget -= 1;
            match ready!(Pin::new(&mut self.inner).poll_write(cx, self.core.pending())) {
                Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                Ok(n) => self.core.advance(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
        Poll::Ready(Ok(()))
    }
}

impl<W> EncodeWriter<W> {
    /// The wrapped writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The wrapped writer.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// The encoder.
    pub fn encoder(&self) -> &Encoder {
        &self.core.encoder
    }

    /// Unwraps the writer. Shut the writer down first, or output that ends
    /// the shift state (and anything not yet flushed) is lost.
    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for EncodeWriter<W> {
    /// Accepts input once the output pending from earlier calls has been
    /// written. Cancel-safe: on `Pending` nothing of `buf` was accepted; on
    /// `Ready(Ok(n))` the first `n` bytes were (their output is written now
    /// or by the next call).
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let mut budget = WRITES_PER_POLL;
        ready!(this.poll_pending(cx, &mut budget))?;
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        // Encoding a step of input is charged like an inner call.
        ready!(this.charge(cx, &mut budget));
        let n = this.core.accept(buf)?;
        // Start writing; what is not written yet (budget spent, `W` not
        // ready, or an error of `W`, reported by the next call) stays
        // pending. The input is accepted either way.
        let _ = this.poll_pending(cx, &mut budget);
        Poll::Ready(Ok(n))
    }

    /// Writes everything encoded so far, including the characters the
    /// encoder holds back ([`Encoder::flush`]), then flushes `W`.
    /// Cancel-safe: progress is kept in the adapter.
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = WRITES_PER_POLL;
        ready!(this.poll_pending(cx, &mut budget))?;
        this.core.flush_encoder()?;
        ready!(this.poll_pending(cx, &mut budget))?;
        ready!(this.charge(cx, &mut budget));
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    /// Ends the encoding's shift state, writes everything, then shuts down `W`.
    /// The first call requests finishing: from then on writes are rejected,
    /// even if this future is dropped. A data error (the text ended inside
    /// a UTF-8 character, or held-back text is unencodable) is returned by
    /// every call; an error of `W` may be retried, and the retry writes all
    /// outstanding bytes. Cancel-safe.
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = WRITES_PER_POLL;
        this.core.finish_encoding()?;
        ready!(this.poll_pending(cx, &mut budget))?;
        ready!(this.charge(cx, &mut budget));
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

impl<W> fmt::Debug for EncodeWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodeWriter")
            .field("encoder", &self.core.encoder)
            .finish_non_exhaustive()
    }
}
