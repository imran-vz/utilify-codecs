//! Async reading and writing over tokio's [`::tokio::io::AsyncRead`]
//! and [`::tokio::io::AsyncWrite`]: [`AsyncReader`] and
//! [`AsyncWriter`] mirror `Reader` and
//! [`Writer`](crate::Writer).
//!
//! ```
//! use utilify_csv::tokio::{AsyncReader, AsyncWriter};
//! use utilify_csv::StringRecord;
//!
//! # tokio_test_block_on(async {
//! let mut out = AsyncWriter::from_writer(Vec::new());
//! out.write_record(["city", "pop"]).await?;
//! out.write_record(["Oslo", "709037"]).await?;
//! let bytes = out.into_inner().await?;
//!
//! let mut r = AsyncReader::from_reader(&bytes[..]);
//! assert_eq!(r.headers().await?.unwrap(), &["city", "pop"]);
//! let mut rec = StringRecord::new();
//! assert!(r.read_record(&mut rec).await?);
//! assert_eq!(rec, ["Oslo", "709037"]);
//! # Ok::<(), utilify_csv::Error>(())
//! # })?;
//! # fn tokio_test_block_on<F: std::future::Future>(f: F) -> F::Output {
//! #     tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
//! # }
//! # Ok::<(), utilify_csv::Error>(())
//! ```

use core::task::{Context, Poll};

use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

fn poll_read_into<R: AsyncRead>(
    r: core::pin::Pin<&mut R>,
    cx: &mut Context<'_>,
    buf: &mut [u8],
) -> Poll<std::io::Result<usize>> {
    let mut rb = ReadBuf::new(buf);
    match r.poll_read(cx, &mut rb) {
        Poll::Ready(Ok(())) => Poll::Ready(Ok(rb.filled().len())),
        Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
        Poll::Pending => Poll::Pending,
    }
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
    w.poll_shutdown(cx)
}

crate::asynch::async_io!(AsyncRead, AsyncWrite, "tokio");
