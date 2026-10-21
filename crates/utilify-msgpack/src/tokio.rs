//! Async reading and writing over [`tokio::io::AsyncRead`] /
//! [`tokio::io::AsyncWrite`], mirroring the sync API name for name with the
//! same options and limits. No tasks are spawned. Every future yields
//! after a bounded amount of work per poll. [`ValueReader`] and
//! [`ValueWriter`] keep their progress across dropped futures
//! (cancel-safe); the free functions do not.
//!
//! ```
//! # tokio_test::block_on(async {
//! use utilify_msgpack::{tokio::{ValueReader, ValueWriter}, Value};
//!
//! let mut w = ValueWriter::new(Vec::new());
//! w.write_value(&Value::from("hi")).await.unwrap();
//! w.write_value(&Value::from(7)).await.unwrap();
//! let out = w.into_inner();
//!
//! let mut reader = ValueReader::new(&out[..]);
//! assert_eq!(reader.read_value().await.unwrap(), Some(Value::from("hi")));
//! assert_eq!(reader.read_value().await.unwrap(), Some(Value::from(7)));
//! assert_eq!(reader.read_value().await.unwrap(), None);
//! # });
//! ```

use std::future::Future;
use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::async_io::{Sink, Source};

struct Io<'a, T: ?Sized>(&'a mut T);

impl<R: AsyncRead + Unpin + ?Sized> Source for Io<'_, R> {
    fn read_some<'a>(&'a mut self, buf: &'a mut [u8]) -> impl Future<Output = io::Result<usize>> {
        self.0.read(buf)
    }
}

impl<W: AsyncWrite + Unpin + ?Sized> Sink for Io<'_, W> {
    fn write_some<'a>(&'a mut self, buf: &'a [u8]) -> impl Future<Output = io::Result<usize>> {
        self.0.write(buf)
    }

    fn flush_inner(&mut self) -> impl Future<Output = io::Result<()>> {
        self.0.flush()
    }
}

crate::async_io::async_api!("tokio", "tokio", AsyncRead, AsyncWrite, Io);
