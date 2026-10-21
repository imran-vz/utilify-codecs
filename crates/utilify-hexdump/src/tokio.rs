//! Async adapters over [`tokio::io`]: the same types as the
//! `std::io` ones, name for name ([`crate::DumpWriter`] ↔
//! [`tokio::DumpWriter`](DumpWriter), [`crate::hex::DecoderReader`] ↔
//! [`tokio::hex::DecoderReader`](hex::DecoderReader)), with the same
//! layouts, options and limits. They never spawn tasks.
//!
//! ```
//! # tokio_test::block_on(async {
//! use tokio::io::{AsyncReadExt, AsyncWriteExt};
//! use utilify_hexdump::{Layout, ParseOptions, tokio::{DumpReader, DumpWriter}};
//!
//! let mut w = DumpWriter::new(Vec::new(), Layout::xxd())?;
//! w.write_all(b"Hello, async world").await?;
//! w.shutdown().await?;
//! let dump = w.into_inner();
//! assert_eq!(dump, Layout::xxd().format(b"Hello, async world")?.as_bytes());
//!
//! let mut r = DumpReader::new(&dump[..], Layout::xxd(), ParseOptions::new())?;
//! let mut out = Vec::new();
//! r.read_to_end(&mut out).await?;
//! assert_eq!(out, b"Hello, async world");
//! # Ok::<(), std::io::Error>(())
//! # }).unwrap();
//! ```

use core::pin::Pin;
use core::task::{Context, Poll, ready};
use std::io;

use ::tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, ReadBuf};

use crate::asyncio::{self, async_types};
use crate::stream::Decode;

async_types!(
    "tokio",
    "tokio::io::AsyncWrite",
    "tokio::io::AsyncBufRead",
    "AsyncWriteExt::shutdown"
);

/// The inner writer through [`asyncio::Sink`].
struct Inner<'a, W>(&'a mut W);

impl<W: AsyncWrite + Unpin> asyncio::Sink for Inner<'_, W> {
    fn write(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.0).poll_write(cx, buf)
    }
    fn flush(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_flush(cx)
    }
    fn close(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_shutdown(cx)
    }
}

impl<R: AsyncBufRead + Unpin> asyncio::Source for Inner<'_, R> {
    fn fill(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        Pin::new(&mut *self.0).poll_fill_buf(cx)
    }
    fn consume(&mut self, n: usize) {
        Pin::new(&mut *self.0).consume(n);
    }
}

/// The most of a caller's uninitialised buffer one read initialises.
const INIT: usize = 8 << 10;

/// Reads into the unfilled part of `buf`, of which a read fills no more
/// than its budget: its initialised part (up to a budget), or else
/// [`INIT`] bytes of it, whose initialisation is charged to the budget.
fn read_impl<D: Decode, R: AsyncBufRead + Unpin>(
    core: &mut ReadCore<D>,
    inner: &mut R,
    cx: &mut Context<'_>,
    buf: &mut ReadBuf<'_>,
) -> Poll<io::Result<()>> {
    let mut budget = asyncio::Budget::new();
    let init = buf.initialized().len() - buf.filled().len();
    let room = buf
        .remaining()
        .min(init.max(INIT))
        .min(asyncio::POLL_BUDGET);
    budget.charge(room.saturating_sub(init));
    let n = ready!(asyncio::poll_read_with(
        budget,
        core,
        cx,
        &mut Inner(inner),
        buf.initialize_unfilled_to(room)
    ))?;
    buf.advance(n);
    Poll::Ready(Ok(()))
}

macro_rules! impl_write {
    ($t:ty) => {
        impl<W: AsyncWrite + Unpin> AsyncWrite for $t {
            fn poll_write(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &[u8],
            ) -> Poll<io::Result<usize>> {
                let this = self.get_mut();
                asyncio::poll_write(&mut this.core, cx, &mut Inner(&mut this.inner), buf)
            }
            fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                asyncio::poll_flush(&mut this.core, cx, &mut Inner(&mut this.inner))
            }
            fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                asyncio::poll_close(&mut this.core, cx, &mut Inner(&mut this.inner))
            }
        }
    };
}

macro_rules! impl_read {
    ($t:ty) => {
        impl<R: AsyncBufRead + Unpin> AsyncRead for $t {
            fn poll_read(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                read_impl(&mut this.core, &mut this.inner, cx, buf)
            }
        }
    };
}

impl_write!(DumpWriter<W>);
impl_write!(hex::EncoderWriter<W>);
impl_read!(DumpReader<R>);
impl_read!(hex::DecoderReader<R>);
