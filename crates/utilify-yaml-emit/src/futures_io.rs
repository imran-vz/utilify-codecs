//! Async output over [`futures_io::AsyncWrite`] (runtime-agnostic).
//!
//! ```
//! # futures_util::FutureExt::now_or_never(async {
//! use utilify_yaml_emit::{Collection, Event, Scalar};
//!
//! let mut out = Vec::new();
//! let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut out);
//! e.emit(Event::SequenceStart(Collection::new())).await?;
//! e.emit(Scalar::str("a")).await?;
//! e.emit(Event::SequenceEnd).await?;
//! e.finish().await?;
//! drop(e);
//! assert_eq!(out, b"- a\n");
//! # Ok::<(), utilify_yaml_emit::Error>(())
//! # }).unwrap().unwrap();
//! ```

crate::async_impl::async_api!(
    ::futures_io::AsyncWrite,
    ::futures_util::io::AsyncWriteExt,
    "futures_io::AsyncWrite"
);
