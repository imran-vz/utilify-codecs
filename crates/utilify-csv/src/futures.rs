//! Async reading and writing over [`futures_io::AsyncRead`] and
//! [`futures_io::AsyncWrite`] (runtime-agnostic): [`AsyncReader`] and
//! [`AsyncWriter`] mirror `Reader` and
//! [`Writer`](crate::Writer).
//!
//! ```
//! use utilify_csv::futures::AsyncReader;
//! use utilify_csv::StringRecord;
//!
//! /// A `futures_io::AsyncRead` over a slice that is always ready.
//! struct Ready<'a>(&'a [u8]);
//! impl futures_io::AsyncRead for Ready<'_> {
//!     fn poll_read(
//!         mut self: std::pin::Pin<&mut Self>,
//!         _: &mut std::task::Context<'_>,
//!         buf: &mut [u8],
//!     ) -> std::task::Poll<std::io::Result<usize>> {
//!         let n = buf.len().min(self.0.len());
//!         buf[..n].copy_from_slice(&self.0[..n]);
//!         self.0 = &self.0[n..];
//!         std::task::Poll::Ready(Ok(n))
//!     }
//! }
//!
//! # let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
//! # rt.block_on(async {
//! let mut r = AsyncReader::from_reader(Ready(b"a,b\r\n1,2\r\n"));
//! let mut rec = StringRecord::new();
//! assert!(r.read_record(&mut rec).await?);
//! assert_eq!(rec, ["1", "2"]);
//! # Ok::<(), utilify_csv::Error>(())
//! # })?;
//! # Ok::<(), utilify_csv::Error>(())
//! ```

use core::task::{Context, Poll};

use futures_io::{AsyncRead, AsyncWrite};

fn poll_read_into<R: AsyncRead>(
    r: core::pin::Pin<&mut R>,
    cx: &mut Context<'_>,
    buf: &mut [u8],
) -> Poll<std::io::Result<usize>> {
    r.poll_read(cx, buf)
}

fn poll_write_from<W: AsyncWrite>(
    w: core::pin::Pin<&mut W>,
    cx: &mut Context<'_>,
    buf: &[u8],
) -> Poll<std::io::Result<usize>> {
    w.poll_write(cx, buf)
}

fn poll_flush_out<W: AsyncWrite>(
    w: core::pin::Pin<&mut W>,
    cx: &mut Context<'_>,
) -> Poll<std::io::Result<()>> {
    w.poll_flush(cx)
}

fn poll_close_out<W: AsyncWrite>(
    w: core::pin::Pin<&mut W>,
    cx: &mut Context<'_>,
) -> Poll<std::io::Result<()>> {
    w.poll_close(cx)
}

crate::asynch::async_io!(AsyncRead, AsyncWrite, "futures-io");
