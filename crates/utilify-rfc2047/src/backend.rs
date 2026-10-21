//! Charset backends: the traits the decoder and encoder use to turn octets
//! into text and back, and the built-in US-ASCII / ISO-8859-1 / UTF-8
//! backend.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::Strictness;

/// The error a charset backend reports.
///
/// Positions are byte offsets: into the octets for decoding, into the text
/// for encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CharsetError {
    /// The backend does not know the charset name (RFC 2047 §6.3).
    UnknownCharset,
    /// A byte sequence is invalid, truncated or unmapped in the charset.
    Undecodable {
        /// Offset of the first byte of the sequence.
        position: usize,
        /// Number of bytes rejected (at least 1).
        length: usize,
    },
    /// The octets of a code-switching charset do not end in ASCII (RFC
    /// 2047 §3): a shift or designation starting at `position` is not
    /// undone.
    NotEndingInAscii {
        /// Offset of the last switch away from ASCII.
        position: usize,
    },
    /// A character has no encoding in the charset.
    Unencodable {
        /// Offset of the character in the text.
        position: usize,
        /// The character.
        character: char,
    },
}

impl fmt::Display for CharsetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            CharsetError::UnknownCharset => f.write_str("unknown charset"),
            CharsetError::Undecodable { position, length } => write!(
                f,
                "invalid or unmapped {length}-byte sequence at octet {position}"
            ),
            CharsetError::NotEndingInAscii { position } => write!(
                f,
                "the switch away from ASCII at octet {position} is not undone"
            ),
            CharsetError::Unencodable {
                position,
                character,
            } => write!(
                f,
                "character U+{:04X} at byte {position} is not encodable",
                u32::from(character)
            ),
        }
    }
}

impl core::error::Error for CharsetError {}

/// Turns the octets of an encoded-word into text, by charset name.
///
/// This is the decoding extension point: [`BasicCharsets`] knows US-ASCII,
/// ISO-8859-1 and UTF-8; `CodePages` (feature `codepages`) knows every
/// IANA-registered charset with a code page in `utilify-codepages`; other
/// libraries (encoding_rs, ICU) can be adapted by implementing this
/// trait. A tuple `(A, B)` asks `A` first and `B` for the charsets `A`
/// answers [`CharsetError::UnknownCharset`] to; `A` decodes into a local
/// buffer (so a refusal leaves nothing behind), `B` writes to the
/// destination directly, which the contract below allows (the crate's
/// decoders always pass a buffer of their own and copy from it on
/// success).
///
/// ```
/// use utilify_rfc2047::{BasicCharsets, CharsetDecoder, CharsetError, DecodeOptions, Decoder, Strictness};
///
/// /// A private charset: every octet is a Unicode code point plus 0x100.
/// struct Shifted;
///
/// impl CharsetDecoder for Shifted {
///     fn decode(&self, name: &str, octets: &[u8], _: Strictness, out: &mut String)
///         -> Result<(), CharsetError>
///     {
///         if !name.eq_ignore_ascii_case("x-shifted") {
///             return Err(CharsetError::UnknownCharset);
///         }
///         out.extend(octets.iter().filter_map(|&b| char::from_u32(0x100 + u32::from(b))));
///         Ok(())
///     }
/// }
///
/// let decoder = Decoder::new((Shifted, BasicCharsets), DecodeOptions::STRICT);
/// assert_eq!(decoder.decode("=?x-shifted?Q?=01?= =?UTF-8?Q?=C3=A9?=")?, "āé");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
pub trait CharsetDecoder {
    /// Decodes `octets` in the charset called `name` (as written in the
    /// encoded-word, without an RFC 2231 language; compare names without
    /// regard to ASCII case, RFC 2978 §2.3) and appends the text to `out`.
    ///
    /// [`Strictness::Strict`]: reject octets that are invalid in the
    /// charset ([`CharsetError::Undecodable`]) and, for code-switching
    /// charsets, octets that do not end in ASCII
    /// ([`CharsetError::NotEndingInAscii`], RFC 2047 §3).
    /// [`Strictness::Lenient`]: replace invalid sequences with U+FFFD.
    ///
    /// # Errors
    ///
    /// [`CharsetError::UnknownCharset`] for a charset the backend does
    /// not know (in either mode), the errors above in strict mode. On
    /// error, `out` may hold partial output, which the caller discards.
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError>;

    /// Whether the octets of adjacent words in charset `name` may be
    /// joined to recover a character split across them
    /// ([`DecodeOptions::with_join_adjacent`](crate::DecodeOptions::with_join_adjacent)):
    /// only for charsets whose octet sequences concatenate (no byte order
    /// mark handling, no shift states). The default, `false`, never joins.
    fn can_join(&self, name: &str) -> bool {
        let _ = name;
        false
    }
}

/// Turns text into the octets of one charset, for the encoder.
///
/// Implemented by [`BasicCharset`] and `Charset` (feature `codepages`).
pub trait CharsetEncoder {
    /// The charset name written into encoded-words; it must be an RFC
    /// 2047 §2 `token` without `*` (the encoder checks).
    fn name(&self) -> &str;

    /// Encodes `text` and appends the octets to `out`. The octets must be
    /// self-contained: decodable on their own and, for code-switching
    /// charsets, ending in ASCII (RFC 2047 §3).
    ///
    /// # Errors
    ///
    /// [`CharsetError::Unencodable`] for a character the charset lacks
    /// (position: its offset in `text`).
    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError>;

    /// Whether the encoding of a text is always the concatenation of the
    /// encodings of its characters (no shift states, no byte order mark).
    /// The encoder then appends characters one at a time; otherwise it
    /// re-encodes the word's text for every character it adds. The default,
    /// `false`, is always correct.
    fn is_stateless(&self) -> bool {
        false
    }
}

impl<T: CharsetDecoder + ?Sized> CharsetDecoder for &T {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        (**self).decode(name, octets, strictness, out)
    }
    fn can_join(&self, name: &str) -> bool {
        (**self).can_join(name)
    }
}

impl<T: CharsetDecoder + ?Sized> CharsetDecoder for Box<T> {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        (**self).decode(name, octets, strictness, out)
    }
    fn can_join(&self, name: &str) -> bool {
        (**self).can_join(name)
    }
}

impl<A: CharsetDecoder, B: CharsetDecoder> CharsetDecoder for (A, B) {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        let mut local = String::new();
        match self.0.decode(name, octets, strictness, &mut local) {
            Err(CharsetError::UnknownCharset) => self.1.decode(name, octets, strictness, out),
            Err(e) => Err(e),
            Ok(()) => {
                out.push_str(&local);
                Ok(())
            }
        }
    }

    /// `A`'s answer if `A` knows the charset, otherwise `B`'s.
    fn can_join(&self, name: &str) -> bool {
        let mut scratch = String::new();
        match self.0.decode(name, &[], Strictness::Lenient, &mut scratch) {
            Err(CharsetError::UnknownCharset) => self.1.can_join(name),
            _ => self.0.can_join(name),
        }
    }
}

impl<T: CharsetEncoder + ?Sized> CharsetEncoder for &T {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        (**self).encode(text, out)
    }
    fn is_stateless(&self) -> bool {
        (**self).is_stateless()
    }
}

impl<T: CharsetEncoder + ?Sized> CharsetEncoder for Box<T> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        (**self).encode(text, out)
    }
    fn is_stateless(&self) -> bool {
        (**self).is_stateless()
    }
}

/// The charsets every build knows, without tables: US-ASCII, ISO-8859-1
/// and UTF-8 (RFC 3629).
///
/// ```
/// use utilify_rfc2047::{BasicCharset, CharsetEncoder};
///
/// assert_eq!(BasicCharset::from_name("latin1"), Some(BasicCharset::Iso8859_1));
/// assert_eq!(BasicCharset::Utf8.name(), "UTF-8");
/// let mut octets = Vec::new();
/// BasicCharset::Iso8859_1.encode("é", &mut octets).unwrap();
/// assert_eq!(octets, b"\xE9");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum BasicCharset {
    /// US-ASCII (ANSI X3.4-1968): octets 0x00-0x7F.
    UsAscii,
    /// ISO-8859-1 as registered (ISO 8859-1 plus the ISO 6429 control
    /// characters): octet n is U+00nn.
    Iso8859_1,
    /// UTF-8 (RFC 3629).
    Utf8,
}

/// IANA registry names and aliases (lowercase) of the basic charsets.
/// Sorted by bytes (checked by a test).
const BASIC_NAMES: [(&str, BasicCharset); 21] = [
    ("ansi_x3.4-1968", BasicCharset::UsAscii),
    ("ansi_x3.4-1986", BasicCharset::UsAscii),
    ("cp367", BasicCharset::UsAscii),
    ("cp819", BasicCharset::Iso8859_1),
    ("csascii", BasicCharset::UsAscii),
    ("csisolatin1", BasicCharset::Iso8859_1),
    ("csutf8", BasicCharset::Utf8),
    ("ibm367", BasicCharset::UsAscii),
    ("ibm819", BasicCharset::Iso8859_1),
    ("iso-8859-1", BasicCharset::Iso8859_1),
    ("iso-ir-100", BasicCharset::Iso8859_1),
    ("iso-ir-6", BasicCharset::UsAscii),
    ("iso646-us", BasicCharset::UsAscii),
    ("iso_646.irv:1991", BasicCharset::UsAscii),
    ("iso_8859-1", BasicCharset::Iso8859_1),
    ("iso_8859-1:1987", BasicCharset::Iso8859_1),
    ("l1", BasicCharset::Iso8859_1),
    ("latin1", BasicCharset::Iso8859_1),
    ("us", BasicCharset::UsAscii),
    ("us-ascii", BasicCharset::UsAscii),
    ("utf-8", BasicCharset::Utf8),
];

impl BasicCharset {
    /// Looks up an IANA name or alias of US-ASCII, ISO-8859-1 or UTF-8
    /// (ASCII case-insensitive, RFC 2978 §2.3).
    #[must_use]
    pub fn from_name(name: &str) -> Option<BasicCharset> {
        if name.len() > 20 || !name.is_ascii() {
            return None;
        }
        let mut key = [0u8; 20];
        let key = &mut key[..name.len()];
        key.copy_from_slice(name.as_bytes());
        key.make_ascii_lowercase();
        BASIC_NAMES
            .binary_search_by(|(n, _)| n.as_bytes().cmp(key))
            .ok()
            .map(|i| BASIC_NAMES[i].1)
    }

    /// The preferred MIME name.
    #[must_use]
    pub const fn mime_name(self) -> &'static str {
        match self {
            BasicCharset::UsAscii => "US-ASCII",
            BasicCharset::Iso8859_1 => "ISO-8859-1",
            BasicCharset::Utf8 => "UTF-8",
        }
    }

    /// Decodes `octets` and appends the text to `out` (strict: invalid
    /// octets are an error; lenient: U+FFFD, as the WHATWG UTF-8 decoder
    /// does for UTF-8).
    ///
    /// # Errors
    ///
    /// [`CharsetError::Undecodable`] in strict mode; `out` is unchanged
    /// then.
    pub fn decode_into(
        self,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        let mut local = String::new();
        self.decode_local(octets, strictness, &mut local)?;
        out.push_str(&local);
        Ok(())
    }

    fn decode_local(
        self,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        let strict = strictness == Strictness::Strict;
        match self {
            BasicCharset::Iso8859_1 => out.extend(octets.iter().map(|&b| char::from(b))),
            BasicCharset::UsAscii => {
                for (position, &b) in octets.iter().enumerate() {
                    if b.is_ascii() {
                        out.push(char::from(b));
                    } else if strict {
                        return Err(CharsetError::Undecodable {
                            position,
                            length: 1,
                        });
                    } else {
                        out.push('\u{FFFD}');
                    }
                }
            }
            BasicCharset::Utf8 => match core::str::from_utf8(octets) {
                Ok(s) => out.push_str(s),
                Err(e) if strict => {
                    return Err(CharsetError::Undecodable {
                        position: e.valid_up_to(),
                        length: e.error_len().unwrap_or(octets.len() - e.valid_up_to()),
                    });
                }
                Err(_) => out.push_str(&String::from_utf8_lossy(octets)),
            },
        }
        Ok(())
    }
}

impl fmt::Display for BasicCharset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.mime_name())
    }
}

impl core::str::FromStr for BasicCharset {
    type Err = CharsetError;

    fn from_str(s: &str) -> Result<Self, CharsetError> {
        BasicCharset::from_name(s).ok_or(CharsetError::UnknownCharset)
    }
}

impl CharsetEncoder for BasicCharset {
    fn name(&self) -> &str {
        self.mime_name()
    }

    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        let limit = match self {
            BasicCharset::Utf8 => {
                out.extend_from_slice(text.as_bytes());
                return Ok(());
            }
            BasicCharset::UsAscii => 0x7F,
            BasicCharset::Iso8859_1 => 0xFF,
        };
        // Checked before `out` is touched, so it is unchanged on error.
        if let Some((position, character)) =
            text.char_indices().find(|&(_, c)| u32::from(c) > limit)
        {
            return Err(CharsetError::Unencodable {
                position,
                character,
            });
        }
        out.extend(text.chars().filter_map(|c| u8::try_from(u32::from(c)).ok()));
        Ok(())
    }

    fn is_stateless(&self) -> bool {
        true
    }
}

/// A [`CharsetDecoder`] for US-ASCII, ISO-8859-1 and UTF-8 with their IANA
/// aliases ([`BasicCharset`]); every other charset is unknown. Needs no
/// tables and works in `no_std`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BasicCharsets;

impl CharsetDecoder for BasicCharsets {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        BasicCharset::from_name(name)
            .ok_or(CharsetError::UnknownCharset)?
            .decode_into(octets, strictness, out)
    }

    /// All three concatenate.
    fn can_join(&self, name: &str) -> bool {
        BasicCharset::from_name(name).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sorted() {
        assert!(BASIC_NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(BASIC_NAMES.iter().all(|(n, _)| n.len() <= 20));
    }
}
