#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
mod error;
#[cfg(feature = "alloc")]
mod index;
#[cfg(feature = "alloc")]
mod number;
#[cfg(feature = "alloc")]
mod object;
#[cfg(feature = "alloc")]
mod parse;
#[cfg(feature = "serde")]
mod serde_impl;
#[cfg(feature = "serde_json")]
mod serde_json_impl;
#[cfg(feature = "alloc")]
mod string;
#[cfg(feature = "alloc")]
mod stringify;
#[cfg(feature = "alloc")]
mod value;

/// Names used throughout the crate that `std`'s prelude would provide.
#[cfg(feature = "alloc")]
mod prelude {
    pub(crate) use alloc::format;
    pub(crate) use alloc::string::String;
    pub(crate) use alloc::vec;
    pub(crate) use alloc::vec::Vec;
}

#[cfg(feature = "alloc")]
pub use error::{Error, ErrorKind, Position, Result, SyntaxErrorKind};
#[cfg(feature = "alloc")]
pub use number::{array_index, number_to_string};
#[cfg(feature = "alloc")]
pub use object::{Iter, IterMut, Object, ObjectKey};
#[cfg(feature = "alloc")]
pub use parse::{DEFAULT_MAX_DEPTH, ParseOptions, json_parse, parse, parse_bytes, parse_utf16};
#[cfg(feature = "serde")]
pub use serde_impl::SERDE_MAX_DEPTH;
#[cfg(feature = "alloc")]
pub use string::{JsString, LoneSurrogateError};
#[cfg(feature = "alloc")]
pub use stringify::stringify_to_fmt;
#[cfg(feature = "std")]
pub use stringify::stringify_to_writer;
#[cfg(feature = "alloc")]
pub use stringify::{Indent, stringify, stringify_into, stringify_pretty, stringify_to_js_string};
#[cfg(feature = "alloc")]
pub use value::{Array, Value};
