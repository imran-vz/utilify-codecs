//! Async adapters over [`tokio::io::AsyncRead`] and [`tokio::io::AsyncWrite`].
//!
//! The same four types as [`crate::io`], with the same options, limits and
//! errors. The wrapped stream must be [`Unpin`] (use `Box::pin` otherwise).
//! Writers finish the input on `poll_shutdown` (`shutdown().await`).
//!
//! Cooperative: each `poll_*` call makes at most 16 inner calls (reads;
//! writes, then the inner flush or shutdown, on one shared budget), each
//! successful short read or write and each `Interrupted` (retried by
//! writers) counting as one, then wakes the task and returns `Pending`,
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
//! - `flush` and `shutdown` are cancel-safe: calling again resumes draining
//!   the buffered output; finalisation runs once and its outcome is kept.
//! - Combinators that loop over these (`read_exact`, `read_to_end`,
//!   `write_all`) are not cancel-safe, as documented for `tokio::io::AsyncReadExt` and its
//!   writer counterpart: bytes moved before cancellation are not reported.
//!
//! ```
//! # tokio_test::block_on(async {
//! use tokio::io::{AsyncReadExt, AsyncWriteExt};
//! use utilify_html_entities::{tokio::{DecoderReader, EncoderWriter}, DecodeOptions, EncodeOptions};
//!
//! let mut text = String::new();
//! DecoderReader::new(&b"caf&eacute; &amp; cr&egrave;me"[..], DecodeOptions::STRICT)
//!     .read_to_string(&mut text)
//!     .await
//!     .unwrap();
//! assert_eq!(text, "café & crème");
//!
//! let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::DEFAULT);
//! w.write_all(b"<b>").await.unwrap();
//! w.shutdown().await.unwrap();
//! assert_eq!(w.into_inner(), b"&lt;b&gt;");
//! # });
//! ```

use core::pin::Pin;
use core::task::{Context, Poll, ready};
use std::io;

use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::budget::{Budget, drain_some, poll_drain, poll_inner, yield_now};
use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::pipe::{Pipe, Transform};
use crate::stream::{StreamDecoder, StreamEncoder};

fn poll_read_impl<R: AsyncRead + Unpin, T: Transform>(
    inner: &mut R,
    pipe: &mut Pipe<T>,
    cx: &mut Context<'_>,
    buf: &mut ReadBuf<'_>,
) -> Poll<io::Result<()>> {
    if buf.remaining() == 0 {
        return Poll::Ready(Ok(()));
    }
    let mut budget = Budget::new();
    loop {
        let pending = pipe.pending();
        if !pending.is_empty() {
            let n = pending.len().min(buf.remaining());
            buf.put_slice(&pending[..n]);
            pipe.consume(n);
            return Poll::Ready(Ok(()));
        }
        pipe.error()?;
        if pipe.is_finished() {
            return Poll::Ready(Ok(()));
        }
        if !budget.take() {
            // Cooperative: always-ready input that produces no output (an
            // endless run of digits, say) must not hold the executor.
            return yield_now(cx);
        }
        let mut rb = ReadBuf::new(&mut pipe.input);
        ready!(Pin::new(&mut *inner).poll_read(cx, &mut rb))?;
        let n = rb.filled().len();
        pipe.feed_input(n)?;
    }
}

/// Writes `pipe`'s pending output to `inner` on the call's `budget`.
fn drain<W: AsyncWrite + Unpin, T: Transform>(
    inner: &mut W,
    pipe: &mut Pipe<T>,
    budget: &mut Budget,
    cx: &mut Context<'_>,
) -> Poll<io::Result<()>> {
    poll_drain(pipe, budget, cx, |cx, b| {
        Pin::new(&mut *inner).poll_write(cx, b)
    })
}

/// `poll_write`: pending output first (so `Pending` or an error accepts
/// none of `buf`), then up to [`CHUNK`](crate::pipe::CHUNK) bytes of `buf`,
/// whose output is written eagerly with what is left of the budget; output
/// the inner writer does not take now goes on the next call.
fn poll_write_impl<W: AsyncWrite + Unpin, T: Transform>(
    inner: &mut W,
    pipe: &mut Pipe<T>,
    cx: &mut Context<'_>,
    buf: &[u8],
) -> Poll<io::Result<usize>> {
    let mut budget = Budget::new();
    ready!(drain(inner, pipe, &mut budget, cx))?;
    if pipe.is_finished() {
        return Poll::Ready(Err(io::Error::other("write after shutdown")));
    }
    let n = pipe.feed(buf)?;
    // The input is consumed; output that cannot go now goes on the next call.
    let _ = drain_some(pipe, &mut budget, cx, |cx, b| {
        Pin::new(&mut *inner).poll_write(cx, b)
    });
    Poll::Ready(Ok(n))
}

/// `poll_flush`: pending output, then the inner flush, on one budget.
fn poll_flush_impl<W: AsyncWrite + Unpin, T: Transform>(
    inner: &mut W,
    pipe: &mut Pipe<T>,
    cx: &mut Context<'_>,
) -> Poll<io::Result<()>> {
    let mut budget = Budget::new();
    ready!(drain(inner, pipe, &mut budget, cx))?;
    poll_inner(&mut budget, cx, |cx| Pin::new(&mut *inner).poll_flush(cx))
}

/// `poll_shutdown`: ends the input, writes what is pending, then the inner
/// shutdown, on one budget.
fn poll_end_impl<W: AsyncWrite + Unpin, T: Transform>(
    inner: &mut W,
    pipe: &mut Pipe<T>,
    cx: &mut Context<'_>,
) -> Poll<io::Result<()>> {
    pipe.finish()?;
    let mut budget = Budget::new();
    ready!(drain(inner, pipe, &mut budget, cx))?;
    poll_inner(&mut budget, cx, |cx| {
        Pin::new(&mut *inner).poll_shutdown(cx)
    })
}

macro_rules! reader {
    ($(#[$m:meta])* $name:ident, $transform:ty, $options:ty, $new:expr) => {
        $(#[$m])*
        #[derive(Debug)]
        pub struct $name<R> {
            inner: R,
            pipe: Pipe<$transform>,
        }

        impl<R> $name<R> {
            /// Wraps `inner`.
            pub fn new(inner: R, options: $options) -> Self {
                Self { inner, pipe: Pipe::reader($new(options)) }
            }
            /// The wrapped reader.
            pub fn get_ref(&self) -> &R {
                &self.inner
            }
            /// The wrapped reader. Reading from it directly loses data.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.inner
            }
            /// Unwraps the reader. Output not read yet is lost.
            pub fn into_inner(self) -> R {
                self.inner
            }
        }

        impl<R: AsyncRead + Unpin> AsyncRead for $name<R> {
            fn poll_read(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                poll_read_impl(&mut this.inner, &mut this.pipe, cx, buf)
            }
        }
    };
}

macro_rules! writer {
    ($(#[$m:meta])* $name:ident, $transform:ty, $options:ty, $new:expr) => {
        $(#[$m])*
        #[derive(Debug)]
        pub struct $name<W> {
            inner: W,
            pipe: Pipe<$transform>,
        }

        impl<W> $name<W> {
            /// Wraps `inner`.
            pub fn new(inner: W, options: $options) -> Self {
                Self { inner, pipe: Pipe::writer($new(options)) }
            }
            /// The wrapped writer.
            pub fn get_ref(&self) -> &W {
                &self.inner
            }
            /// The wrapped writer. Writing to it directly interleaves with
            /// pending output.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.inner
            }
            /// Unwraps the writer. Shut it down first, or pending output is
            /// lost.
            pub fn into_inner(self) -> W {
                self.inner
            }
        }

        impl<W: AsyncWrite + Unpin> AsyncWrite for $name<W> {
            fn poll_write(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &[u8],
            ) -> Poll<io::Result<usize>> {
                let this = self.get_mut();
                poll_write_impl(&mut this.inner, &mut this.pipe, cx, buf)
            }

            fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                poll_flush_impl(&mut this.inner, &mut this.pipe, cx)
            }

            /// Ends the input, writes what is pending, then shuts `inner` down.
            fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                poll_end_impl(&mut this.inner, &mut this.pipe, cx)
            }
        }
    };
}

reader!(
    /// Async [`crate::io::DecoderReader`].
    DecoderReader,
    StreamDecoder,
    DecodeOptions,
    StreamDecoder::new
);
reader!(
    /// Async [`crate::io::EncoderReader`].
    EncoderReader,
    StreamEncoder,
    EncodeOptions,
    StreamEncoder::new
);
writer!(
    /// Async [`crate::io::DecoderWriter`]; `shutdown` takes the place of
    /// `finish`.
    DecoderWriter,
    StreamDecoder,
    DecodeOptions,
    StreamDecoder::new
);
writer!(
    /// Async [`crate::io::EncoderWriter`]; `shutdown` takes the place of
    /// `finish`.
    EncoderWriter,
    StreamEncoder,
    EncodeOptions,
    StreamEncoder::new
);
