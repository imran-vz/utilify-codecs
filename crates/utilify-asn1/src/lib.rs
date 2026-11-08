#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod error;
mod header;
mod options;
mod tag;

#[cfg(feature = "alloc")]
mod check;
#[cfg(feature = "tokio-util")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio-util")))]
pub mod codec;
#[cfg(feature = "alloc")]
mod core;
#[cfg(feature = "alloc")]
mod dump;
#[cfg(feature = "alloc")]
mod element;
#[cfg(feature = "alloc")]
mod encoder;
#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures;
#[cfg(feature = "alloc")]
pub mod oid_names;
#[cfg(feature = "alloc")]
mod raw;
#[cfg(feature = "alloc")]
mod reader;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
#[cfg(feature = "std")]
mod stream;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;
#[cfg(feature = "alloc")]
mod types;
#[cfg(feature = "alloc")]
mod validate;
#[cfg(feature = "alloc")]
mod value;

pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "alloc")]
pub use header::encode_length;
pub use header::{Header, Length, LengthBytes};
pub use options::{
    DEFAULT_MAX_BUFFERED_LEN, DEFAULT_MAX_DEPTH, DEFAULT_MAX_ELEMENT_LEN, DecodeOptions, Rules,
};
pub use tag::{Class, Tag, TagBytes, universal};

#[cfg(feature = "alloc")]
pub use dump::{DumpOptions, dump, dump_bytes, dump_to};
#[cfg(feature = "alloc")]
pub use element::{Content, Element, parse, parse_all, parse_prefix};
#[cfg(feature = "std")]
pub use encoder::IoOutput;
#[cfg(feature = "alloc")]
pub use encoder::{EncodeOptions, Encoder, Output};
#[cfg(feature = "alloc")]
pub use raw::{RawElement, RawWalker, is_element_sequence};
#[cfg(feature = "alloc")]
pub use reader::{Event, Reader};
#[cfg(feature = "std")]
pub use stream::{StreamReader, read_element};
#[cfg(feature = "alloc")]
pub use types::{
    bitstring::BitString,
    integer::Integer,
    oid::{Arc, Oid},
    real::{Real, RealKind},
    strings::{CharString, StringType},
    time::{Time, TimeFields, TimeKind},
};
#[cfg(feature = "alloc")]
pub use value::Value;
