// The README's examples use pages from several families and the std
// adapters; with some features disabled the crate docs are a short summary
// instead, so that `cargo test --doc` passes for every feature combination.
#![cfg_attr(
    all(
        feature = "std",
        feature = "windows",
        feature = "cjk",
        feature = "ebcdic",
        feature = "iso8859",
        feature = "misc"
    ),
    doc = include_str!("../README.md")
)]
#![cfg_attr(
    not(all(
        feature = "std",
        feature = "windows",
        feature = "cjk",
        feature = "ebcdic",
        feature = "iso8859",
        feature = "misc"
    )),
    doc = "Encode and decode legacy code pages by Windows code page number, with \
           their published mappings. See the README for the list of pages, \
           sources and features (this build has some features disabled)."
)]
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
mod codec;
mod error;
#[cfg(feature = "alloc")]
mod extra;
mod generated;
#[cfg(feature = "std")]
mod io;
#[cfg(feature = "alloc")]
mod lazy;
mod options;
mod page;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
mod table;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

#[cfg(feature = "alloc")]
pub use codec::{Decoder, Encoder};
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "std")]
pub use io::{DecodeReader, EncodeWriter};
pub use options::{Bom, BomHandling, OnError, Options};
pub use page::{CodePage, Family};

/// Encodes `text` in code page `code_page` (a shortcut for
/// [`CodePage::new`] + [`CodePage::encode`], with an owned result).
///
/// ```
/// use utilify_codepages::{encode, Options};
///
/// // Always available: the Unicode pages and US-ASCII.
/// assert_eq!(encode(65000, "A≢Α.", &Options::STRICT)?, b"A+ImIDkQ.");
/// assert!(encode(20127, "é", &Options::STRICT).is_err());
/// assert_eq!(encode(20127, "é", &Options::REPLACE)?, b"?");
/// # #[cfg(all(feature = "oem", feature = "ebcdic", feature = "windows"))] {
/// assert_eq!(encode(437, "╔═╗", &Options::STRICT)?, [0xC9, 0xCD, 0xBB]);
/// assert_eq!(encode(37, "Hello", &Options::STRICT)?, [0xC8, 0x85, 0x93, 0x93, 0x96]);
/// assert!(encode(1252, "Ж", &Options::STRICT).is_err());
/// # }
/// # Ok::<(), utilify_codepages::Error>(())
/// ```
///
/// # Errors
///
/// [`Error::UnknownCodePage`] if the page is not compiled in; otherwise as
/// [`CodePage::encode`].
#[cfg(feature = "alloc")]
pub fn encode(code_page: u32, text: &str, options: &Options) -> Result<alloc::vec::Vec<u8>, Error> {
    let cp = CodePage::new(code_page).ok_or(Error::UnknownCodePage(code_page))?;
    Ok(cp.encode(text, options)?.into_owned())
}

/// Decodes `bytes` from code page `code_page` (a shortcut for
/// [`CodePage::new`] + [`CodePage::decode`], with an owned result).
///
/// ```
/// use utilify_codepages::{decode, Options};
///
/// // Always available: the Unicode pages and US-ASCII.
/// assert_eq!(decode(1201, b"\x00h\x00i", &Options::STRICT)?, "hi");
/// assert!(decode(65001, b"\xff", &Options::STRICT).is_err());
/// assert_eq!(decode(65001, b"\xff", &Options::REPLACE)?, "\u{FFFD}");
/// # #[cfg(all(feature = "cjk", feature = "oem"))] {
/// assert_eq!(decode(932, b"\x93\xfa\x96\x7b", &Options::STRICT)?, "日本");
/// assert_eq!(decode(866, b"\x8f\xe0\xa8\xa2\xa5\xe2", &Options::STRICT)?, "Привет");
/// # }
/// # Ok::<(), utilify_codepages::Error>(())
/// ```
///
/// # Errors
///
/// [`Error::UnknownCodePage`] if the page is not compiled in; otherwise as
/// [`CodePage::decode`].
#[cfg(feature = "alloc")]
pub fn decode(
    code_page: u32,
    bytes: &[u8],
    options: &Options,
) -> Result<alloc::string::String, Error> {
    let cp = CodePage::new(code_page).ok_or(Error::UnknownCodePage(code_page))?;
    Ok(cp.decode(bytes, options)?.into_owned())
}
