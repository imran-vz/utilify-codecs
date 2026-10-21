#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod budget;
mod decode;
mod encode;
mod error;
#[cfg(feature = "std")]
mod pipe;
mod stream;
mod table;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub mod io;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

pub use decode::{Context, DecodeOptions, ErrorMode, decode_report_to, decode_to, lookup};
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use decode::{decode, decode_bytes, decode_into, decode_report, decode_with};
pub use encode::{
    EncodeOptions, Encoded, EscapeSet, Names, Numeric, Unrepresentable, encode_display, encode_to,
    name_of,
};
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use encode::{encode, encode_into, encode_with};
pub use error::{Error, ErrorKind, ParseError, ParseErrorKind, Position, Result, UnknownErrorCode};
pub use stream::{StreamDecoder, StreamEncoder};

/// Every named character reference in the WHATWG table, as `(name, characters)`
/// in name order. Names exclude the `&`; the 106 legacy names appear both with
/// and without their `;`. The characters are one or two code points.
///
/// ```
/// assert_eq!(utilify_html_entities::named_references().count(), 2231);
/// ```
pub fn named_references() -> impl ExactSizeIterator<Item = (&'static str, &'static str)> + Clone {
    table::NAMED.iter().copied()
}
