// The README's examples need `std`; without it the crate docs are a
// summary (docs.rs builds with every feature).
#![cfg_attr(feature = "std", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "std"),
    doc = "Hex dumps (`hexdump -C`, `xxd`, `od -t x1`) and plain hex strings: \
           formatting, parsing and detection. See the README for the \
           features; without `std` (and `alloc`) only part of the API is \
           available."
)]
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod error;
pub mod hex;

#[cfg(feature = "alloc")]
mod cp1252;
#[cfg(feature = "alloc")]
mod detect;
#[cfg(feature = "alloc")]
mod format;
#[cfg(feature = "std")]
mod io;
#[cfg(feature = "alloc")]
mod layout;
#[cfg(feature = "alloc")]
mod parse;
#[cfg(feature = "std")]
mod stream;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod asyncio;
#[cfg(feature = "futures-io")]
pub mod futures_io;
#[cfg(feature = "serde")]
pub mod serde;
#[cfg(feature = "tokio")]
pub mod tokio;

pub use error::{Error, ErrorKind, Position, Result};

#[cfg(feature = "alloc")]
pub use detect::{detect, detect_with, parse_auto, parse_auto_with};
#[cfg(feature = "alloc")]
pub use format::{Dumper, Hexdump};
#[cfg(feature = "alloc")]
pub use layout::{
    CharColumn, Charset, Layout, LayoutLimits, LineEnding, OffsetFormat, Radix, Squeeze,
};
#[cfg(feature = "alloc")]
pub use parse::{DumpParser, ParseOptions, Parsed, ParsedLine};

#[cfg(feature = "std")]
pub use io::{DumpReader, DumpWriter};

/// Decodes either a hex dump (any format [`detect`] knows) or a plain hex
/// string (strict, delimiter detected; see [`hex::decode`]).
///
/// When the text reads both ways with different bytes the result is
/// [`ErrorKind::AmbiguousFormat`]. When it is neither, the plain-hex error is
/// returned, as it points at the offending character.
///
/// ```
/// assert_eq!(utilify_hexdump::decode_any("00000000: 6869  hi").unwrap(), b"hi");
/// assert_eq!(utilify_hexdump::decode_any("68:69").unwrap(), b"hi");
/// assert_eq!(utilify_hexdump::decode_any("00000000").unwrap(), [0; 4]);
/// ```
#[cfg(feature = "alloc")]
pub fn decode_any(text: &str) -> Result<alloc::vec::Vec<u8>, Error> {
    decode_any_with(text, &ParseOptions::default())
}

/// [`decode_any`] with the given options for the hex dump reading. (A
/// plain hex string decodes to at most half its length, so
/// [`ParseOptions::max_len`] does not apply to it.)
#[cfg(feature = "alloc")]
pub fn decode_any_with(text: &str, opts: &ParseOptions) -> Result<alloc::vec::Vec<u8>, Error> {
    let plain = hex::decode(text, None);
    match detect::detect_read(text, opts) {
        Ok((_, reading)) => match plain {
            // Compared without expanding, so a dump reading over the limit
            // still counts as a reading.
            Ok(h) => match reading.is(&h) {
                Some(true) => Ok(h),
                _ => Err(Error::new(ErrorKind::AmbiguousFormat, None)),
            },
            Err(_) => reading.expand().map(|p| p.data),
        },
        Err(e) if e.kind() == ErrorKind::AmbiguousFormat => Err(e),
        Err(_) => plain,
    }
}
