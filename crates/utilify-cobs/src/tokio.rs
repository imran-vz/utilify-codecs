//! Async frame reader and writer over [`tokio::io::AsyncRead`] and
//! [`tokio::io::AsyncWrite`], mirroring [`crate::FrameReader`] and
//! [`crate::FrameWriter`]: same names, options, limits and error handling.
//!
//! Only the I/O traits of `tokio` are used (no runtime features, no spawned
//! tasks). For a `Stream` / `Sink` of frames, use
//! `CobsCodec` with `tokio_util::codec::Framed`
//! (feature `tokio-util`).
//!
//! ```
//! # tokio_test::block_on(async {
//! use utilify_cobs::Options;
//! use utilify_cobs::tokio::{FrameReader, FrameWriter};
//!
//! let mut writer = FrameWriter::new(Vec::new(), Options::STANDARD);
//! writer.write_frame(b"\x11\x00").await.unwrap();
//! let wire = writer.into_inner();
//!
//! let mut reader = FrameReader::new(&wire[..], Options::STANDARD);
//! assert_eq!(reader.read_frame().await.unwrap(), Some(&b"\x11\x00"[..]));
//! assert_eq!(reader.read_frame().await.unwrap(), None);
//! # });
//! ```

use core::future::poll_fn;
use core::pin::Pin;
use core::task::{Context, Poll};
use std::io;

use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::stream::{Budget, Outgoing, ReadCore, Step, WriteCore, drain};
use crate::{Error, Options, Result};

/// Reads `0x00`-delimited COBS frames from a [`tokio::io::AsyncRead`]; the
/// async mirror of [`crate::FrameReader`].
///
/// [`read_frame`](Self::read_frame) is cancel-safe: all progress is kept in
/// the reader, so a dropped call loses no data. Each poll makes at most 16
/// inner reads (successful or `Interrupted`) before it yields to the
/// executor, so a source that is always ready cannot starve other tasks.
#[derive(Debug)]
pub struct FrameReader<R> {
    inner: R,
    core: ReadCore,
}

impl<R> FrameReader<R> {
    /// Wrap `inner`.
    pub fn new(inner: R, opts: Options) -> Self {
        Self {
            inner,
            core: ReadCore::new(opts),
        }
    }

    /// The options in use.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The wrapped reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The wrapped reader, mutably. Reading from it directly skips data.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Bytes read from the source but not yet decoded.
    pub fn buffer(&self) -> &[u8] {
        self.core.buffered()
    }

    /// Give back the wrapped reader. Buffered bytes are lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    /// Read the next frame. Returns `Ok(None)` at a clean end of input.
    ///
    /// # Errors
    ///
    /// As [`crate::FrameReader::read_frame`].
    pub async fn read_frame(&mut self) -> Result<Option<&[u8]>> {
        let inner = &mut self.inner;
        let core = &mut self.core;
        let got = poll_fn(|cx| {
            // One budget per poll, charged for every inner read (including
            // `Interrupted` and reads that complete no frame). All state is
            // in `core`, so returning `Pending` loses nothing.
            let mut budget = Budget::new();
            loop {
                match core.step() {
                    Step::Frame => return Poll::Ready(Ok(true)),
                    Step::Error(e) => return Poll::Ready(Err(e)),
                    Step::NeedInput => {}
                }
                if !budget.call(cx) {
                    return Poll::Pending;
                }
                let mut buf = ReadBuf::new(core.spare());
                let polled = Pin::new(&mut *inner)
                    .poll_read(cx, &mut buf)
                    .map(|r| r.map(|()| buf.filled().len()));
                let n = match polled {
                    Poll::Ready(Ok(n)) => n,
                    Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(Error::from(e))),
                    Poll::Pending => return Poll::Pending,
                };
                if n == 0 {
                    return Poll::Ready(core.eof());
                }
                core.filled(n);
            }
        })
        .await?;
        Ok(if got { Some(self.core.frame()) } else { None })
    }

    /// Read the next frame into an owned `Vec`.
    ///
    /// # Errors
    ///
    /// As [`FrameReader::read_frame`].
    pub async fn read_frame_vec(&mut self) -> Result<Option<alloc::vec::Vec<u8>>> {
        match self.read_frame().await {
            Ok(Some(_)) => Ok(Some(self.core.take_frame())),
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Writes `0x00`-delimited COBS frames to a [`tokio::io::AsyncWrite`]; the
/// async mirror of [`crate::FrameWriter`].
///
/// Frames are encoded as they are written, through an internal buffer of
/// about 8 KiB: a frame is never encoded whole into memory. Each poll does a
/// bounded amount of work (at most 16 inner calls, 64 KiB handed to the
/// wrapped writer and 128 KiB of payload encoded, shared by draining an
/// earlier frame, writing, flushing and shutting down) before it yields to
/// the executor.
///
/// If [`write_frame`](Self::write_frame) is cancelled or fails part-way, the
/// frame is still accepted whole: the rest of its payload that was not yet
/// encoded is copied into the writer (at most [`Options::max_frame_len`]
/// bytes) and sent first by the next `write_frame`,
/// [`flush`](Self::flush) or [`shutdown`](Self::shutdown), so the stream never
/// carries a torn frame.
#[derive(Debug)]
pub struct FrameWriter<W> {
    inner: W,
    core: WriteCore,
}

impl<W> FrameWriter<W> {
    /// Wrap `inner`.
    pub fn new(inner: W, opts: Options) -> Self {
        Self {
            inner,
            core: WriteCore::new(opts),
        }
    }

    /// The options in use.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The wrapped writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The wrapped writer, mutably.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Encoded bytes of the current frame not yet accepted by the writer.
    /// The rest of a frame is encoded only as these are accepted, so this
    /// can be empty while a frame is unfinished; see
    /// [`has_pending`](Self::has_pending).
    pub fn pending(&self) -> &[u8] {
        self.core.pending()
    }

    /// Whether part of a frame (encoded or not) is still to be written.
    pub fn has_pending(&self) -> bool {
        self.core.has_pending()
    }

    /// Give back the wrapped writer. Pending bytes and the unwritten rest
    /// of a frame are lost.
    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    /// Encode `payload` and write it as one frame. Does not flush. Pending
    /// bytes are handled as in [`crate::FrameWriter::write_frame`].
    ///
    /// Cancel-safe in the sense that no torn frame is ever written: once a
    /// poll has started the frame (after any earlier frame went out), the
    /// frame is accepted, and dropping the future copies its unencoded rest
    /// into the writer, which sends it first on the next call. Dropping the
    /// future before that accepts nothing.
    ///
    /// # Errors
    ///
    /// As [`crate::FrameWriter::write_frame`].
    pub async fn write_frame(&mut self, payload: &[u8]) -> Result<()> {
        self.core.take_deferred()?;
        let inner = &mut self.inner;
        // Dropping `out` (when this future completes or is dropped) keeps
        // the rest of an unfinished frame in the writer.
        let out = Outgoing {
            core: &mut self.core,
            payload,
        };
        let mut begun = false;
        poll_fn(|cx| {
            let mut budget = Budget::new();
            let core = &mut *out.core;
            if !begun {
                // Bytes left from an earlier frame go first; an error here
                // means `payload` was not accepted.
                match drain_to(&mut *inner, core, &[], cx, &mut budget) {
                    Poll::Ready(Ok(())) => {}
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => return Poll::Pending,
                }
                if let Err(e) = core.begin(payload) {
                    return Poll::Ready(Err(e));
                }
                begun = true;
            }
            match drain_to(&mut *inner, core, payload, cx, &mut budget) {
                Poll::Ready(Ok(())) => Poll::Ready(Ok(())),
                Poll::Ready(Err(e)) => Poll::Ready(core.frame_failed(e)),
                Poll::Pending => Poll::Pending,
            }
        })
        .await
    }

    /// Write any pending bytes and flush the wrapped writer. If the wrapped
    /// writer fails, `flush` can be retried.
    ///
    /// # Errors
    ///
    /// I/O errors.
    pub async fn flush(&mut self) -> Result<()> {
        self.core.take_deferred()?;
        let inner = &mut self.inner;
        let core = &mut self.core;
        poll_fn(|cx| {
            let mut budget = Budget::new();
            match drain_to(&mut *inner, core, &[], cx, &mut budget) {
                Poll::Ready(Ok(())) => {}
                other => return other,
            }
            if !budget.call(cx) {
                return Poll::Pending;
            }
            Pin::new(&mut *inner).poll_flush(cx).map_err(Error::from)
        })
        .await
    }

    /// Write any pending bytes, then shut down the wrapped writer. If the
    /// wrapped writer fails, `shutdown` can be retried: it redoes everything
    /// outstanding and returns `Ok` only once every byte has been written
    /// and the writer has been shut down.
    ///
    /// # Errors
    ///
    /// I/O errors (there are no data errors at this point).
    pub async fn shutdown(&mut self) -> Result<()> {
        self.core.take_deferred()?;
        let inner = &mut self.inner;
        let core = &mut self.core;
        poll_fn(|cx| {
            let mut budget = Budget::new();
            match drain_to(&mut *inner, core, &[], cx, &mut budget) {
                Poll::Ready(Ok(())) => {}
                other => return other,
            }
            if !budget.call(cx) {
                return Poll::Pending;
            }
            Pin::new(&mut *inner).poll_shutdown(cx).map_err(Error::from)
        })
        .await
    }
}

/// [`drain`] into the wrapped writer.
fn drain_to<W: AsyncWrite + Unpin>(
    inner: &mut W,
    core: &mut WriteCore,
    payload: &[u8],
    cx: &mut Context<'_>,
    budget: &mut Budget,
) -> Poll<Result<()>> {
    drain(core, payload, cx, budget, |cx, chunk| {
        Pin::new(&mut *inner).poll_write(cx, chunk)
    })
}
