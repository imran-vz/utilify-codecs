//! Async streaming over [`futures_io::AsyncRead`] and
//! [`futures_io::AsyncWrite`] (runtime-agnostic): the API of [`crate::io`],
//! name for name.
//!
//! ```
//! # futures_util_block_on(async {
//! use utilify_cbor::futures::{SequenceReader, SequenceWriter};
//! use utilify_cbor::{EncodeOptions, Value};
//!
//! let mut w = SequenceWriter::new(futures_util::io::Cursor::new(Vec::new()), EncodeOptions::PREFERRED);
//! w.write_value(&Value::from(1)).await?;
//! let bytes = w.into_inner().into_inner();
//!
//! let mut r = SequenceReader::new(&bytes[..]);
//! assert_eq!(r.read_value().await?, Some(Value::from(1)));
//! assert_eq!(r.read_value().await?, None);
//! # Ok::<(), utilify_cbor::Error>(())
//! # }).unwrap();
//! # fn futures_util_block_on<F: std::future::Future>(f: F) -> F::Output {
//! #     tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
//! # }
//! ```

use futures_io::{AsyncRead, AsyncWrite};
use futures_util::io::{AsyncReadExt, AsyncWriteExt};

async_stream_api!();
