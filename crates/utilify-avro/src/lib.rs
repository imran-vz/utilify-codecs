#![doc = include_str!("../README.md")]
#![cfg_attr(not(any(feature = "std", test)), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod asyncio;
mod canonical;
mod compress;
/// The `tokio_util::codec` for single-object messages (feature `tokio-util`).
#[cfg(feature = "tokio-util")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio-util")))]
pub mod codec {
    pub use crate::codec_util::{
        DEFAULT_MAX_MESSAGE_LEN, DEFAULT_MAX_MESSAGE_WORK, SingleObjectCodec, SingleObjectFrame,
        SingleObjectFrameCodec,
    };
}
#[cfg(feature = "tokio-util")]
mod codec_util;
mod container;
mod datum;
mod decode;
mod encode;
mod error;
#[cfg(feature = "utilify-js-json")]
mod interop_js_json;
#[cfg(feature = "serde_json")]
mod interop_serde_json;
mod json;
mod json_read;
mod jsontext;
pub mod logical;
mod number;
mod prelude;
mod resolve;
mod schema;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;

use crate::prelude::*;

#[cfg(feature = "futures-io")]
pub use asyncio::futures_io;
#[cfg(feature = "tokio")]
pub use asyncio::tokio;
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub use asyncio::{POLL_BUDGET, POLL_WORK};
pub use canonical::fingerprint64;
pub use compress::{BlockCodec, Codec, CodecRegistry, DecompressError};
pub use container::{
    Container, DEFAULT_BLOCK_SIZE, FinishError, MAGIC, ReadOptions, WriterOptions, read_container,
    read_container_with, write_container,
};
#[cfg(feature = "std")]
pub use container::{ContainerReader, ContainerWriter};
pub use datum::Datum;
pub use decode::{
    DEFAULT_MAX_ASYNC_HEADER_SIZE, DEFAULT_MAX_CODEC_MEMORY, DEFAULT_MAX_DEPTH, DecodeOptions,
    decode_datum, decode_datum_exact, decode_single_object,
};
pub use encode::{
    DEFAULT_MAX_ENCODED_LEN, EncodeOptions, SINGLE_OBJECT_MARKER, encode_datum, encode_datum_into,
    encode_single_object, encode_single_object_into,
};
#[cfg(feature = "std")]
pub use error::IoError;
pub use error::{Error, ErrorKind, Result, SchemaError, SchemaErrorKind};
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use interop_js_json::to_value;
#[cfg(feature = "serde_json")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
pub use interop_serde_json::{SERDE_JSON_MAX_DEPTH, datum_from_json_value, datum_to_json_value};
pub use json::{DEFAULT_MAX_OUTPUT_LEN, JsonOptions, to_json, write_json};
#[cfg(feature = "std")]
pub use json_read::from_json_reader;
pub use json_read::{
    DEFAULT_MAX_INPUT_LEN, JsonReadOptions, JsonValues, from_json, from_json_slice, from_json_with,
    json_values,
};
pub use resolve::{DEFAULT_MAX_PLAN_NODES, Resolution, ResolveOptions, check_compatibility};

use json::{Budget, Ctx, TextWriter};
pub use schema::{
    DEFAULT_MAX_CANONICAL_LEN, DEFAULT_MAX_DEFAULT_CHECKS, DEFAULT_SCHEMA_MAX_DEPTH, Enum, Field,
    Fixed, LogicalType, Name, Order, Record, Schema, SchemaOptions, Type, TypeId,
};

/// How [`avro_to_json`] lays out the records of a container file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Layout {
    /// One JSON array of all records, indented by `indent` spaces per level
    /// (0 for compact output).
    Array {
        /// Spaces per nesting level.
        indent: usize,
    },
    /// One compact JSON text per record, each followed by `\n` (JSON Lines).
    Lines,
}

/// Options for [`avro_to_json`]: decoding, layout and an output limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Decoding options.
    pub decode: DecodeOptions,
    /// Output layout.
    pub layout: Layout,
    /// Limit on the JSON text in bytes (default [`DEFAULT_MAX_OUTPUT_LEN`]).
    pub max_output_len: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options::SPEC
    }
}

impl Options {
    /// Strict decoding, records as a JSON array indented by 2 spaces.
    pub const SPEC: Options = Options {
        decode: DecodeOptions::SPEC,
        layout: Layout::Array { indent: 2 },
        max_output_len: DEFAULT_MAX_OUTPUT_LEN,
    };

    /// Replaces the decoding options.
    ///
    /// Cost: O(1).
    pub const fn decode(mut self, decode: DecodeOptions) -> Self {
        self.decode = decode;
        self
    }

    /// Replaces the layout.
    ///
    /// Cost: O(1).
    pub const fn layout(mut self, layout: Layout) -> Self {
        self.layout = layout;
        self
    }

    /// Limit on the JSON text in bytes, keys, escapes and indentation
    /// included (default [`DEFAULT_MAX_OUTPUT_LEN`]); exceeding it is
    /// [`Error::OutputLimitExceeded`].
    ///
    /// Cost: O(1).
    pub const fn max_output_len(mut self, bytes: usize) -> Self {
        self.max_output_len = bytes;
        self
    }
}

/// Decodes an Avro object container file and renders its records in the
/// specification's JSON encoding.
///
/// ```
/// use utilify_avro::{avro_to_json, Layout, Options};
///
/// let mut file = b"Obj\x01\x02\x16avro.schema".to_vec();
/// let schema = br#"["null","string"]"#;
/// file.push((schema.len() * 2) as u8);
/// file.extend(schema);
/// file.push(0);
/// file.extend([0u8; 16]);
/// file.extend([4, 8, 0x02, 0x02, b'a', 0x00]); // 2 records, 4 bytes: "a", null
/// file.extend([0u8; 16]);
///
/// let lines = Options::SPEC.layout(Layout::Lines);
/// assert_eq!(avro_to_json(&file, &lines)?, "{\"string\":\"a\"}\nnull\n");
/// assert_eq!(avro_to_json(&file, &Options::SPEC)?, "[\n  {\n    \"string\": \"a\"\n  },\n  null\n]");
/// # Ok::<(), utilify_avro::Error>(())
/// ```
///
/// # Cost
///
/// [`read_container`]'s, then [`render_records`]': output at most
/// `options.max_output_len` bytes, time linear in it plus the map entries
/// and key bytes traversed.
pub fn avro_to_json(input: &[u8], options: &Options) -> Result<String, Error> {
    let container = read_container(input, &options.decode)?;
    render_records(
        &container.schema,
        &container.records,
        options.layout,
        options.max_output_len,
    )
}

/// Lays out decoded records of `schema`'s root type (see [`Layout`]).
///
/// # Cost
///
/// Time linear in the output plus the map entries and key bytes traversed
/// (see [`write_json`]). Every piece is measured exactly before it is
/// written; more than `max_output_len` bytes in total is
/// [`Error::OutputLimitExceeded`], with nothing returned.
pub fn render_records(
    schema: &Schema,
    records: &[Datum],
    layout: Layout,
    max_output_len: usize,
) -> Result<String, Error> {
    let root = schema.root();
    let mut out = String::new();
    let (indent, base) = match layout {
        Layout::Array { indent } => (indent, 1),
        Layout::Lines => (0, 0),
    };
    let mut w = TextWriter {
        cx: Ctx { schema },
        out: &mut out,
        indent,
        base,
        budget: Budget {
            used: 0,
            limit: max_output_len,
        },
    };
    match layout {
        Layout::Array { .. } => {
            w.put("[")?;
            for (i, r) in records.iter().enumerate() {
                if i > 0 {
                    w.put(",")?;
                }
                // The record's own lines are indented one level more.
                w.base = 0;
                w.newline(1)?;
                w.base = 1;
                w.run(root, r)?;
            }
            if !records.is_empty() {
                w.base = 0;
                w.newline(0)?;
            }
            w.put("]")?;
        }
        Layout::Lines => {
            for r in records {
                w.run(root, r)?;
                w.put("\n")?;
            }
        }
    }
    Ok(out)
}
