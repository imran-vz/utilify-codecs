//! A serde data format for ASN.1 (feature `serde`).
//!
//! Rust values map to ASN.1 types without a schema, by these rules
//! (decoding accepts exactly what encoding produces, under the chosen
//! rules; DER by default):
//!
//! | Rust | ASN.1 |
//! |---|---|
//! | `bool` | BOOLEAN |
//! | `i8` … `i128`, `u8` … `u128` | INTEGER (decoding checks the range) |
//! | `f32`, `f64` | REAL (canonical binary form, 11.3.1) |
//! | `char`, `str`, `String` | UTF8String (decoding also accepts NumericString, PrintableString, IA5String, VisibleString, BMPString and UniversalString; `&str` borrows when the contents are UTF-8) |
//! | serde bytes (`serde_bytes::Bytes` / `ByteBuf`, `#[serde(with = "serde_bytes")]`) | OCTET STRING (borrowed when primitive) |
//! | plain `&[u8]`, `Vec<u8>` | SEQUENCE OF INTEGER (serde treats them as sequences; use `serde_bytes` for OCTET STRING) |
//! | `()`, unit struct | NULL |
//! | struct, tuple, tuple struct | SEQUENCE, components in order |
//! | newtype struct | the inner type (no wrapper) |
//! | `Vec<T>` and other sequences | SEQUENCE OF (every element must have an encoding: no `None`) |
//! | [`SetOf<T>`] | SET OF (sorted by encoding under CER and DER, 11.6) |
//! | `Option<T>` | `T`, or absent (see below) |
//! | unit enum variant | ENUMERATED with the variant index |
//! | other enum variants | CHOICE: `[index] EXPLICIT` around the variant's value (a newtype variant's inner value, a SEQUENCE for tuple and struct variants) |
//! | [`Explicit<T, N, CLASS>`] | `[N] EXPLICIT T` (context-specific unless `CLASS` says otherwise) |
//! | [`Implicit<T, N, CLASS>`] | `[N] IMPLICIT T` |
//! | [`Integer`], [`Oid`], [`BitString`], [`Real`], [`CharString`], [`Time`], [`Enumerated`] | the universal type they represent |
//! | [`RawElement`] | any element, kept as its encoding (open types, `ANY`) |
//! | maps | not supported ([`ErrorKind::Unsupported`]) |
//!
//! **OPTIONAL components.** An untagged `Option<T>` is absent only at the
//! end of its SEQUENCE: decoding gives `None` when no component is left.
//! The serializer rejects an absent untagged component followed by a present
//! one, because a decoder could not tell which component is missing (X.680
//! requires distinct tags for such components, 25.6). Tag such components:
//! `Explicit<Option<T>, N>` or `Implicit<Option<T>, N>` are absent when the
//! next component does not carry tag `[N]`. DEFAULT values (11.5) are not
//! known to the mapping; use `Option` and apply the default yourself.
//!
//! **CHOICE.** An enum is a CHOICE whose alternatives are distinguished by
//! tag, so a unit-only enum is an ENUMERATED and an enum with data has one
//! `[index]` alternative per variant. An alternative must have a value: an
//! `[index] EXPLICIT` tag always wraps one complete encoding (X.690 8.14.3),
//! so `Variant(None)` is refused, and an empty `[N]` is rejected when
//! decoding (also for [`Explicit`]). IMPLICIT is refused on every enum,
//! because a CHOICE cannot be implicitly tagged (X.680 31.2.9) and whether
//! an enum is a CHOICE depends on its other variants; use [`Enumerated`]
//! for an implicitly tagged ENUMERATED.
//!
//! **SET OF** values decoded through [`SetOf`] must be in the order of their
//! complete encodings under CER and DER (11.6), with or without an
//! implicit tag. A top-level value with no encoding (`None`) is refused by
//! the serializer, and empty input by the deserializer.
//!
//! **Implicitly tagged** [`Oid`], [`CharString`] and [`Time`] lose the
//! distinction between their universal types; they decode as OBJECT
//! IDENTIFIER, UTF8String and GeneralizedTime respectively.
//!
//! **Reserved names and other formats.** The value types above are
//! serialised as newtype structs whose names start with `$utilify_asn1::`;
//! that prefix is reserved for this crate (another type using it is an
//! error). All their metadata is in the payload — `BitString` is
//! `(unused bits, bytes)`, `CharString` `(tag number, text)`, `Oid`
//! `(relative, contents)`, `Time` `(tag number, contents)`, the tagging
//! wrappers `(class, number, value)` — so they round-trip through any serde
//! format (JSON, bincode, …), not only this one.
//!
//! **Limits.** Through serde, [`Oid`] and [`Time`] contents are limited to
//! 64 KiB in both directions (serialising validates and stages them;
//! deserialising checks the length first), so every serde round trip that
//! decodes also encodes. REAL and time contents have that limit everywhere;
//! the core [`Reader`](crate::Reader) / [`Encoder`](crate::Encoder) OID
//! APIs are bounded only by the decoder's `max_element_len`, not by this
//! serde limit.
//! Decoding enforces every [`DecodeOptions`] limit, and
//! encoding [`EncodeOptions::max_depth`]. serde's derived code recurses
//! once per nesting level; the default depth limit keeps that within a
//! 512 KiB stack.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//! use utilify_asn1::serde::{from_slice, to_vec};
//!
//! // X.690 8.9.3: SEQUENCE { name IA5String, ok BOOLEAN }, here with a
//! // UTF8String name.
//! #[derive(Serialize, Deserialize, PartialEq, Debug)]
//! struct Record<'a> {
//!     name: &'a str,
//!     ok: bool,
//! }
//! let der = to_vec(&Record { name: "Smith", ok: true })?;
//! assert_eq!(der, b"\x30\x0a\x0c\x05Smith\x01\x01\xff");
//! assert_eq!(from_slice::<Record>(&der)?, Record { name: "Smith", ok: true });
//! # Ok::<(), utilify_asn1::Error>(())
//! ```
//!
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`DecodeOptions`]: crate::DecodeOptions
//! [`EncodeOptions::max_depth`]: crate::EncodeOptions
//! [`Integer`]: crate::Integer
//! [`Oid`]: crate::Oid
//! [`BitString`]: crate::BitString
//! [`Real`]: crate::Real
//! [`CharString`]: crate::CharString
//! [`Time`]: crate::Time

mod de;
mod impls;
mod proto;
mod ser;
mod wrappers;

pub use de::{Deserializer, from_slice, from_slice_with};
#[cfg(feature = "std")]
pub use de::{from_reader, from_reader_with};
pub use ser::{Serializer, to_vec, to_vec_with};
#[cfg(feature = "std")]
pub use ser::{to_writer, to_writer_with};
pub use wrappers::{
    APPLICATION, CONTEXT_SPECIFIC, Enumerated, Explicit, Implicit, PRIVATE, RawElement, SetOf,
    UNIVERSAL,
};
