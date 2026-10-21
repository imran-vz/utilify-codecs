//! Async reading and writing over [`futures_io::AsyncRead`] /
//! [`futures_io::AsyncWrite`] (runtime-agnostic), mirroring the sync API
//! name for name with the same options and limits. No tasks are spawned.
//! Every future yields after a bounded amount of work per poll.
//! [`ValueReader`] and [`ValueWriter`] keep their progress across dropped
//! futures (cancel-safe); the free functions do not.
//!
//! ```
//! # tokio_test::block_on(async {
//! use utilify_msgpack::Value;
//!
//! let mut out = Vec::new();
//! utilify_msgpack::futures_io::encode_to_writer(&mut out, &Value::from(true)).await.unwrap();
//! let v = utilify_msgpack::futures_io::decode_from_reader(&mut &out[..]).await.unwrap();
//! assert_eq!(v, Value::from(true));
//! # });
//! ```

use std::future::{Future, poll_fn};
use std::io;
use std::pin::Pin;

use futures_io::{AsyncRead, AsyncWrite};

use crate::async_io::{Sink, Source};

struct Io<'a, T: ?Sized>(&'a mut T);

impl<R: AsyncRead + Unpin + ?Sized> Source for Io<'_, R> {
    fn read_some<'a>(&'a mut self, buf: &'a mut [u8]) -> impl Future<Output = io::Result<usize>> {
        poll_fn(move |cx| Pin::new(&mut *self.0).poll_read(cx, buf))
    }
}

impl<W: AsyncWrite + Unpin + ?Sized> Sink for Io<'_, W> {
    fn write_some<'a>(&'a mut self, buf: &'a [u8]) -> impl Future<Output = io::Result<usize>> {
        poll_fn(move |cx| Pin::new(&mut *self.0).poll_write(cx, buf))
    }

    fn flush_inner(&mut self) -> impl Future<Output = io::Result<()>> {
        poll_fn(move |cx| Pin::new(&mut *self.0).poll_flush(cx))
    }
}

crate::async_io::async_api!("futures-io", "futures_io", AsyncRead, AsyncWrite, Io);
