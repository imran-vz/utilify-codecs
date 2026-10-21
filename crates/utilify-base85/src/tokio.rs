//! Async streaming over `tokio::io` (feature `tokio`).
//!
//! The adapters mirror [`crate::EncoderWriter`] and [`crate::DecoderReader`]
//! with the same options, buffering and errors. They need an `Unpin` inner
//! stream (wrap others in `Box::pin`), never spawn tasks and work on any
//! runtime that drives `tokio::io` traits.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> std::io::Result<()> {
//! use tokio::io::{AsyncReadExt, AsyncWriteExt};
//! use utilify_base85::{Options, tokio::{DecoderReader, EncoderWriter}};
//!
//! let mut w = EncoderWriter::new(Vec::new(), Options::Z85)?;
//! w.write_all(&[0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B]).await?;
//! w.shutdown().await?;
//! let text = w.into_inner();
//! assert_eq!(text, b"HelloWorld");
//!
//! let mut r = DecoderReader::new(&text[..], Options::Z85)?;
//! let mut data = Vec::new();
//! r.read_to_end(&mut data).await?;
//! assert_eq!(data, [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B]);
//! # Ok(())
//! # }
//! ```
//!
//! # Cooperative scheduling
//!
//! Each poll does a bounded amount of work: at most 16 inner calls, one
//! budget shared by every drain in that poll and by the inner flush or
//! shutdown, each successful short write and each `Interrupted` (retried)
//! counting as one; and at most 16 inner reads that produce no output.
//! Then the adapter calls `wake_by_ref` and returns `Pending`, keeping its
//! state.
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
//! - `flush` and `shutdown` are cancel-safe: calling again resumes draining
//!   the buffered output; finalisation runs once and its outcome is kept.
//! - Combinators that loop over these (`read_exact`, `read_to_end`,
//!   `write_all`) are not cancel-safe, as documented for `tokio::io::AsyncReadExt` and its
//!   writer counterpart: bytes moved before cancellation are not reported.

use core::pin::Pin;
use core::task::{Context, Poll, ready};
use std::io;

use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::budget::{Budget, poll_drain, poll_inner, yield_now};
use crate::stream::{DecodeBuffer, EncodeBuffer};
use crate::{Options, Result};

/// An async writer that encodes what is written to it (cancel-safe and
/// cooperative; see the [module docs](self)); the async mirror of
/// [`crate::EncoderWriter`].
///
/// `shutdown` writes the end of the encoding (final partial group, `~>`)
/// and reports errors such as a strict Z85 length; then it shuts down the
/// inner writer. Dropping without `shutdown` loses the end of the encoding.
#[derive(Debug)]
pub struct EncoderWriter<W> {
    inner: W,
    core: EncodeBuffer,
}

impl<W: AsyncWrite + Unpin> EncoderWriter<W> {
    /// Wraps `inner`. Fails if `options` are invalid.
    pub fn new(inner: W, options: Options) -> Result<Self> {
        Ok(EncoderWriter {
            inner,
            core: EncodeBuffer::new(&options)?,
        })
    }

    /// The inner writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The inner writer. Writing to it directly interleaves with the
    /// encoded output.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Unwraps the inner writer. Call after `shutdown` (or `flush`), or
    /// buffered output is lost.
    pub fn into_inner(self) -> W {
        self.inner
    }

    /// Writes pending output on the call's `budget`: one budget per outer
    /// poll, shared by every drain and the inner flush / shutdown, then
    /// wakes the task and returns `Pending` with the rest still buffered.
    fn poll_drain(&mut self, cx: &mut Context<'_>, budget: &mut Budget) -> Poll<io::Result<()>> {
        poll_drain(&mut self.core, budget, cx, |cx, b| {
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
        if this.core.is_finished() {
            return Poll::Ready(Err(io::Error::other("write after shutdown")));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        ready!(this.poll_drain(cx, &mut budget))?;
        Poll::Ready(Ok(this.core.absorb(buf)?))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        poll_inner(&mut budget, cx, |cx| {
            Pin::new(&mut this.inner).poll_flush(cx)
        })
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        this.core.finish()?;
        ready!(this.poll_drain(cx, &mut budget))?;
        poll_inner(&mut budget, cx, |cx| {
            Pin::new(&mut this.inner).poll_shutdown(cx)
        })
    }
}

/// An async reader that decodes base-85 text from an inner reader
/// (cancel-safe and cooperative; see the [module docs](self)); the
/// async mirror of [`crate::DecoderReader`].
#[derive(Debug)]
pub struct DecoderReader<R> {
    inner: R,
    core: DecodeBuffer,
}

impl<R: AsyncRead + Unpin> DecoderReader<R> {
    /// Wraps `inner`. Fails if `options` are invalid.
    pub fn new(inner: R, options: Options) -> Result<Self> {
        Ok(DecoderReader {
            inner,
            core: DecodeBuffer::new(&options)?,
        })
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader. Reading from it directly skips input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Unwraps the inner reader; buffered input is lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for DecoderReader<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        // Initialise a bounded part of the caller's buffer, not all of it.
        let room = buf.remaining().min(crate::stream::DECODE_CHUNK * 4);
        let out = buf.initialize_unfilled_to(room);
        if out.is_empty() {
            return Poll::Ready(Ok(()));
        }
        // Cooperative: input that produces no output (white space, skipped
        // bytes) must not keep this poll busy forever.
        let mut budget = Budget::new();
        loop {
            let n = this.core.decode(out)?;
            if n > 0 {
                buf.advance(n);
                return Poll::Ready(Ok(()));
            }
            if this.core.is_done() {
                return Poll::Ready(Ok(()));
            }
            if this.core.needs_input() {
                if !budget.take() {
                    return yield_now(cx);
                }
                let mut rb = ReadBuf::new(this.core.input_buf());
                ready!(Pin::new(&mut this.inner).poll_read(cx, &mut rb))?;
                let m = rb.filled().len();
                this.core.filled(m);
            }
        }
    }
}
