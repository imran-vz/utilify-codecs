//! Async adapters over [`futures_io`], runtime-agnostic: the
//! same types as the `std::io` ones, name for name ([`crate::DumpWriter`] ↔
//! [`futures_io::DumpWriter`](DumpWriter), [`crate::hex::DecoderReader`] ↔
//! [`futures_io::hex::DecoderReader`](hex::DecoderReader)), with the same
//! layouts, options and limits. They never spawn tasks.
//!
//! ```
//! # futures_executor_stub::block_on(async {
//! use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
//! use utilify_hexdump::{Layout, ParseOptions, futures_io::{DumpReader, DumpWriter}};
//!
//! let mut w = DumpWriter::new(Cursor::new(Vec::new()), Layout::xxd())?;
//! w.write_all(b"Hello, async world").await?;
//! w.close().await?;
//! let dump = w.into_inner().into_inner();
//! assert_eq!(dump, Layout::xxd().format(b"Hello, async world")?.as_bytes());
//!
//! let mut r = DumpReader::new(&dump[..], Layout::xxd(), ParseOptions::new())?;
//! let mut out = Vec::new();
//! r.read_to_end(&mut out).await?;
//! assert_eq!(out, b"Hello, async world");
//! # Ok::<(), std::io::Error>(())
//! # }).unwrap();
//! # mod futures_executor_stub {
//! #     pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
//! #         let mut f = std::pin::pin!(f);
//! #         let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
//! #         loop {
//! #             if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
//! #                 return v;
//! #             }
//! #         }
//! #     }
//! # }
//! ```

use core::pin::Pin;
use core::task::{Context, Poll};
use std::io;

use ::futures_io::{AsyncBufRead, AsyncRead, AsyncWrite};

use crate::asyncio::{self, async_types};

async_types!(
    "futures-io",
    "futures_io::AsyncWrite",
    "futures_io::AsyncBufRead",
    "AsyncWriteExt::close"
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
        Pin::new(&mut *self.0).poll_close(cx)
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
            fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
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
                buf: &mut [u8],
            ) -> Poll<io::Result<usize>> {
                let this = self.get_mut();
                asyncio::poll_read(&mut this.core, cx, &mut Inner(&mut this.inner), buf)
            }
        }
    };
}

impl_write!(DumpWriter<W>);
impl_write!(hex::EncoderWriter<W>);
impl_read!(DumpReader<R>);
impl_read!(hex::DecoderReader<R>);
