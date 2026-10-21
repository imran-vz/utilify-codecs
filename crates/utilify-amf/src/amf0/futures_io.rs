//! AMF 0 over `futures_io` (feature `futures-io`): async counterparts of
//! [`read_value`](super::read_value), [`write_value`](super::write_value)
//! and, with `serde`, `from_reader` and `to_writer`, with the same
//! options and limits.
//!
//! [`Reader`] and [`Writer`] keep all progress, so a dropped future loses
//! nothing ([`Reader`] is cancel-safe; [`Writer`] resumes the same value).
//! Freeing a finished message's tables is spread over polls too. Writing
//! streams through an
//! 8 KiB buffer, and every call yields to the executor after 64 inner
//! reads or writes, so always-ready I/O cannot hold one poll.
//!
//! ```
//! # tokio_test::block_on(async {
//! use utilify_amf::{amf0, DecodeOptions};
//!
//! let input: &[u8] = b"\x05\x06";
//! let mut reader = amf0::futures_io::Reader::new(input, &DecodeOptions::STRICT);
//! assert_eq!(reader.read_value().await?, Some(amf0::Value::Null));
//! assert_eq!(reader.read_value().await?, Some(amf0::Value::Undefined));
//! assert_eq!(reader.read_value().await?, None);
//! # Ok::<(), utilify_amf::Error>(())
//! # });
//! ```

crate::stream::async_module! {
    version: amf0,
    name: "AMF 0",
    io: FuturesIo,
    read: ::futures_io::AsyncRead,
    write: ::futures_io::AsyncWrite,
}
