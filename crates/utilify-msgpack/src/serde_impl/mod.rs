//! The serde data format and the serde impls of the value types.
//!
//! Private serde protocols: reserved newtype-struct names, all starting
//! with `$utilify_msgpack::`, carry MessagePack-specific data through
//! serde's data model. The metadata travels as data inside the payload
//! (tuples), never in the name, so other formats see an ordinary newtype
//! struct around the type's ordinary representation. This crate's
//! serializer checks the payload shape and fails without writing when a
//! type using a reserved name sends anything else (a declared length other
//! than 2, a tuple struct or sequence, nested values, a malformed payload);
//! the one exception is a `Serialize` impl that declares 2 elements and then
//! sends more, which breaks serde's contract and is caught only after the
//! extension was written. The state it keeps is scoped to that one payload. The names are reserved: do not use them in
//! your own types.

pub(crate) mod de;
pub(crate) mod extension;
pub(crate) mod ser;
mod value;

/// An extension: the newtype wraps `(type: i8, data: bytes)`.
pub(crate) const EXT_TOKEN: &str = "$utilify_msgpack::Extension";
/// A timestamp: the newtype wraps `(seconds: i64, nanoseconds: u32)` when
/// serializing; deserializing accepts that or an extension of type -1.
pub(crate) const TIMESTAMP_TOKEN: &str = "$utilify_msgpack::Timestamp";
/// A String that is not valid UTF-8: the newtype wraps its bytes.
pub(crate) const RAW_STR_TOKEN: &str = "$utilify_msgpack::RawStr";
/// The payload of an `ExtensionType` value: the newtype wraps a `u8`
/// sequence of known length (measured, then emitted).
pub(crate) const PAYLOAD_TOKEN: &str = "$utilify_msgpack::Payload";
/// A whole `Value`, decoded by the core decoder.
pub(crate) const VALUE_TOKEN: &str = "$utilify_msgpack::Value";
