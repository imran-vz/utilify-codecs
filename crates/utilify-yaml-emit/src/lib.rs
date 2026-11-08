//! A YAML 1.2.2 emitter: writes YAML text (it does not parse YAML) from an
//! event stream, from any `serde::Serialize` value, or from a
//! `utilify_js_json::Value`, choosing for every scalar a presentation that
//! reads back as the same value.
//!
//! See the [README](https://docs.rs/crate/utilify-yaml-emit/latest) for
//! the full description: scalar style rules, quoting under the core schema
//! and the YAML 1.1-safe profile, the serde mapping, limits, and the
//! round-trip guarantee with the parsers it is verified against.
//!
//! # Quick start
//!
//! ```
//! # #[cfg(feature = "serde")] {
//! use std::collections::BTreeMap;
//! use utilify_yaml_emit::{to_string, to_string_with, Options};
//!
//! let mut m = BTreeMap::new();
//! m.insert("name", vec!["Ada", "true", "yes", "line 1\nline 2\n"]);
//! assert_eq!(
//!     to_string(&m)?,
//!     "name:\n  - Ada\n  - 'true'\n  - yes\n  - |\n    line 1\n    line 2\n"
//! );
//! // Also guard against YAML 1.1 parsers (`yes` is a boolean there).
//! assert!(to_string_with(&m, &Options::YAML_1_1_SAFE)?.contains("- 'yes'\n"));
//! # }
//! # Ok::<(), utilify_yaml_emit::Error>(())
//! ```
//!
//! # Events
//!
//! [`Emitter`] is the core: it takes [`Event`]s (documents, sequences,
//! mappings, scalars with optional anchors, tags and style requests,
//! aliases) and writes to any [`core::fmt::Write`] sink;
//! `Emitter::from_io` (feature `std`) writes to a `std::io::Write` one. The
//! serde `Serializer`, the `utilify-js-json` functions and the async
//! emitters are all built on it, so the same options, limits and guarantees
//! apply everywhere.
//!
//! ```
//! use utilify_yaml_emit::{Collection, Emitter, Event, Scalar, Tag};
//!
//! let mut e = Emitter::new(String::new());
//! e.emit(Event::SequenceStart(Collection::new()))?;
//! e.emit(Scalar::str("null").anchor("n"))?;
//! e.emit(Scalar::str("2001-12-14").tag(Tag::Yaml("timestamp")))?;
//! e.emit(Event::Alias("n"))?; // aliases refer to anchors of the same document
//! e.emit(Event::SequenceEnd)?;
//! e.emit(Scalar::str("second document"))?;
//! assert_eq!(
//!     e.finish()?,
//!     "- &n 'null'\n- !!timestamp 2001-12-14\n- *n\n---\nsecond document\n"
//! );
//! # Ok::<(), utilify_yaml_emit::Error>(())
//! ```
//!
//! # Features
//!
//! | Feature | Default | Enables |
//! |---|---|---|
//! | `std` | yes | `Emitter::from_io`, `IoWriter`, `to_writer`, `ErrorKind::Io` |
//! | `alloc` | (with `std`) | `no_std` builds; the crate always needs an allocator |
//! | `serde` | yes (a deliberate deviation from "`std` only": serde is the main use of an emitter) | `Serializer`, `to_string`, `to_fmt`, `to_vec`, `to_writer` |
//! | `utilify-js-json` | no | `to_yaml` / `to_yaml_with` / `to_yaml_into` for `utilify_js_json::Value` |
//! | `tokio` | no | `tokio::Emitter` (cancel-safe, streaming) |
//! | `futures-io` | no | `futures_io::Emitter` (cancel-safe, streaming) |
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod async_impl;
mod emitter;
mod error;
mod event;
#[cfg(feature = "std")]
mod io;
#[cfg(feature = "utilify-js-json")]
mod json;
mod number;
mod options;
mod resolve;
mod scalar;
#[cfg(feature = "serde")]
mod ser;
mod uri;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

pub use emitter::Emitter;
pub use error::{Error, ErrorKind, KeyMeasure, Result, StyleRefusal};
pub use event::{
    Chomping, Collection, CollectionStyle, Event, Scalar, ScalarStyle, ScalarValue, StyleMode, Tag,
};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::IoWriter;
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use json::{to_yaml, to_yaml_into, to_yaml_with};
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use options::KeyOrder;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub use options::{BytesFormat, EnumFormat};
pub use options::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_EVENT_LEN, DEFAULT_MAX_NAME_LEN, DEFAULT_MAX_RENDERED_LEN,
    DEFAULT_MAX_TRACKED, DEFAULT_RECURSION_LIMIT, LoneSurrogates, MAX_INDENT, Options, QuoteStyle,
    Schema,
};
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub use ser::{
    Compound, Serializer, to_fmt, to_fmt_with, to_string, to_string_into, to_string_with, to_vec,
    to_vec_with,
};
#[cfg(all(feature = "serde", feature = "std"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "serde", feature = "std"))))]
pub use ser::{to_writer, to_writer_with};
/// The JSON value type accepted by [`to_yaml`].
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use utilify_js_json::Value;

#[cfg(all(
    doctest,
    feature = "serde",
    feature = "utilify-js-json",
    feature = "tokio"
))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
