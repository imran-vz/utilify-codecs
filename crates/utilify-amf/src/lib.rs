#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
#[macro_use]
extern crate alloc;
#[cfg(any(feature = "std", test))]
extern crate std;

#[cfg(feature = "alloc")]
pub mod amf0;
#[cfg(feature = "alloc")]
pub mod amf3;
#[cfg(feature = "tokio-util")]
mod codec;
#[cfg(feature = "alloc")]
mod collections;
#[cfg(feature = "alloc")]
mod date;
#[cfg(feature = "alloc")]
mod error;
#[cfg(feature = "alloc")]
mod externalizable;
#[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "serde_json", feature = "utilify-js-json")))
)]
pub mod json;
#[cfg(feature = "alloc")]
mod options;
#[cfg(feature = "alloc")]
pub mod packet;
#[cfg(feature = "alloc")]
mod read;
#[cfg(feature = "serde")]
mod serde_common;
#[cfg(feature = "std")]
mod stream;
#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod trash;
#[cfg(feature = "alloc")]
pub mod wire;
#[cfg(feature = "alloc")]
mod write;

#[cfg(feature = "alloc")]
pub use date::Date;
#[cfg(feature = "alloc")]
pub use error::{Error, ErrorKind, IoErrorKind, Result, TableKind};
#[cfg(feature = "alloc")]
pub use externalizable::{
    Externalizable, ExternalizableRegistry, FLEX_EXTERNALIZABLE_CLASSES, Part, PartKind, Parts,
    SingleValue,
};
#[cfg(feature = "alloc")]
pub use options::{
    DEFAULT_MAX_BUFFERED_BYTES, DEFAULT_MAX_DEPTH, DEFAULT_MAX_EXPANDED_BYTES,
    DEFAULT_MAX_EXPANDED_VALUES, DEFAULT_MAX_MESSAGE_LEN, DEFAULT_MAX_REFERENCE_ENTRIES,
    DEFAULT_MAX_VALUE_BYTES, DEFAULT_MAX_VALUE_NODES, DEFAULT_SERDE_MAX_DEPTH, DecodeOptions,
    EncodeOptions,
};

#[cfg(feature = "tokio-util")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio-util")))]
pub use codec::DEFAULT_MAX_FRAME_LEN;

#[cfg(feature = "utilify-js-json")]
mod json_options;
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use json_options::{JsonOptions, decode_to_json, encode_from_json};

/// Most input a decoder asks a stream for at once (one read's worth).
#[cfg(feature = "alloc")]
pub(crate) const fn stream_piece() -> usize {
    8 * 1024
}

/// The AMF version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// AMF 0.
    Amf0,
    /// AMF 3.
    Amf3,
}

impl Format {
    /// The object-encoding number of the version (`ObjectEncoding.AMF0` is
    /// 0, `ObjectEncoding.AMF3` is 3), also used as the AMF packet version
    /// (AMF 0 §4).
    #[must_use]
    pub const fn object_encoding(self) -> u16 {
        match self {
            Format::Amf0 => 0,
            Format::Amf3 => 3,
        }
    }

    /// The version for an object-encoding number.
    #[must_use]
    pub const fn from_object_encoding(n: u16) -> Option<Format> {
        match n {
            0 => Some(Format::Amf0),
            3 => Some(Format::Amf3),
            _ => None,
        }
    }
}

impl core::fmt::Display for Format {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Format::Amf0 => "AMF 0",
            Format::Amf3 => "AMF 3",
        })
    }
}
