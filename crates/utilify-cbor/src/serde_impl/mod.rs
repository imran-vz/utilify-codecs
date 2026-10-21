//! The serde data format (feature `serde`).

mod de;
mod ser;
mod value;

use alloc::vec::Vec;

use ::serde::{Deserialize, Serialize, de::DeserializeOwned};

pub use de::{Deserializer, StreamDeserializer};
pub use ser::Serializer;
pub use value::{SERDE_MAX_DEPTH, SerializeWith, Tagged};

use crate::decode::{DecodeOptions, decode_lossless};
use crate::encode::EncodeOptions;
use crate::error::Error;
use crate::value::Value;

// The reserved newtype-struct names of this crate's private serde
// protocols (documented on `Serializer`): all start with `$utilify_cbor::`
// and carry their metadata as data in the payload.

/// [`Tagged`]: the payload is `(tag, value)`.
pub(crate) const TAG_TOKEN: &str = "$utilify_cbor::Tagged";
/// `Value` deserializes through it; this crate's deserializer answers with
/// the item's bytes.
pub(crate) const VALUE_TOKEN: &str = "$utilify_cbor::Value";
/// An indefinite-length text string: the payload is its chunks as a
/// `Display` (one `write_str` per chunk, through `collect_str`).
pub(crate) const CHUNKED_TEXT_TOKEN: &str = "$utilify_cbor::IndefiniteText";
/// `undefined`: the payload is `()`.
pub(crate) const UNDEFINED_TOKEN: &str = "$utilify_cbor::Undefined";
/// A simple value: the payload is the `u8`.
pub(crate) const SIMPLE_TOKEN: &str = "$utilify_cbor::Simple";
/// An indefinite-length array or map: the payload is the sequence or map.
pub(crate) const INDEFINITE_TOKEN: &str = "$utilify_cbor::Indefinite";

/// Serializes `value` in preferred serialization (RFC 8949 §4.1).
///
/// ```
/// use std::collections::BTreeMap;
///
/// let mut m = BTreeMap::new();
/// m.insert("a", vec![1, 2]);
/// assert_eq!(utilify_cbor::to_vec(&m)?, [0xa1, 0x61, b'a', 0x82, 0x01, 0x02]);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
    let mut ser = Serializer::new(Vec::new());
    value.serialize(&mut ser)?;
    Ok(ser.into_inner())
}

/// Serializes `value` with `opts`: deterministic encoding (§4.2), definite
/// lengths, canonical NaN, the self-described tag.
///
/// Anything beyond preferred serialization is applied by re-encoding the
/// serialized item through [`Value`].
///
/// ```
/// use std::collections::HashMap;
/// use utilify_cbor::EncodeOptions;
///
/// let m: HashMap<i32, bool> = [(10, true), (-1, false), (0, true)].into();
/// let bytes = utilify_cbor::to_vec_with(&m, &EncodeOptions::DETERMINISTIC)?;
/// assert_eq!(bytes, [0xa3, 0x00, 0xf5, 0x0a, 0xf5, 0x20, 0xf4]);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn to_vec_with<T: Serialize + ?Sized>(
    value: &T,
    opts: &EncodeOptions,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    to_vec_into(value, opts, &mut out)?;
    Ok(out)
}

/// Appends the serialization of `value` with `opts` to `out`.
pub(crate) fn to_vec_into<T: Serialize + ?Sized>(
    value: &T,
    opts: &EncodeOptions,
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    if opts.is_plain_preferred() {
        let mut ser = Serializer::new(&mut *out);
        return value.serialize(&mut ser);
    }
    let plain = to_vec_plain(value, opts)?;
    opts.encode_into(&decode_lossless(&plain), out);
    Ok(())
}

/// Serializes `value` in preferred serialization, bignums as `opts` wants
/// them (for re-encoding with `opts`).
fn to_vec_plain<T: Serialize + ?Sized>(value: &T, opts: &EncodeOptions) -> Result<Vec<u8>, Error> {
    let mut ser = Serializer::new(Vec::new()).preferred_bignums(opts.wants_preferred_bignums());
    value.serialize(&mut ser)?;
    Ok(ser.into_inner())
}

/// Serializes `value` with `opts` into `sink`.
pub(crate) fn to_sink<T: Serialize + ?Sized, W: crate::Write>(
    value: &T,
    opts: &EncodeOptions,
    mut sink: W,
) -> Result<W, Error> {
    if opts.is_plain_preferred() {
        let mut ser = Serializer::new(sink);
        value.serialize(&mut ser)?;
        return Ok(ser.into_inner());
    }
    let plain = to_vec_plain(value, opts)?;
    sink.write_all(&opts.encode(&decode_lossless(&plain)))?;
    Ok(sink)
}

/// A `Vec` sink with a size limit.
pub(crate) struct LimitedVec {
    pub(crate) buf: Vec<u8>,
    pub(crate) limit: usize,
}

impl crate::Write for LimitedVec {
    fn write_all(&mut self, b: &[u8]) -> Result<(), Error> {
        if b.len() > self.limit - self.buf.len().min(self.limit) {
            return Err(Error::without_offset(crate::ErrorKind::ItemTooLarge {
                limit: self.limit,
            }));
        }
        self.buf.extend_from_slice(b);
        Ok(())
    }
}

/// Serializes `value` in plain preferred serialization into `buf` (cleared
/// first), failing with `ItemTooLarge` as soon as it needs more than
/// `limit` bytes.
pub(crate) fn to_vec_plain_limited<T: Serialize + ?Sized>(
    value: &T,
    opts: &EncodeOptions,
    mut buf: Vec<u8>,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    buf.clear();
    let mut ser = Serializer::new(LimitedVec { buf, limit })
        .max_text(limit)
        .preferred_bignums(opts.wants_preferred_bignums());
    value.serialize(&mut ser)?;
    Ok(ser.into_inner().buf)
}

/// Serializes `value` with `opts` into `buf` (cleared first), failing with
/// `ItemTooLarge` as soon as any step needs more than `limit` bytes: the
/// serialized item, and for options beyond preferred serialization the
/// re-encoded item, are each limited (the intermediate `Value` is decoded
/// from at most `limit` bytes). `value`'s own `Serialize` work is the
/// caller's and is not bounded here.
pub(crate) fn to_vec_limited<T: Serialize + ?Sized>(
    value: &T,
    opts: &EncodeOptions,
    buf: Vec<u8>,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    let plain = to_vec_plain_limited(value, opts, buf, limit)?;
    if opts.is_plain_preferred() {
        return Ok(plain);
    }
    let v = decode_lossless(&plain);
    let mut out = LimitedVec { buf: plain, limit };
    out.buf.clear();
    let mut e = crate::encode::ValueEncoder::new(opts, &v);
    let mut piece = Vec::new();
    loop {
        piece.clear();
        let done = e.fill(&mut piece, crate::encode::STREAM_CHUNK);
        crate::Write::write_all(&mut out, &piece)?;
        if done {
            return Ok(out.buf);
        }
    }
}

/// Serializes `value` to `writer` in preferred serialization. Wrap
/// unbuffered writers in a `BufWriter`.
#[cfg(feature = "std")]
pub fn to_writer<T: Serialize + ?Sized, W: std::io::Write>(
    writer: W,
    value: &T,
) -> Result<(), Error> {
    let mut ser = Serializer::new(writer);
    value.serialize(&mut ser)
}

/// Serializes `value` to `writer` with `opts`.
#[cfg(feature = "std")]
pub fn to_writer_with<T: Serialize + ?Sized, W: std::io::Write>(
    mut writer: W,
    value: &T,
    opts: &EncodeOptions,
) -> Result<(), Error> {
    if opts.is_plain_preferred() {
        return to_writer(writer, value);
    }
    let bytes = to_vec_with(value, opts)?;
    writer.write_all(&bytes)?;
    Ok(())
}

/// Deserializes exactly one data item from `input` with
/// [`DecodeOptions::STRICT`], borrowing strings and bytes from it.
///
/// ```
/// let v: (u8, &str, Option<bool>) = utilify_cbor::from_slice(&[0x83, 0x01, 0x61, b'a', 0xf6])?;
/// assert_eq!(v, (1, "a", None));
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn from_slice<'a, T: Deserialize<'a>>(input: &'a [u8]) -> Result<T, Error> {
    from_slice_with(input, &DecodeOptions::STRICT)
}

/// Deserializes exactly one data item from `input` with `opts`.
pub fn from_slice_with<'a, T: Deserialize<'a>>(
    input: &'a [u8],
    opts: &DecodeOptions,
) -> Result<T, Error> {
    let mut de = Deserializer::from_slice_with(input, opts);
    let v = T::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}

/// Deserializes exactly one data item read from `reader` with
/// [`DecodeOptions::STRICT`]; trailing bytes are an error. The item is
/// read into memory first (up to the item size limit).
#[cfg(feature = "std")]
pub fn from_reader<T: DeserializeOwned, R: std::io::Read>(reader: R) -> Result<T, Error> {
    from_reader_with(reader, &DecodeOptions::STRICT)
}

/// Deserializes exactly one data item read from `reader` with `opts`.
#[cfg(feature = "std")]
pub fn from_reader_with<T: DeserializeOwned, R: std::io::Read>(
    reader: R,
    opts: &DecodeOptions,
) -> Result<T, Error> {
    let mut r = crate::io::SequenceReader::with_options(reader, opts.clone());
    let Some(v) = r.deserialize()? else {
        return Err(Error::new(crate::ErrorKind::UnexpectedEof, 0));
    };
    r.expect_end()?;
    Ok(v)
}

/// Converts `value` to a [`Value`] (through its preferred serialization).
///
/// ```
/// use utilify_cbor::{to_value, Value};
///
/// assert_eq!(to_value(&(1, "a"))?, Value::from(vec![Value::from(1), Value::from("a")]));
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, Error> {
    Ok(decode_lossless(&to_vec(value)?))
}

/// Converts a [`Value`] to `T`, with the checks of
/// [`DecodeOptions::STRICT`] (without the item size limit).
///
/// ```
/// use utilify_cbor::{from_value, Value};
///
/// let v = Value::from(vec![Value::from(1), Value::from(2)]);
/// assert_eq!(from_value::<Vec<u8>>(v)?, [1, 2]);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    let bytes = EncodeOptions::LOSSLESS.encode(&value);
    drop(value);
    from_slice_with(&bytes, &DecodeOptions::STRICT.max_item_size(usize::MAX))
}
