#![doc = include_str!("../README.md")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod char_class;
pub use char_class::is_id;

#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
mod encode;
#[cfg(feature = "alloc")]
mod error;
#[cfg(feature = "alloc")]
mod number;
#[cfg(feature = "alloc")]
mod options;
#[cfg(feature = "alloc")]
mod read;
#[cfg(feature = "alloc")]
mod uri;
#[cfg(feature = "alloc")]
mod value;

#[cfg(feature = "serde")]
mod de;
#[cfg(feature = "serde")]
mod ser;
#[cfg(feature = "serde")]
mod value_serde;

#[cfg(feature = "serde_json")]
mod json;
#[cfg(feature = "serde_json")]
pub use json::SERDE_JSON_MAX_DEPTH;
#[cfg(feature = "utilify-js-json")]
mod utilify_js_json_conv;

#[cfg(not(feature = "alloc"))]
mod form_core {
    /// The three forms of the specification's "Variations" section.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    pub enum Form {
        /// Plain Rison: any value, e.g. `(a:1,b:!(x,y))`.
        #[default]
        Rison,
        /// O-Rison: the members of an object without the surrounding `()`.
        ORison,
        /// A-Rison: the elements of an array without the surrounding `!()`.
        ARison,
    }
}
#[cfg(not(feature = "alloc"))]
pub use form_core::Form;

#[cfg(feature = "alloc")]
pub use error::{Error, ErrorKind, Expected, Position, Result};
#[cfg(feature = "alloc")]
pub use number::Number;
#[cfg(feature = "alloc")]
pub use options::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_INPUT_LEN, DEFAULT_RECURSION_LIMIT, DecodeOptions,
    EncodeOptions, Form,
};
#[cfg(feature = "alloc")]
pub use uri::{uri_decode, uri_encode, uri_encode_into};
#[cfg(feature = "alloc")]
pub use value::{Array, Map, Value};

#[cfg(feature = "serde")]
pub use de::{
    Deserializer, from_slice, from_slice_with, from_str, from_str_array, from_str_object,
    from_str_with, from_value,
};
#[cfg(all(feature = "serde", feature = "std"))]
pub use de::{from_reader, from_reader_with};
#[cfg(feature = "serde")]
pub use ser::{
    Serializer, to_fmt_writer, to_string, to_string_array, to_string_object, to_string_with,
    to_value, to_vec,
};
#[cfg(all(feature = "serde", feature = "std"))]
pub use ser::{to_writer, to_writer_with};

#[cfg(feature = "alloc")]
use alloc::string::String;

/// Decodes Rison strictly (the specification's grammar), depth limit 1024.
///
/// ```
/// use utilify_rison::{decode, ErrorKind, Expected, Value};
///
/// let v = decode("(id:!n,type:/common/document)")?;
/// assert_eq!(v["type"], Value::from("/common/document"));
/// assert!(v["id"].is_null());
/// assert_eq!(decode("'can!'t'")?, Value::from("can't"));
///
/// let e = decode("(a:1 )").unwrap_err();
/// assert_eq!(e.kind(), &ErrorKind::UnexpectedChar { found: ' ', expected: Expected::CommaOrObjectEnd });
/// assert_eq!(e.offset(), Some(4));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn decode(input: &str) -> Result<Value> {
    DecodeOptions::SPEC.decode(input)
}

/// Decodes O-Rison (object members without the outer `()`), strictly.
///
/// ```
/// let v = utilify_rison::decode_object("q:'*',start:10,count:10")?;
/// assert_eq!(v["q"].as_str(), Some("*"));
/// assert_eq!(v["count"].as_u64(), Some(10));
/// assert_eq!(utilify_rison::decode_object("")?, utilify_rison::Value::Object(Default::default()));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn decode_object(input: &str) -> Result<Value> {
    DecodeOptions::SPEC.form(Form::ORison).decode(input)
}

/// Decodes A-Rison (array elements without the outer `!()`), strictly.
///
/// ```
/// let v = utilify_rison::decode_array("item1,item2,item3")?;
/// assert_eq!(v[2].as_str(), Some("item3"));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn decode_array(input: &str) -> Result<Value> {
    DecodeOptions::SPEC.form(Form::ARison).decode(input)
}

/// Decodes Rison from UTF-8 bytes.
///
/// ```
/// assert_eq!(utilify_rison::decode_slice(b"!(1,2)")?.to_string(), "!(1,2)");
/// assert!(utilify_rison::decode_slice(b"'\xff'").is_err());
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn decode_slice(input: &[u8]) -> Result<Value> {
    DecodeOptions::SPEC.decode_slice(input)
}

/// Reads all of `reader` (at most [`DEFAULT_MAX_INPUT_LEN`] bytes) and
/// decodes it as Rison.
///
/// ```
/// let v = utilify_rison::decode_reader(&b"(a:!t)"[..])?;
/// assert_eq!(v["a"].as_bool(), Some(true));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "std")]
pub fn decode_reader<R: std::io::Read>(reader: R) -> Result<Value> {
    DecodeOptions::SPEC.decode_reader(reader)
}

/// Encodes a value as Rison (keys sorted, as the specification asks).
/// Fails only for values nested deeper than [`DEFAULT_MAX_DEPTH`], which
/// the default decoder would reject (raise the limit with
/// [`EncodeOptions::max_depth`]).
///
/// ```
/// use utilify_rison::{Map, Value};
///
/// let v: Value = Map::from_iter([
///     ("yes", Value::from(true)),
///     ("any", Value::from("json")),
///     ("n", Value::from_iter([Value::from(1e21), Value::from(-0.5), "a b".into(), "".into()])),
/// ]).into();
/// assert_eq!(utilify_rison::encode(&v)?, "(any:json,n:!(1e21,-0.5,'a b',''),yes:!t)");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn encode(value: &Value) -> Result<String> {
    EncodeOptions::SPEC.encode(value)
}

/// [`encode`], appending to `out`; on error `out` is unchanged.
#[cfg(feature = "alloc")]
pub fn encode_into(value: &Value, out: &mut String) -> Result<()> {
    EncodeOptions::SPEC.encode_into(value, out)
}

/// Encodes a value as Rison into a `std::io::Write`.
///
/// ```
/// let mut out = Vec::new();
/// utilify_rison::encode_to_writer(&mut out, &utilify_rison::Value::from("a b"))?;
/// assert_eq!(out, b"'a b'");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "std")]
pub fn encode_to_writer<W: std::io::Write>(writer: W, value: &Value) -> Result<()> {
    EncodeOptions::SPEC.encode_to_writer(value, writer)
}

/// Encodes an object as O-Rison; fails with [`ErrorKind::NotAnObject`] for
/// other values.
///
/// ```
/// let v: utilify_rison::Value = "(supportsObjects:!t,ints:435)".parse()?;
/// assert_eq!(utilify_rison::encode_object(&v)?, "ints:435,supportsObjects:!t");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn encode_object(value: &Value) -> Result<String> {
    EncodeOptions::SPEC.form(Form::ORison).encode(value)
}

/// Encodes an array as A-Rison; fails with [`ErrorKind::NotAnArray`] for
/// other values.
///
/// ```
/// let v: utilify_rison::Value = "!(A,B,(supportsObjects:!t))".parse()?;
/// assert_eq!(utilify_rison::encode_array(&v)?, "A,B,(supportsObjects:!t)");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn encode_array(value: &Value) -> Result<String> {
    EncodeOptions::SPEC.form(Form::ARison).encode(value)
}

/// Encodes a value as Rison and percent-encodes it for a URI query
/// component (see [`uri_encode`]).
///
/// ```
/// let v: utilify_rison::Value = "(q:'a b?',start:10)".parse()?;
/// assert_eq!(utilify_rison::encode_uri(&v)?, "(q:'a+b%3F',start:10)");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[cfg(feature = "alloc")]
pub fn encode_uri(value: &Value) -> Result<String> {
    EncodeOptions::SPEC.uri(true).encode(value)
}

/// UTF-8 validation with a positioned error.
#[cfg(feature = "alloc")]
pub(crate) fn utf8(input: &[u8]) -> Result<&str> {
    core::str::from_utf8(input).map_err(|e| {
        let offset = e.valid_up_to();
        // Position the error by the valid prefix (line/column count).
        let prefix = core::str::from_utf8(&input[..offset]).unwrap_or_default();
        Error::at(ErrorKind::InvalidUtf8, offset).locate(prefix)
    })
}

/// Reads at most `limit` bytes; fails with `InputTooLarge` beyond.
#[cfg(feature = "std")]
pub(crate) fn read_limited<R: std::io::Read>(reader: R, limit: usize) -> Result<std::vec::Vec<u8>> {
    use std::io::Read;
    let mut buf = std::vec::Vec::new();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    reader.take(cap).read_to_end(&mut buf).map_err(Error::io)?;
    if buf.len() > limit {
        return Err(Error::new(ErrorKind::InputTooLarge { limit }));
    }
    Ok(buf)
}

/// A buffered `fmt::Write` over an `io::Write` that keeps the I/O error.
#[cfg(feature = "std")]
pub(crate) struct IoFmt<W> {
    inner: W,
    buf: std::vec::Vec<u8>,
    error: Option<std::io::Error>,
}

#[cfg(feature = "std")]
impl<W: std::io::Write> IoFmt<W> {
    const CAPACITY: usize = 8 * 1024;

    pub(crate) fn new(inner: W) -> Self {
        IoFmt {
            inner,
            buf: std::vec::Vec::with_capacity(Self::CAPACITY),
            error: None,
        }
    }

    fn flush_buf(&mut self) -> core::fmt::Result {
        if let Err(e) = self.inner.write_all(&self.buf) {
            self.error = Some(e);
            return Err(core::fmt::Error);
        }
        self.buf.clear();
        Ok(())
    }

    /// Flushes, and replaces a formatting failure with the I/O error behind
    /// it.
    pub(crate) fn finish(mut self, r: Result<()>) -> Result<()> {
        if self.error.is_none() && r.is_ok() && self.flush_buf().is_ok() {
            if let Err(e) = self.inner.flush() {
                self.error = Some(e);
            }
        }
        match self.error {
            Some(e) => Err(Error::io(e)),
            None => r,
        }
    }
}

#[cfg(feature = "std")]
impl<W: std::io::Write> core::fmt::Write for IoFmt<W> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if self.error.is_some() {
            return Err(core::fmt::Error);
        }
        if self.buf.len() + s.len() > Self::CAPACITY {
            self.flush_buf()?;
        }
        if s.len() > Self::CAPACITY {
            if let Err(e) = self.inner.write_all(s.as_bytes()) {
                self.error = Some(e);
                return Err(core::fmt::Error);
            }
        } else {
            self.buf.extend_from_slice(s.as_bytes());
        }
        Ok(())
    }
}
