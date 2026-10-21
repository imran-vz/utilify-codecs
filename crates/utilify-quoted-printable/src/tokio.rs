//! Async adapters over tokio's [`AsyncRead`] and [`AsyncWrite`].
//!
//! The same encoder and decoder as [`crate::EncoderWriter`] and
//! [`crate::DecoderReader`], with the same options, limits and errors. They
//! never spawn tasks. Both require the wrapped stream to be [`Unpin`]; wrap
//! a `!Unpin` stream in `Box::pin(…)` first.
//!
//! **Cooperative:** each poll makes at most a fixed number of calls to the
//! wrapped stream (counting short reads and writes and `Interrupted`); when
//! that budget is spent it wakes the task and returns `Pending`, keeping
//! all state. A read returns at most 64 KiB of decoded octets, however
//! large the caller's buffer: a long white-space run that turns out to be
//! data (lenient decoding) is expanded in pieces of that size across reads.
//!
//! **Cancel-safe:** all progress (input consumed, decoded output not yet
//! returned, encoded output not yet written) lives in the adapter, not in a
//! future, so dropping a read, write, flush or shutdown future and calling
//! again neither loses nor duplicates data. Errors from the wrapped stream
//! can be retried the same way; decoding errors are permanent.
//!
//! ```
//! use tokio::io::{AsyncReadExt, AsyncWriteExt};
//! use utilify_quoted_printable::tokio::{DecoderReader, EncoderWriter};
//!
//! # tokio_test::block_on(async {
//! let mut writer = EncoderWriter::new(Vec::new());
//! writer.write_all(b"caf\xE9 au lait ").await?;
//! writer.shutdown().await?; // writes the end of the encoding
//! let encoded = writer.into_inner();
//! assert_eq!(encoded, b"caf=E9 au lait=20");
//!
//! let mut decoded = Vec::new();
//! DecoderReader::new(&encoded[..]).read_to_end(&mut decoded).await?;
//! assert_eq!(decoded, b"caf\xE9 au lait ");
//! # Ok::<(), std::io::Error>(())
//! # }).unwrap();
//! ```

use core::pin::Pin;
use core::task::{Context, Poll, ready};
use std::io;

use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::buffer::{Budget, DecodeBuffer, EncodeBuffer, Step};
use crate::io::after_finish;
use crate::options::{DecodeOptions, EncodeOptions};

/// Encodes everything written to it as Quoted-Printable into `W`.
///
/// Shut it down (`AsyncWriteExt::shutdown`) when done: that writes the end
/// of the encoding (the last input octet is held back until then, because
/// RFC 2045 §6.7 rule 3 depends on whether it ends a line) and then shuts
/// down `W`. Further writes fail.
#[derive(Debug)]
pub struct EncoderWriter<W> {
    inner: W,
    buffer: EncodeBuffer,
}

impl<W: AsyncWrite + Unpin> EncoderWriter<W> {
    /// Encodes into `inner` with [`EncodeOptions::RFC2045`].
    pub const fn new(inner: W) -> Self {
        Self::with_options(inner, EncodeOptions::RFC2045)
    }

    /// Encodes into `inner` with the given options.
    pub const fn with_options(inner: W, options: EncodeOptions) -> Self {
        Self {
            inner,
            buffer: EncodeBuffer::new(options),
        }
    }

    /// The options in use.
    pub const fn options(&self) -> &EncodeOptions {
        self.buffer.options()
    }

    /// The underlying writer.
    pub const fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The underlying writer. Writing to it directly interleaves with the
    /// encoded output.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Returns the underlying writer. Encoded output not yet written to it
    /// is lost.
    pub fn into_inner(self) -> W {
        self.inner
    }

    fn poll_drain(&mut self, cx: &mut Context<'_>, budget: &mut Budget) -> Poll<io::Result<()>> {
        while !self.buffer.pending().is_empty() {
            ready!(budget.charge(cx));
            match Pin::new(&mut self.inner).poll_write(cx, self.buffer.pending()) {
                Poll::Ready(Ok(0)) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                Poll::Ready(Ok(n)) => self.buffer.advance(n),
                Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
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
        if this.buffer.is_finished() {
            return Poll::Ready(Err(after_finish()));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        Poll::Ready(Ok(this.buffer.accept(buf)))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        ready!(budget.charge(cx));
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    /// Writes the end of the encoding, then shuts down `W`. Errors from `W` can
    /// be retried: the next call continues with what is still pending.
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.buffer.finish();
        let mut budget = Budget::new();
        ready!(this.poll_drain(cx, &mut budget))?;
        ready!(budget.charge(cx));
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

/// Decodes the Quoted-Printable read from `R`.
///
/// Decoding errors are returned as [`std::io::Error`]s of kind
/// [`InvalidData`](io::ErrorKind::InvalidData) wrapping the crate's
/// [`Error`](crate::Error); octets decoded before the error are returned
/// first. Input is read 8 KiB at a time.
#[derive(Debug)]
pub struct DecoderReader<R> {
    inner: R,
    buffer: DecodeBuffer,
}

impl<R: AsyncRead + Unpin> DecoderReader<R> {
    /// Decodes from `inner` with [`DecodeOptions::STRICT`].
    pub fn new(inner: R) -> Self {
        Self::with_options(inner, DecodeOptions::STRICT)
    }

    /// Decodes from `inner` with the given options.
    pub fn with_options(inner: R, options: DecodeOptions) -> Self {
        Self {
            inner,
            buffer: DecodeBuffer::new(options),
        }
    }

    /// The options in use.
    pub const fn options(&self) -> &DecodeOptions {
        self.buffer.options()
    }

    /// The underlying reader.
    pub const fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The underlying reader. Reading from it directly skips that input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Returns the underlying reader. Input already read from it but not
    /// yet returned decoded is lost.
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
        let mut budget = Budget::new();
        loop {
            match this.buffer.step() {
                Step::Output => {
                    // Initialise (and fill) no more than one bounded piece.
                    let room = DecodeBuffer::output_limit(buf.remaining());
                    let n = this.buffer.copy_to(buf.initialize_unfilled_to(room));
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Step::Failed(error) => return Poll::Ready(Err(error.into())),
                Step::Done => return Poll::Ready(Ok(())),
                Step::NeedInput => {
                    // Cooperative: input that decodes to nothing (padding)
                    // must not keep one poll running.
                    ready!(budget.charge(cx));
                    let mut input = ReadBuf::new(this.buffer.input());
                    match ready!(Pin::new(&mut this.inner).poll_read(cx, &mut input)) {
                        Ok(()) => {
                            let n = input.filled().len();
                            this.buffer.consume(n);
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Poll::Ready(Err(e)),
                    }
                }
            }
        }
    }
}
