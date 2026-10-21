#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;
#[cfg(any(feature = "std", test))]
extern crate std;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod asynch;
#[cfg(feature = "tokio-util")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio-util")))]
pub mod codec;
#[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
mod convert;
#[cfg(feature = "serde")]
mod de;
mod engine;
mod error;
#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures;
mod read;
#[cfg(feature = "std")]
mod reader;
mod record;
#[cfg(feature = "serde")]
mod ser;
mod slice;
mod stats;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;
mod write;
mod writer;

pub use error::{Error, ErrorKind, Limit, Position, Result};
pub use read::{
    DEFAULT_MAX_FIELDS, DEFAULT_MAX_RECORD_LEN, DEFAULT_MAX_SKIP_LEN, ReadOptions, Terminator, read,
};
#[cfg(all(feature = "std", feature = "serde"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "std", feature = "serde"))))]
pub use reader::DeserializeRecords;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use reader::{ByteRecords, Reader, StringRecords};
pub use record::{ByteRecord, ByteRecordIter, StringRecord, StringRecordIter};
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub use slice::SliceDeserializeIter;
pub use slice::{SliceByteRecords, SliceReader, SliceRecords};
pub use write::{LineEnding, QuoteStyle, WriteOptions, write};
pub use writer::{IntoInnerError, Output, Writer};

#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use convert::js;
#[cfg(feature = "serde_json")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
pub use convert::json;
#[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
#[cfg_attr(
    docsrs,
    doc(cfg(any(feature = "serde_json", feature = "utilify-js-json")))
)]
pub use convert::{
    CsvToJsonOptions, DEFAULT_DEPTH_LIMIT, DEFAULT_MAX_VALUE_DEPTH, FlattenOptions,
    JsonToCsvOptions, Shape,
};
#[cfg(all(feature = "serde", feature = "std"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "serde", feature = "std"))))]
pub use de::from_reader;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub use de::{Deserializer, RecordSource, from_slice, from_str};
#[cfg(all(feature = "serde", feature = "std"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "serde", feature = "std"))))]
pub use ser::to_writer;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub use ser::{DocRecord, DocSeq, Serializer, to_string, to_vec};
