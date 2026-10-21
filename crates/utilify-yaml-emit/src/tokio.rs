//! Async output over [`tokio::io::AsyncWrite`].
//!
//! ```
//! # tokio_test::block_on(async {
//! use utilify_yaml_emit::{Collection, Event, Scalar};
//!
//! let mut out = Vec::new();
//! let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut out);
//! e.emit(Event::SequenceStart(Collection::new())).await?;
//! e.emit(Scalar::str("a")).await?;
//! e.emit(Event::SequenceEnd).await?;
//! e.finish().await?;
//! drop(e);
//! assert_eq!(out, b"- a\n");
//! # Ok::<(), utilify_yaml_emit::Error>(())
//! # }).unwrap();
//! ```

crate::async_impl::async_api!(
    ::tokio::io::AsyncWrite,
    ::tokio::io::AsyncWriteExt,
    "tokio::io::AsyncWrite"
);
