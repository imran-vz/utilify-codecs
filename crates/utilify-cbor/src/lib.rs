#![cfg_attr(feature = "std", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "std"),
    doc = "CBOR (RFC 8949) for Rust. See the README (enable the `std` feature for the full crate documentation with examples)."
)]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]
// Internal helpers are shared by optional features; with only some of them
// enabled, some helpers are unused.
#![cfg_attr(
    not(all(
        feature = "std",
        feature = "serde",
        feature = "serde_json",
        feature = "utilify-js-json"
    )),
    allow(dead_code)
)]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(any(feature = "std", test))]
extern crate std;

pub mod float;

#[cfg(feature = "alloc")]
mod b64;
#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
pub mod diag;
#[cfg(feature = "alloc")]
mod diag_parse;
#[cfg(feature = "alloc")]
mod encode;
#[cfg(feature = "alloc")]
mod encoder;
#[cfg(feature = "alloc")]
mod error;
#[cfg(feature = "alloc")]
mod framer;
#[cfg(feature = "alloc")]
mod hash;
#[cfg(feature = "alloc")]
mod numfmt;
#[cfg(feature = "alloc")]
mod strcheck;
#[cfg(feature = "alloc")]
pub mod tag;
#[cfg(feature = "alloc")]
mod tags;
#[cfg(feature = "alloc")]
mod value;

#[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "serde_json", feature = "utilify-js-json")))
)]
pub mod json;

#[cfg(feature = "serde")]
mod serde_impl;

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub mod io;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
#[macro_use]
mod async_io;

#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures;

#[cfg(feature = "tokio-util")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio-util")))]
pub mod codec;

#[cfg(feature = "alloc")]
pub use decode::{
    Conformance, DEFAULT_MAX_DEPTH, DEFAULT_MAX_ITEM_SIZE, DEFAULT_RECURSION_LIMIT, DecodeOptions,
    check_well_formed, decode,
};
#[cfg(feature = "alloc")]
pub use encode::{EncodeOptions, KeyOrder, encode};
#[cfg(feature = "alloc")]
pub use encoder::{Encoder, Write};
#[cfg(feature = "alloc")]
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "alloc")]
pub use tag::{TagRegistry, TagValidator};
#[cfg(feature = "alloc")]
pub use value::{Array, Map, Simple, TaggedValue, Value};

#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub use crate::serde_impl::{
    Deserializer, SERDE_MAX_DEPTH, SerializeWith, Serializer, StreamDeserializer, Tagged,
    from_slice, from_slice_with, from_value, to_value, to_vec, to_vec_with,
};
#[cfg(all(feature = "serde", feature = "std"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "serde", feature = "std"))))]
pub use crate::serde_impl::{from_reader, from_reader_with, to_writer, to_writer_with};
