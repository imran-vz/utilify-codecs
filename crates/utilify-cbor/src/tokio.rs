//! Async streaming over [`tokio::io::AsyncRead`] and
//! [`tokio::io::AsyncWrite`]: the API of [`crate::io`], name for name.
//!
//! ```
//! # tokio_test_block_on(async {
//! use utilify_cbor::tokio::{SequenceReader, SequenceWriter};
//! use utilify_cbor::{EncodeOptions, Value};
//!
//! let mut w = SequenceWriter::new(Vec::new(), EncodeOptions::PREFERRED);
//! w.write_value(&Value::from(1)).await?;
//! w.write_value(&Value::from("two")).await?;
//! let bytes = w.into_inner();
//!
//! let mut r = SequenceReader::new(&bytes[..]);
//! assert_eq!(r.read_value().await?, Some(Value::from(1)));
//! assert_eq!(r.read_value().await?, Some(Value::from("two")));
//! assert_eq!(r.read_value().await?, None);
//! # Ok::<(), utilify_cbor::Error>(())
//! # }).unwrap();
//! # fn tokio_test_block_on<F: std::future::Future>(f: F) -> F::Output {
//! #     tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
//! # }
//! ```

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

async_stream_api!();
