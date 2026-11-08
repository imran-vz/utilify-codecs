#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
mod encode;
#[cfg(feature = "alloc")]
mod error;
#[cfg(feature = "alloc")]
mod extension;
#[cfg(feature = "std")]
mod frame;
#[cfg(feature = "std")]
mod io;
#[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
mod json;
#[cfg(feature = "serde")]
mod serde_impl;
mod time;
#[cfg(feature = "alloc")]
mod token;
#[cfg(feature = "alloc")]
mod value;

#[cfg(feature = "tokio-util")]
pub mod codec;
#[cfg(feature = "futures-io")]
pub mod futures_io;
#[cfg(feature = "tokio")]
pub mod tokio;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod async_io;

#[cfg(feature = "alloc")]
pub use decode::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_MESSAGE_LEN, DEFAULT_MAX_RECURSION, DecodeOptions, decode,
};
#[cfg(feature = "alloc")]
pub use encode::{
    EncodeOptions, FloatFormat, Output, StructRepr, VariantRepr, encode, encode_into,
    encode_to_writer,
};
#[cfg(feature = "alloc")]
pub use error::{DecodeError, DecodeErrorKind, EncodeError, EncodeErrorKind, Result};
#[cfg(feature = "alloc")]
pub use extension::{ExtensionError, ExtensionType, Payload};
#[cfg(feature = "std")]
pub use io::{ValueReader, decode_from_reader};
#[cfg(feature = "std")]
pub use time::TimestampOutOfRange;
pub use time::{MAX_NANOSECONDS, Timestamp};
#[cfg(feature = "alloc")]
pub use token::{Format, Token, TokenReader, TokenWriter};
#[cfg(feature = "alloc")]
pub use value::{Array, Extension, Integer, IntegerOutOfRange, Map, Str, Value};

#[cfg(feature = "utilify-js-json")]
pub use json::js::{
    Error, from_json, json_to_msgpack, msgpack_to_json, msgpack_to_json_with, to_json, to_json_with,
};
#[cfg(feature = "serde_json")]
pub use json::sj::{SERDE_JSON_MAX_DEPTH, from_serde_json, to_serde_json, to_serde_json_with};
#[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
pub use json::{
    BinaryRepr, ConvertError, ConvertErrorKind, DEFAULT_MAX_KEY_TEXT, DuplicateKeys, ExtensionRepr,
    FromJsonOptions, IntegerRepr, KeyOrder, MapKeyRepr, NonFiniteRepr, TimestampRepr,
    ToJsonOptions,
};

/// The JSON crate of the `utilify-js-json` conversions.
#[cfg(feature = "utilify-js-json")]
pub use utilify_js_json as js_json;

#[cfg(feature = "serde")]
pub use serde_impl::de::{Deserializer, from_slice, from_slice_with, from_value};
#[cfg(all(feature = "serde", feature = "std"))]
pub use serde_impl::de::{from_reader, from_reader_with};
#[cfg(feature = "serde")]
pub use serde_impl::extension::{Ext, ext};
#[cfg(feature = "serde")]
pub use serde_impl::ser::{Compound, Serializer, to_value, to_vec, to_vec_with};
#[cfg(all(feature = "serde", feature = "std"))]
pub use serde_impl::ser::{to_writer, to_writer_with};
