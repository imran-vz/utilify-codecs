//! Async streaming over `futures-io` (feature `futures-io`).
//!
//! The same adapters as the crate root's [`EncoderWriter`](crate::EncoderWriter)
//! and [`DecoderReader`](crate::DecoderReader), with the same options,
//! buffers and errors, over [`AsyncWrite`] and [`AsyncRead`]. The encoder is
//! finished by [`poll_close`](AsyncWrite::poll_close) (`close()`
//! with `futures_util::io::AsyncWriteExt`). Inner types must be [`Unpin`]; wrap
//! others in `Box::pin`.
//! After an error of the inner writer, `poll_write`, `poll_flush` and
//! `poll_close` may be retried (like `std::io::BufWriter`): the retry writes all
//! outstanding output, calls the inner `poll_close` again, and returns `Ok` only
//! once everything has been written. Decoding errors are sticky: once
//! returned, every later read returns the same error.
//!
//! Cooperative: each `poll_*` call makes at most 16 inner calls (reads; or
//! writes, then the inner flush or close, on one shared budget), each
//! successful short read or write and each `Interrupted` (retried by the
//! encoder) counting as one, then wakes the task and returns `Pending`,
//! keeping all state in the adapter.
//!
//! # Cancel safety
//!
//! All progress lives in the adapter (encoder / decoder state, buffered
//! input and output), never in a future, so dropping a pending operation
//! loses nothing:
//!
//! - `read` on a `DecoderReader` is cancel-safe: if the future is dropped
//!   before completing, no decoded bytes were handed out and none are lost.
//! - `write` on an `EncoderWriter` is cancel-safe: bytes count as accepted
//!   only when it returns `Ready(Ok(n))`; dropped earlier, none of that
//!   call's bytes were taken.
//! - `flush` and `close` are cancel-safe: calling again resumes draining
//!   the buffered output; finalisation runs once and its outcome is kept.
//! - Combinators that loop over these (`read_exact`, `read_to_end`,
//!   `write_all`) are not cancel-safe, as documented for `futures_util::AsyncReadExt` and its
//!   writer counterpart: bytes moved before cancellation are not reported.
//!
//! ```
//! use futures_util::io::{AsyncReadExt, AsyncWriteExt};
//! use utilify_base45::futures_io::{DecoderReader, EncoderWriter};
//!
//! # tokio_test::block_on(async {
//! let mut enc = EncoderWriter::new(Vec::new());
//! enc.write_all(b"Hello!!").await?;
//! enc.close().await?;
//! let text = enc.into_inner();
//! assert_eq!(text, b"%69 VD92EX0");
//!
//! let mut out = Vec::new();
//! DecoderReader::new(&text[..]).read_to_end(&mut out).await?;
//! assert_eq!(out, b"Hello!!");
//! # Ok::<(), std::io::Error>(())
//! # }).unwrap();
//! ```

use core::pin::Pin;
use core::task::{Context, Poll, ready};
use std::boxed::Box;
use std::io;

use ::futures_io::{AsyncRead, AsyncWrite};

use crate::budget::{Budget, poll_drain, poll_inner, yield_now};
use crate::options::Options;
use crate::stream::{DecodeCore, EncodeCore, Next};

/// Encodes everything written to it and writes the Base45 text to an inner
/// [`AsyncWrite`]. Close it to write the final symbols.
#[derive(Debug)]
pub struct EncoderWriter<W> {
    core: Box<EncodeCore>,
    inner: W,
}

impl<W: AsyncWrite + Unpin> EncoderWriter<W> {
    /// An encoder with the RFC 9285 alphabet.
    pub fn new(inner: W) -> EncoderWriter<W> {
        EncoderWriter::with_options(inner, Options::RFC9285)
    }

    /// An encoder with the given options.
    pub fn with_options(inner: W, options: Options) -> EncoderWriter<W> {
        EncoderWriter {
            core: Box::new(EncodeCore::new(options)),
            inner,
        }
    }

    /// The options.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The inner writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The inner writer, mutably.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// The inner writer. Output not yet written (close first) is lost.
    pub fn into_inner(self) -> W {
        self.inner
    }

    /// Writes pending output on the call's `budget`.
    fn poll_write_out(
        &mut self,
        cx: &mut Context<'_>,
        budget: &mut Budget,
    ) -> Poll<io::Result<()>> {
        poll_drain(&mut *self.core, budget, cx, |cx, b| {
            Pin::new(&mut self.inner).poll_write(cx, b)
        })
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for EncoderWriter<W> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_write_out(cx, &mut budget))?;
        if this.core.is_finished() {
            return Poll::Ready(Err(io::Error::other("Base45 encoder already closed")));
        }
        Poll::Ready(Ok(this.core.encode(buf)))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_write_out(cx, &mut budget))?;
        poll_inner(&mut budget, cx, |cx| {
            Pin::new(&mut this.inner).poll_flush(cx)
        })
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_write_out(cx, &mut budget))?;
        this.core.finish();
        ready!(this.poll_write_out(cx, &mut budget))?;
        poll_inner(&mut budget, cx, |cx| {
            Pin::new(&mut this.inner).poll_close(cx)
        })
    }
}

/// Decodes Base45 text read from an inner [`AsyncRead`], like
/// [`crate::DecoderReader`].
#[derive(Debug)]
pub struct DecoderReader<R> {
    core: Box<DecodeCore>,
    inner: R,
}

impl<R: AsyncRead + Unpin> DecoderReader<R> {
    /// A strict RFC 9285 decoder.
    pub fn new(inner: R) -> DecoderReader<R> {
        DecoderReader::with_options(inner, Options::RFC9285)
    }

    /// A decoder with the given options.
    pub fn with_options(inner: R, options: Options) -> DecoderReader<R> {
        DecoderReader {
            core: Box::new(DecodeCore::new(options)),
            inner,
        }
    }

    /// The options.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader, mutably. Reading from it directly skips input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The inner reader. Buffered input and output are lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for DecoderReader<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        // Cooperative budget: input that decodes to nothing (skipped
        // characters) from an always-ready reader must not keep this poll
        // running; after the budget's reads, yield and resume later.
        let mut budget = Budget::new();
        loop {
            if this.core.has_output() {
                return Poll::Ready(Ok(this.core.take_output(buf)));
            }
            match this.core.next() {
                Next::Error(e) => return Poll::Ready(Err(e.into())),
                Next::Eof => return Poll::Ready(Ok(0)),
                Next::Read => {
                    if !budget.take() {
                        return yield_now(cx);
                    }
                    let n = ready!(Pin::new(&mut this.inner).poll_read(cx, this.core.input_buf()))?;
                    this.core.decode_read(n);
                }
            }
        }
    }
}
