//! BER-TLV as used by ISO/IEC 7816-4 (§5.2, "BER-TLV data objects") and
//! EMV Book 3 Annex B ("Rules for BER-TLV Data Objects"), which both
//! profile the Basic Encoding Rules of ITU-T X.690 §8.1.
//!
//! * **Tag** (X.690 §8.1.2, EMV Annex B1): bits 8-7 of the first byte are
//!   the class, bit 6 is set for constructed objects, bits 5-1 are the tag
//!   number or `11111` when subsequent bytes follow. Each subsequent byte
//!   has bit 8 set when another byte follows. See [`Tag`].
//! * **Length** (X.690 §8.1.3, EMV Annex B2): `00`..`7F` is the length
//!   itself (short form); `81`..`84` announce 1 to 4 subsequent bytes
//!   holding the length as a big-endian integer (long form). The
//!   indefinite form `80` is not used by ISO/IEC 7816-4 or EMV and is
//!   rejected by the parsers; [`decode_length`] decodes a single length
//!   field on its own and reports `80` as [`Length::Indefinite`].
//! * **Value** (EMV Annex B3): the value of a constructed object is itself
//!   a sequence of BER-TLV objects, parsed on demand ([`Tlv::children`]) or
//!   all at once ([`parse`]), with a depth limit and never on the call
//!   stack.
//! * **Padding** (ISO/IEC 7816-4 §5.2.2; EMV Book 3 Annex B): `00` (and in
//!   ISO/IEC 7816-4 also `FF`) bytes may appear before, between and after
//!   objects; EMV also allows `00` between the objects inside a template.
//!   Skipping them is an option, see [`Padding`] and
//!   [`BerOptions::padding_in_constructed`].
//! * **Reserved tags**: universal tag 0 (`00`, `20`) is reserved for the
//!   encoding rules (X.680 §8.6); `00 00` is the end-of-contents marker of
//!   indefinite lengths (X.690 §8.1.5), which are not used here. Such tags
//!   are rejected unless consumed as padding.
//!
//! Entry points:
//!
//! | | |
//! |---|---|
//! | [`iter`] | lazy, zero-copy iterator over top-level objects (`no_std`, no `alloc`) |
//! | [`parse`] | whole input checked and indexed as a flat [`BerTree`] |
//! | [`validate`] | the checks of [`parse`] without building a tree |
//! | [`BerWriter`], [`encode`] | encoding with minimal lengths |
//! | [`decode_length`], [`encode_length`] | one length field on its own |
//! | [`Record`] | owned object, from the stream readers and codecs |

mod header;
mod options;
mod parse;
mod tag;

#[cfg(feature = "alloc")]
mod record;
#[cfg(feature = "alloc")]
mod tree;
#[cfg(feature = "alloc")]
mod write;

pub use header::{Length, LengthBytes, MAX_LENGTH_BYTES, decode_length, encode_length};
pub use options::{BerOptions, DEFAULT_MAX_VALUE_LEN, Padding};
pub use parse::{Iter, Tlv, iter};
pub use tag::{Class, InvalidTag, Tag, TagBytes};

#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use header::encode_length_into;
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use record::Record;
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use tree::{BerTree, Children, Node, Nodes, parse, validate};
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use write::{BerWriter, encode, encode_into, encoded_len};

#[cfg(feature = "std")]
pub(crate) use header::{Header, MAX_ENCODED_HEADER_LEN, MAX_HEADER_LEN, Step, check, step};
pub(crate) use header::{LengthStep, length_step};
#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
pub(crate) use tree::check_header;
#[cfg(feature = "tokio-util")]
pub(crate) use tree::validate_children;
#[cfg(feature = "std")]
pub(crate) use tree::{ChildCheck, check_record};
