//! Async streaming over tokio's I/O traits.
//!
//! The same adapters as [`crate::EncoderWriter`] and
//! [`crate::DecoderReader`], over [`AsyncWrite`] and [`AsyncRead`], with
//! the same options, bounded buffers and errors. They spawn no tasks and
//! need no runtime features.
//!
//! # Cooperative scheduling
//!
//! Every `poll_*` call makes at most 32 calls into the inner reader or
//! writer (short writes, `Interrupted` retries and the final flush or
//! shutdown included). When that budget is spent with work left, it wakes the
//! task and returns `Pending`; all progress stays in the adapter.
//!
//! # Cancel safety
//!
//! All progress (encoder and decoder state, encoded output not yet written,
//! decoded bytes not yet returned) lives in the adapter, never in a
//! future, so dropping a future returned by the extension traits loses or
//! duplicates nothing that the adapter accepted:
//!
//! - `read` on a [`DecoderReader`] is cancel-safe: if it is dropped before
//!   completing, no decoded bytes are lost; they are returned by the next
//!   read.
//! - `write` on an [`EncoderWriter`] is cancel-safe: it accepts input
//!   (returns `Ok(n)`) only in the poll that completes, so a dropped write
//!   has accepted nothing.
//! - `flush` and `shutdown` are cancel-safe: dropping one leaves buffered
//!   output in the adapter, and calling it again resumes where it stopped
//!   (the final group is encoded only once).
//! - Composite helpers such as `write_all`, `read_exact` and `read_to_end`
//!   have the cancel safety their extension traits document: a dropped
//!   `write_all` may have had part of its input accepted, and a dropped
//!   `read_to_end` keeps the bytes it already appended to its buffer.

use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::engine::{Budget, ReadCore, ReadState, WriteCore};
use crate::options::Options;

/// An [`AsyncWrite`] adapter that base92-encodes into an inner writer.
///
/// The final group is written by `AsyncWriteExt::shutdown` (`poll_shutdown`), which
/// then shuts the inner writer down; an adapter dropped without it loses
/// the final group.
///
/// ```
/// # tokio_test::block_on(async {
/// use tokio::io::AsyncWriteExt;
/// use utilify_base92::tokio::EncoderWriter;
///
/// let mut enc = EncoderWriter::new(Vec::new());
/// enc.write_all(b"hello world").await?;
/// enc.shutdown().await?;
/// assert_eq!(enc.into_inner(), b"Fc_$aOTdKnsM*k");
/// # Ok::<(), std::io::Error>(())
/// # }).unwrap();
/// ```
///
/// If the inner writer fails, the error is returned and nothing is lost:
/// buffered output stays buffered, and a retried flush or close (shutdown)
/// writes all of it, writes the final group if not yet written, and calls
/// the inner flush or close (shutdown) again; it returns `Ok` only once
/// every byte has been written. Encoding itself cannot fail.
pub struct EncoderWriter<W> {
    inner: W,
    core: Box<WriteCore>,
}

impl<W: AsyncWrite + Unpin> EncoderWriter<W> {
    /// Encodes into `inner` with [`Options::SPEC`].
    pub fn new(inner: W) -> Self {
        Self::with_options(inner, Options::SPEC)
    }

    /// Encodes into `inner` with `options`.
    pub fn with_options(inner: W, options: Options) -> Self {
        Self {
            inner,
            core: Box::new(WriteCore::new(options)),
        }
    }

    /// The inner writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The inner writer. Writing to it directly interleaves with buffered
    /// output.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// The inner writer. Output not yet written (all of it is, after a
    /// successful shutdown) is lost.
    pub fn into_inner(self) -> W {
        self.inner
    }

    /// Writes buffered output, charging `budget` for every inner call.
    fn poll_drain(&mut self, cx: &mut Context<'_>, budget: &mut Budget) -> Poll<io::Result<()>> {
        while !self.core.pending().is_empty() {
            ready!(budget.charge(cx));
            match ready!(Pin::new(&mut self.inner).poll_write(cx, self.core.pending())) {
                Ok(0) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write the encoded base92 data",
                    )));
                }
                Ok(n) => self.core.consume(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
        Poll::Ready(Ok(()))
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for EncoderWriter<W> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.core.is_finished() {
            return Poll::Ready(Err(io::Error::other("base92 encoder used after shutdown")));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        Poll::Ready(Ok(this.core.encode(buf)))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        ready!(budget.charge(cx));
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        // One budget for both drains and the inner shutdown.
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        this.core.finish();
        ready!(this.poll_drain(cx, &mut budget))?;
        ready!(budget.charge(cx));
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

impl<W: fmt::Debug> fmt::Debug for EncoderWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncoderWriter")
            .field("inner", &self.inner)
            .field("pending", &self.core.pending().len())
            .field("finished", &self.core.is_finished())
            .finish()
    }
}

/// An [`AsyncRead`] adapter that decodes base92 from an inner reader.
///
/// Yields exactly what [`crate::DecoderReader`] yields, and fails the same
/// way.
///
/// ```
/// # tokio_test::block_on(async {
/// use tokio::io::AsyncReadExt;
/// use utilify_base92::tokio::DecoderReader;
///
/// let mut out = Vec::new();
/// DecoderReader::new(&b"Fc_$aOTdKnsM*k"[..]).read_to_end(&mut out).await?;
/// assert_eq!(out, b"hello world");
/// # Ok::<(), std::io::Error>(())
/// # }).unwrap();
/// ```
pub struct DecoderReader<R> {
    inner: R,
    core: Box<ReadCore>,
}

impl<R: AsyncRead + Unpin> DecoderReader<R> {
    /// Decodes from `inner` with [`Options::SPEC`].
    pub fn new(inner: R) -> Self {
        Self::with_options(inner, Options::SPEC)
    }

    /// Decodes from `inner` with `options`.
    pub fn with_options(inner: R, options: Options) -> Self {
        Self {
            inner,
            core: Box::new(ReadCore::new(options)),
        }
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader. Reading from it directly skips that input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The inner reader. Input already read from it but not yet decoded is
    /// lost.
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
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        // Cooperative budget: inner reads per poll that may yield no output
        // (skipped whitespace, `Interrupted`).
        let mut budget = Budget::new();
        loop {
            let n = this.core.take(buf.initialize_unfilled());
            if n > 0 {
                buf.advance(n);
                return Poll::Ready(Ok(()));
            }
            match this.core.state() {
                ReadState::Done => return Poll::Ready(Ok(())),
                ReadState::Failed(e) => return Poll::Ready(Err(e.into())),
                ReadState::Reading => {}
            }
            ready!(budget.charge(cx));
            let mut input = ReadBuf::new(&mut this.core.input);
            match ready!(Pin::new(&mut this.inner).poll_read(cx, &mut input)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Poll::Ready(Err(e)),
            }
            let got = input.filled().len();
            this.core.feed(got);
        }
    }
}

impl<R: fmt::Debug> fmt::Debug for DecoderReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecoderReader")
            .field("inner", &self.inner)
            .field("state", &self.core.state())
            .finish()
    }
}
