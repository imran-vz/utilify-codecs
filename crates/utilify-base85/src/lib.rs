#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod alphabet;
#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod budget;
mod display;
mod engine;
mod error;
#[cfg(feature = "std")]
mod io;
mod options;
pub mod rfc1924;
#[cfg(feature = "std")]
mod stream;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;
mod unicode;

pub use alphabet::Alphabet;
pub use display::Base85Display;
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::{DecoderReader, EncoderWriter};
pub use options::{Delimiters, Options};
pub use unicode::{UnicodeAlphabet, UnicodeDisplay, UnicodeOptions};

/// Encodes `data` with [`Options::ASCII85`], the PLRM 3rd ed. §3.13.3
/// filter form: ends with the `~>` EOD marker, newline at least every 80
/// characters. Use [`Options::ASCII85_BARE`] for the groups alone.
///
/// ```
/// assert_eq!(utilify_base85::encode(b"Hello World!"), "87cURD]i,\"Ebo80~>");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(data: impl AsRef<[u8]>) -> alloc::string::String {
    // ASCII85 accepts every length and its options are valid.
    Options::ASCII85.encode(data).unwrap_or_default()
}

/// Decodes [`Options::ASCII85`], the PLRM filter form: white space ignored,
/// the `~>` EOD marker required. Use [`Options::ADOBE`] for `<~ … ~>`
/// strings and [`Options::ASCII85_BARE`] for bare groups.
///
/// ```
/// assert_eq!(utilify_base85::decode("87cURD]i,\n\"Ebo80~>")?, b"Hello World!");
/// # Ok::<(), utilify_base85::Error>(())
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode(input: impl AsRef<[u8]>) -> Result<alloc::vec::Vec<u8>> {
    Options::ASCII85.decode(input)
}
