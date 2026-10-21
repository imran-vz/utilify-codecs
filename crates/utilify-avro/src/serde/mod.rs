//! serde integration (feature `serde`): Avro as a schema-driven serde data
//! format, and `Serialize` / `Deserialize` for [`Datum`].
//!
//! Avro data does not describe itself, so every entry point takes the
//! [`Schema`]. The mapping between Rust values and Avro types:
//!
//! | Avro | Rust (serialize from) | Rust (deserialize into) |
//! |---|---|---|
//! | `null` | `()`, `None`, unit structs | `()`, `Option` |
//! | `boolean` | `bool` | `bool` |
//! | `int`, `long` | any integer in range | any integer in range |
//! | `float`, `double` | `f32`, `f64`, integers | `f32`, `f64` |
//! | `bytes`, `fixed` | `&[u8]` (`serde_bytes`), `[u8; N]`, `Vec<u8>` as a sequence | the same; borrowed `&[u8]` |
//! | `string` | `&str`, `String`, `char` | the same; borrowed `&str` |
//! | `enum` | unit variants (by name), strings | unit variants, strings |
//! | `array` | sequences | sequences |
//! | `map` | maps with string keys | maps |
//! | `record` | structs (fields by name, any order; skipped fields take their default), tuples (by position), maps | structs, tuples, maps |
//! | union | `Option<T>` for `["null", T]`; a Rust enum whose variants are named after the branches (fullname, name or type name, ignoring ASCII case) or in branch order; otherwise the first branch that accepts the value | `Option<T>`, Rust enums (the same naming), or the branch's value (untagged) |
//!
//! Logical types are their underlying types (a `uuid` is a string, a
//! `timestamp-millis` an `i64`; see [`crate::logical`] for helpers).
//!
//! # Limits
//!
//! Deserialisation uses the decoder's limits ([`DecodeOptions`]); serde
//! visitors recurse on the call stack, so the helpers here limit nesting to
//! [`SERDE_MAX_DEPTH`] (128) unless given options. Serialisation builds a
//! [`Datum`] (memory linear in the value) and encodes it without recursion;
//! the recursion is the `Serialize` implementation's own.

mod de;
mod ser;

pub use de::{Deserializer, SERDE_MAX_DEPTH, ValueDeserializer};
pub use ser::{MapSer, SeqSer, Serializer, VariantSer};

use core::fmt;

use ::serde::de::{DeserializeOwned, MapAccess, SeqAccess, Visitor};
use ::serde::{Deserialize, Serialize};

use crate::datum::Datum;
use crate::decode::DecodeOptions;
use crate::encode::{EncodeOptions, encode_datum_into};
use crate::error::Error;
use crate::prelude::*;
use crate::schema::Schema;

impl ::serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::Custom(msg.to_string())
    }
}

impl ::serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::Custom(msg.to_string())
    }
}

/// The decoding options of the serde helpers: [`DecodeOptions::SPEC`]
/// with nesting limited to [`SERDE_MAX_DEPTH`].
pub const SERDE_DECODE_OPTIONS: DecodeOptions = DecodeOptions::SPEC.max_depth(SERDE_MAX_DEPTH);

/// Converts a Rust value to a [`Datum`] of `schema`'s root type (see the
/// [module documentation](self) for the mapping).
///
/// ```
/// use serde::Serialize;
/// use utilify_avro::{Datum, Schema};
///
/// #[derive(Serialize)]
/// struct P { name: String, age: Option<i32> }
///
/// let schema = Schema::parse(r#"{"type":"record","name":"P","fields":[
///     {"name":"age","type":["null","int"]},{"name":"name","type":"string"}]}"#)?;
/// let d = utilify_avro::serde::to_datum(&P { name: "a".into(), age: Some(3) }, &schema)?;
/// assert_eq!(d, Datum::Record(vec![Datum::Union(1, Box::new(Datum::Int(3))), Datum::String("a".into())]));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Cost
///
/// Linear in the value; memory: the `Datum`.
pub fn to_datum<T: ?Sized + Serialize>(value: &T, schema: &Schema) -> Result<Datum, Error> {
    value.serialize(Serializer::new(schema, schema.root()))
}

/// Serializes a Rust value in the binary encoding of `schema`.
///
/// # Cost
///
/// [`to_datum`], then [`encode_datum`](crate::encode_datum).
pub fn to_vec<T: ?Sized + Serialize>(value: &T, schema: &Schema) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    to_vec_into(&mut out, value, schema)?;
    Ok(out)
}

/// Appends the binary encoding of a Rust value to `out` (left as it was on
/// error).
///
/// # Cost
///
/// As [`to_vec`].
pub fn to_vec_into<T: ?Sized + Serialize>(
    out: &mut Vec<u8>,
    value: &T,
    schema: &Schema,
) -> Result<(), Error> {
    let d = to_datum(value, schema)?;
    encode_datum_into(out, schema, schema.root(), &d, &EncodeOptions::SPEC)
}

/// Writes the binary encoding of a Rust value to `writer`.
///
/// # Cost
///
/// As [`to_vec`], then one write.
#[cfg(feature = "std")]
pub fn to_writer<W: std::io::Write, T: ?Sized + Serialize>(
    mut writer: W,
    value: &T,
    schema: &Schema,
) -> Result<(), Error> {
    let bytes = to_vec(value, schema)?;
    writer.write_all(&bytes)?;
    Ok(())
}

/// Serializes a Rust value in the single-object encoding (§ Single-object
/// encoding).
///
/// # Cost
///
/// As [`to_vec`], plus the schema's fingerprint.
pub fn to_single_object<T: ?Sized + Serialize>(
    value: &T,
    schema: &Schema,
) -> Result<Vec<u8>, Error> {
    let d = to_datum(value, schema)?;
    crate::encode::encode_single_object(schema, &d, &EncodeOptions::SPEC)
}

/// Deserializes a Rust value from a binary value of `schema` that uses all
/// of `input`. Strings and bytes can be borrowed from `input`.
///
/// ```
/// use serde::Deserialize;
/// use utilify_avro::Schema;
///
/// #[derive(Deserialize, Debug, PartialEq)]
/// struct T<'a> { a: i64, b: &'a str }
///
/// let schema = Schema::parse(r#"{"type":"record","name":"test","fields":[
///     {"name":"a","type":"long"},{"name":"b","type":"string"}]}"#)?;
/// let t: T = utilify_avro::serde::from_slice(&[0x36, 0x06, b'f', b'o', b'o'], &schema)?;
/// assert_eq!(t, T { a: 27, b: "foo" });
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Cost
///
/// Linear in the input plus what the visitor builds; the decoder's limits
/// with nesting at most [`SERDE_MAX_DEPTH`] (see [`from_slice_with`]).
pub fn from_slice<'de, T: Deserialize<'de>>(input: &'de [u8], schema: &Schema) -> Result<T, Error> {
    from_slice_with(input, schema, &SERDE_DECODE_OPTIONS)
}

/// [`from_slice`] with decoding options (limits and leniency). Serde
/// recurses once per nesting level, so keep `options.max_depth` low enough
/// for the thread's stack.
///
/// # Cost
///
/// As [`from_slice`]: values decoded without consuming input count against
/// [`DecodeOptions::max_zero_size_items`] exactly as in
/// [`decode_datum`](crate::decode_datum).
pub fn from_slice_with<'de, T: Deserialize<'de>>(
    input: &'de [u8],
    schema: &Schema,
    options: &DecodeOptions,
) -> Result<T, Error> {
    let mut de = Deserializer::new(input, schema, options);
    let v = T::deserialize(de.value())?;
    de.end()?;
    Ok(v)
}

/// Deserializes a Rust value from a single-object encoded message of
/// `schema` (§ Single-object encoding).
///
/// # Cost
///
/// As [`from_slice`], plus the schema's fingerprint.
pub fn from_single_object<'de, T: Deserialize<'de>>(
    input: &'de [u8],
    schema: &Schema,
) -> Result<T, Error> {
    if input.len() < 2 || input[..2] != crate::encode::SINGLE_OBJECT_MARKER {
        return Err(Error::BadMagic);
    }
    if input.len() < 10 {
        return Err(Error::UnexpectedEof {
            offset: input.len(),
            block: None,
        });
    }
    let mut fp = [0u8; 8];
    fp.copy_from_slice(&input[2..10]);
    let found = u64::from_le_bytes(fp);
    let expected = schema.fingerprint64().map_err(Error::Schema)?;
    if found != expected {
        return Err(Error::FingerprintMismatch { found, expected });
    }
    from_slice(&input[10..], schema).map_err(|e| e.shifted(10))
}

/// Deserializes a Rust value from the whole of `reader` (one binary value).
///
/// # Cost
///
/// Reads at most `max_len` bytes (more is [`Error::LimitExceeded`]), then
/// as [`from_slice`].
#[cfg(feature = "std")]
pub fn from_reader<R: std::io::Read, T: DeserializeOwned>(
    reader: R,
    schema: &Schema,
    max_len: usize,
) -> Result<T, Error> {
    use std::io::Read;
    let mut buf = Vec::new();
    reader
        .take((max_len as u64).saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() > max_len {
        return Err(Error::LimitExceeded {
            offset: max_len,
            block: None,
            message: format!("the input is longer than {max_len} bytes"),
        });
    }
    from_slice(&buf, schema)
}

/// Deserializes a Rust value from a [`Datum`] of `schema`'s root type.
///
/// # Cost
///
/// The datum is encoded ([`encode_datum`](crate::encode_datum)) and read
/// back with [`from_slice`]: linear in the datum.
pub fn from_datum<T: DeserializeOwned>(datum: &Datum, schema: &Schema) -> Result<T, Error> {
    let mut buf = Vec::new();
    encode_datum_into(&mut buf, schema, schema.root(), datum, &EncodeOptions::SPEC)?;
    from_slice(&buf, schema)
}

/// Deserializes Rust values from a binary value written with `writer`,
/// resolved to the reader's schema of `resolution` (§ Schema Resolution).
///
/// # Cost
///
/// [`Resolution::decode`](crate::Resolution::decode), then [`from_datum`].
pub fn from_slice_resolved<T: DeserializeOwned>(
    input: &[u8],
    resolution: &crate::resolve::Resolution,
) -> Result<T, Error> {
    let d = resolution.decode(input, &SERDE_DECODE_OPTIONS)?;
    from_datum(&d, resolution.reader())
}

/// A [`Datum`] serialized without its schema: null as unit, numbers,
/// strings and bytes as themselves, enums as their index, arrays and
/// records as sequences, maps as maps, unions as their value. Values nested
/// deeper than [`SERDE_MAX_DEPTH`] fail (serde serializers recurse).
impl Serialize for Datum {
    fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Depth(self, 0).serialize(s)
    }
}

struct Depth<'a>(&'a Datum, usize);

impl Serialize for Depth<'_> {
    fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use ::serde::ser::{Error as _, SerializeMap, SerializeSeq};
        let Depth(d, depth) = *self;
        if depth > SERDE_MAX_DEPTH {
            return Err(S::Error::custom("Datum nested too deeply to serialize"));
        }
        match d {
            Datum::Null => s.serialize_unit(),
            Datum::Boolean(b) => s.serialize_bool(*b),
            Datum::Int(n) => s.serialize_i32(*n),
            Datum::Long(n) => s.serialize_i64(*n),
            Datum::Float(f) => s.serialize_f32(*f),
            Datum::Double(f) => s.serialize_f64(*f),
            Datum::Bytes(b) | Datum::Fixed(b) => s.serialize_bytes(b),
            Datum::String(x) => s.serialize_str(x),
            Datum::Enum(i) => s.serialize_u32(*i),
            Datum::Array(v) | Datum::Record(v) => {
                let mut q = s.serialize_seq(Some(v.len()))?;
                for x in v {
                    q.serialize_element(&Depth(x, depth + 1))?;
                }
                q.end()
            }
            Datum::Map(v) => {
                let mut m = s.serialize_map(Some(v.len()))?;
                for (k, x) in v {
                    m.serialize_entry(k, &Depth(x, depth + 1))?;
                }
                m.end()
            }
            Datum::Union(_, x) => Depth(x, depth + 1).serialize(s),
        }
    }
}

/// A [`Datum`] from a self-describing format: unit and none as `Null`,
/// booleans, integers as `Long` (or `Double` beyond `i64`), floats as
/// `Double`, strings, bytes, sequences as `Array`, maps (with string keys)
/// as `Map`, `Some(x)` as `x`.
impl<'de> Deserialize<'de> for Datum {
    fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Datum, D::Error> {
        d.deserialize_any(DatumVisitor)
    }
}

struct DatumVisitor;

impl<'de> Visitor<'de> for DatumVisitor {
    type Value = Datum;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any value")
    }
    fn visit_unit<E>(self) -> Result<Datum, E> {
        Ok(Datum::Null)
    }
    fn visit_none<E>(self) -> Result<Datum, E> {
        Ok(Datum::Null)
    }
    fn visit_some<D: ::serde::Deserializer<'de>>(self, d: D) -> Result<Datum, D::Error> {
        Datum::deserialize(d)
    }
    fn visit_bool<E>(self, v: bool) -> Result<Datum, E> {
        Ok(Datum::Boolean(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Datum, E> {
        Ok(Datum::Long(v))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Datum, E> {
        Ok(match i64::try_from(v) {
            Ok(n) => Datum::Long(n),
            Err(_) => Datum::Double(v as f64),
        })
    }
    fn visit_f64<E>(self, v: f64) -> Result<Datum, E> {
        Ok(Datum::Double(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<Datum, E> {
        Ok(Datum::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Datum, E> {
        Ok(Datum::String(v))
    }
    fn visit_bytes<E>(self, v: &[u8]) -> Result<Datum, E> {
        Ok(Datum::Bytes(v.to_vec()))
    }
    fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Datum, E> {
        Ok(Datum::Bytes(v))
    }
    fn visit_newtype_struct<D: ::serde::Deserializer<'de>>(self, d: D) -> Result<Datum, D::Error> {
        Datum::deserialize(d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Datum, A::Error> {
        let mut v = Vec::new();
        while let Some(x) = a.next_element()? {
            v.push(x);
        }
        Ok(Datum::Array(v))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Datum, A::Error> {
        let mut v = Vec::new();
        while let Some((k, x)) = a.next_entry::<String, Datum>()? {
            v.push((k, x));
        }
        Ok(Datum::Map(v))
    }
}
