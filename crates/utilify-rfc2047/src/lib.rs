// The README's examples use the IANA charsets of `utilify-codepages`;
// without them the crate docs are a short summary, so that doctests pass
// for every feature combination.
#![cfg_attr(feature = "codepages", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "codepages"),
    doc = "RFC 2047 encoded-words (`=?charset?B/Q?…?=`) for MIME header fields: \
           decoding, encoding with folding, a token iterator and pluggable \
           charsets. This build has the `codepages` feature disabled (only \
           US-ASCII, ISO-8859-1 and UTF-8 are built in); see the README for \
           the full documentation."
)]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(any(feature = "std", test))]
extern crate std;

#[cfg(feature = "alloc")]
mod backend;
#[cfg(feature = "codepages")]
mod charset;
#[cfg(feature = "codepages")]
mod charsets_generated;
#[cfg(feature = "alloc")]
mod codec;
#[cfg(feature = "alloc")]
mod decode;
#[cfg(feature = "alloc")]
mod encode;
#[cfg(feature = "alloc")]
mod error;
#[cfg(feature = "codepages")]
mod jis_generated;
#[cfg(feature = "codepages")]
mod narrow;
#[cfg(feature = "alloc")]
mod options;
#[cfg(feature = "alloc")]
mod sink;
#[cfg(feature = "alloc")]
mod tokens;
#[cfg(feature = "alloc")]
mod word;

#[cfg(feature = "alloc")]
pub use backend::{BasicCharset, BasicCharsets, CharsetDecoder, CharsetEncoder, CharsetError};
#[cfg(feature = "codepages")]
#[cfg_attr(docsrs, doc(cfg(feature = "codepages")))]
pub use charset::{Charset, CodePages};
#[cfg(feature = "alloc")]
pub use decode::{Decoder, unfold};
#[cfg(feature = "alloc")]
pub use encode::Encoder;
#[cfg(feature = "alloc")]
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "alloc")]
pub use options::{
    Context, DecodeOptions, EncodeMode, EncodeOptions, Encoding, MAX_LINE_LENGTH, MAX_WORD_LENGTH,
    Placement, Strictness,
};
#[cfg(feature = "alloc")]
pub use tokens::{Token, TokenKind, Tokens};
#[cfg(feature = "alloc")]
pub use word::EncodedWord;

#[cfg(feature = "alloc")]
use alloc::{borrow::Cow, string::String};

/// The charsets of the free functions.
#[cfg(feature = "codepages")]
type DefaultCharsets = CodePages;
#[cfg(all(feature = "alloc", not(feature = "codepages")))]
type DefaultCharsets = BasicCharsets;

/// Decodes the encoded-words in unstructured header text, strictly
/// ([`DecodeOptions::STRICT`]).
///
/// The charsets are those of `utilify-codepages` (`CodePages`) with the
/// `codepages` feature (default), otherwise [`BasicCharsets`]. Borrows when
/// there is nothing to decode or unfold.
///
/// ```
/// assert_eq!(
///     utilify_rfc2047::decode("=?ISO-8859-1?Q?Andr=E9?= Pirard")?,
///     "André Pirard"
/// );
/// assert!(matches!(utilify_rfc2047::decode("plain")?, std::borrow::Cow::Borrowed(_)));
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
///
/// # Errors
///
/// See [`Decoder::decode`].
#[cfg(feature = "alloc")]
pub fn decode<I: AsRef<[u8]> + ?Sized>(input: &I) -> Result<Cow<'_, str>> {
    Decoder::new(DefaultCharsets::default(), DecodeOptions::STRICT).decode(input)
}

/// Decodes the encoded-words in a header field body with these options
/// (and the charsets of [`decode`]).
///
/// ```
/// use utilify_rfc2047::{decode_with, Context, DecodeOptions};
///
/// let structured = DecodeOptions::STRICT.with_context(Context::Structured);
/// assert_eq!(decode_with("(=?ISO-8859-1?Q?a?= =?ISO-8859-1?Q?b?=)", &structured)?, "(ab)");
///
/// // Display names are phrases; addresses are never decoded.
/// let to = DecodeOptions::STRICT.with_context(Context::for_field("To"));
/// assert_eq!(
///     decode_with("=?UTF-8?Q?J=C3=B6rg?= <j@example.org>, =?UTF-8?Q?x?=@example.org", &to)?,
///     "Jörg <j@example.org>, =?UTF-8?Q?x?=@example.org"
/// );
///
/// // Lenient: unknown charsets and malformed words stay as they are.
/// let text = "=?x-unknown?Q?a?= =?UTF-8?Q?=E2=82=AC?=";
/// assert!(utilify_rfc2047::decode(text).is_err());
/// assert_eq!(decode_with(text, &DecodeOptions::LENIENT)?, "=?x-unknown?Q?a?= €");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
///
/// # Errors
///
/// See [`Decoder::decode`].
#[cfg(feature = "alloc")]
pub fn decode_with<'a, I: AsRef<[u8]> + ?Sized>(
    input: &'a I,
    options: &DecodeOptions,
) -> Result<Cow<'a, str>> {
    Decoder::new(DefaultCharsets::default(), *options).decode(input)
}

/// The [`Tokens`] of a header field body: ordinary text, white space
/// between encoded-words, and encoded-words, recognised as the options
/// say.
#[cfg(feature = "alloc")]
#[must_use]
pub fn tokens<'a>(text: &'a str, options: &DecodeOptions) -> Tokens<'a> {
    Tokens::new(text, options)
}

/// Encodes `text` for an unstructured field as UTF-8 "Q" encoded-words
/// where needed ([`EncodeMode::AsNeeded`]), folded so that no line exceeds
/// 76 characters (RFC 2047 §2) when the output starts a line. Use
/// [`Encoder::encode_field`] to account for the field name.
///
/// ```
/// assert_eq!(utilify_rfc2047::encode("Grüße"), "=?UTF-8?Q?Gr=C3=BC=C3=9Fe?=");
/// assert_eq!(utilify_rfc2047::encode("Hello world"), "Hello world");
/// assert_eq!(utilify_rfc2047::encode(""), "");
/// let long = utilify_rfc2047::encode(&"é".repeat(100));
/// assert!(long.split("\r\n").all(|line| line.len() <= 76));
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode(text: &str) -> String {
    // UTF-8 encodes every character and, with the default options, a word
    // always has room for one (tested); should that ever fail, one unfolded
    // line of words (at most 12 + 12 characters each) still holds the text.
    match Encoder::new(BasicCharset::Utf8).encode(text) {
        Ok(encoded) => encoded,
        Err(_) => {
            let flat = EncodeOptions::new()
                .with_mode(EncodeMode::Always)
                .with_folding(false);
            let mut out = String::new();
            for (k, c) in text.char_indices() {
                if k > 0 {
                    out.push(' ');
                }
                let mut buf = [0u8; 4];
                let _ = Encoder::new(BasicCharset::Utf8)
                    .with_options(flat.clone())
                    .encode_into(c.encode_utf8(&mut buf), &mut out);
            }
            out
        }
    }
}

/// Encodes `text` as UTF-8 encoded-words with these options; see
/// [`Encoder`] for other charsets.
///
/// ```
/// use utilify_rfc2047::{encode_with, EncodeMode, EncodeOptions, Encoding};
///
/// let opts = EncodeOptions::new().with_encoding(Encoding::B).with_mode(EncodeMode::Always);
/// assert_eq!(encode_with("Hi", &opts)?, "=?UTF-8?B?SGk=?=");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
///
/// # Errors
///
/// See [`Encoder::encode`].
#[cfg(feature = "alloc")]
pub fn encode_with(text: &str, options: &EncodeOptions) -> Result<String> {
    Encoder::new(BasicCharset::Utf8)
        .with_options(options.clone())
        .encode(text)
}
