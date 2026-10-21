//! A single encoded-word (RFC 2047 §2, RFC 2231 §5).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::{
    CharsetDecoder, CharsetError, Encoding, Error, ErrorKind, Placement, Strictness, codec,
};

/// The parts of an encoded-word `=?charset[*language]?encoding?encoded-text?=`.
///
/// Borrowed from the header text; [`Tokens`](crate::Tokens) yields them, and
/// [`EncodedWord::parse`] reads one on its own.
///
/// ```
/// use utilify_rfc2047::{BasicCharsets, EncodedWord, Encoding, Placement, Strictness};
///
/// let word = EncodedWord::parse("=?US-ASCII*EN?Q?Keith_Moore?=")?;
/// assert_eq!(word.charset_name(), "US-ASCII");
/// assert_eq!(word.language(), Some("EN"));
/// assert_eq!(word.encoding(), Encoding::Q);
/// assert_eq!(word.encoded_text(), "Keith_Moore");
/// assert_eq!(word.decode_octets()?, b"Keith Moore");
///
/// let mut text = String::new();
/// word.decode_into(&BasicCharsets, Strictness::Strict, Placement::Text, &mut text)?;
/// assert_eq!(text, "Keith Moore");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EncodedWord<'a> {
    raw: &'a str,
    charset: &'a str,
    language: Option<&'a str>,
    encoding: Encoding,
    encoded_text: &'a str,
    /// Offset of `encoded_text` within the word.
    text_offset: usize,
}

/// RFC 2047 §2 `token`: printable ASCII except SPACE and `especials`
/// (including `\`, verified erratum 506); `*` is excluded too, since
/// RFC 2231 §5 uses it to introduce the language.
pub(crate) fn is_token_char(c: u8) -> bool {
    matches!(c, 0x21..=0x7E) && !b"()<>@,;:\\\"/[]?.=*".contains(&c)
}

/// RFC 2231 §5 refers to RFC 1766: `1*8ALPHA *("-" 1*8ALPHA)`; digits are
/// allowed in subtags, as in its successors (BCP 47).
pub(crate) fn is_language_tag(tag: &str) -> bool {
    tag.split('-').enumerate().all(|(i, part)| {
        (1..=8).contains(&part.len())
            && part
                .bytes()
                .all(|c| c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
    })
}

/// The decoder's error for a charset backend's error, at word offset `at`.
pub(crate) fn charset_error(e: CharsetError, at: usize, name: &str) -> Error {
    let kind = match e {
        CharsetError::UnknownCharset => {
            return Error::new(ErrorKind::UnknownCharset, at).with_charset(name);
        }
        CharsetError::NotEndingInAscii { .. } => ErrorKind::NotEndingInAscii,
        _ => ErrorKind::Undecodable,
    };
    Error::new(kind, at).with_charset(name).with_source(e)
}

impl<'a> EncodedWord<'a> {
    /// Parses one encoded-word strictly (RFC 2047 §2 syntax, RFC 2231 §5
    /// language). The length limit and the charset are not checked here.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`], [`ErrorKind::InvalidCharsetName`],
    /// [`ErrorKind::InvalidLanguage`], [`ErrorKind::UnknownEncoding`],
    /// [`ErrorKind::EmptyEncodedText`] or
    /// [`ErrorKind::InvalidEncodedText`]; offsets are into `word`.
    pub fn parse(word: &'a str) -> Result<Self, Error> {
        let located = |e: Error| e.located(word.as_bytes());
        if let Some(p) = word
            .bytes()
            .position(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
        {
            return Err(located(Error::new(ErrorKind::Malformed, p)));
        }
        let malformed = || Error::new(ErrorKind::Malformed, 0);
        let inner = word
            .strip_prefix("=?")
            .and_then(|w| w.strip_suffix("?="))
            .filter(|_| word.len() >= 4)
            .ok_or_else(malformed)?;
        let (cs, rest) = inner.split_once('?').ok_or_else(malformed)?;
        let (enc, text) = rest.split_once('?').ok_or_else(malformed)?;
        let text_offset = 2 + cs.len() + 1 + enc.len() + 1;
        Self::from_parts(word, cs, enc, text, text_offset, true).map_err(located)
    }

    /// Validates the parts of `raw`; error offsets are into `raw`.
    pub(crate) fn from_parts(
        raw: &'a str,
        cs: &'a str,
        enc: &'a str,
        text: &'a str,
        text_offset: usize,
        strict: bool,
    ) -> Result<Self, Error> {
        let (charset, language) = match cs.split_once('*') {
            Some((c, l)) => (c, Some(l)),
            None => (cs, None),
        };
        if charset.is_empty() || (strict && !charset.bytes().all(is_token_char)) {
            return Err(Error::new(ErrorKind::InvalidCharsetName, 0));
        }
        if let Some(l) = language {
            if l.is_empty() || (strict && !is_language_tag(l)) {
                return Err(Error::new(ErrorKind::InvalidLanguage, 0));
            }
        }
        let encoding = match enc {
            "B" | "b" => Encoding::B,
            "Q" | "q" => Encoding::Q,
            _ => return Err(Error::new(ErrorKind::UnknownEncoding, 0)),
        };
        if strict && text.is_empty() {
            return Err(Error::new(ErrorKind::EmptyEncodedText, 0));
        }
        // §2: "Any printable ASCII character other than "?" or SPACE".
        if let Some(p) = text
            .bytes()
            .position(|c| c == b'?' || (strict && !matches!(c, 0x21..=0x7E)))
        {
            return Err(Error::new(ErrorKind::InvalidEncodedText, text_offset + p));
        }
        Ok(Self {
            raw,
            charset,
            language,
            encoding,
            encoded_text: text,
            text_offset,
        })
    }

    /// The whole word as written.
    #[must_use]
    pub fn as_str(&self) -> &'a str {
        self.raw
    }

    /// The charset name as written (without the language).
    #[must_use]
    pub fn charset_name(&self) -> &'a str {
        self.charset
    }

    /// The RFC 2231 language tag, if any.
    #[must_use]
    pub fn language(&self) -> Option<&'a str> {
        self.language
    }

    /// The encoding.
    #[must_use]
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// The encoded-text.
    #[must_use]
    pub fn encoded_text(&self) -> &'a str {
        self.encoded_text
    }

    /// The registered charset, if `utilify-codepages` has it.
    #[cfg(feature = "codepages")]
    #[cfg_attr(docsrs, doc(cfg(feature = "codepages")))]
    #[must_use]
    pub fn charset(&self) -> Option<crate::Charset> {
        crate::Charset::from_name(self.charset)
    }

    /// Decodes the octets of the encoded-text strictly, as in
    /// unstructured text.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidEncodedText`] with the offset within the word.
    pub fn decode_octets(&self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.decode_octets_into(Strictness::Strict, Placement::Text, &mut out)?;
        Ok(out)
    }

    /// Decodes the octets of the encoded-text and appends them to `out`.
    /// `placement` selects the "Q" restrictions of RFC 2047 §5 (strict
    /// only).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidEncodedText`] (strict; lenient only for "B"
    /// text that is not base64 at all) with the offset within the word;
    /// `out` is unchanged then.
    pub fn decode_octets_into(
        &self,
        strictness: Strictness,
        placement: Placement,
        out: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let strict = strictness == Strictness::Strict;
        let text = self.encoded_text.as_bytes();
        // Decoded into a local buffer, so that `out` grows only by
        // validated octets and is untouched on error.
        let mut local = Vec::new();
        let r = match self.encoding {
            Encoding::B => codec::decode_b(text, strict, &mut local),
            Encoding::Q => codec::decode_q(text, strict, placement, &mut local),
        };
        r.map_err(|p| Error::new(ErrorKind::InvalidEncodedText, self.text_offset + p))?;
        out.extend_from_slice(&local);
        Ok(())
    }

    /// Decodes the word with a charset backend and appends the text to
    /// `out`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidEncodedText`], [`ErrorKind::UnknownCharset`],
    /// [`ErrorKind::Undecodable`] or [`ErrorKind::NotEndingInAscii`];
    /// offsets are into the word, and `out` is unchanged.
    pub fn decode_into<C: CharsetDecoder + ?Sized>(
        &self,
        charsets: &C,
        strictness: Strictness,
        placement: Placement,
        out: &mut String,
    ) -> Result<(), Error> {
        let mut octets = Vec::new();
        if let Err(e) = self.decode_octets_into(strictness, placement, &mut octets) {
            return Err(self.unknown_charset(charsets, strictness).unwrap_or(e));
        }
        self.decode_octets_with(charsets, &octets, strictness, out)
    }

    /// The decoder's charset step: `octets` (this word's, or several
    /// joined words') in this word's charset.
    pub(crate) fn decode_octets_with<C: CharsetDecoder + ?Sized>(
        &self,
        charsets: &C,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), Error> {
        let mut local = String::new();
        charsets
            .decode(self.charset, octets, strictness, &mut local)
            .map_err(|e| charset_error(e, 0, self.charset))?;
        out.push_str(&local);
        Ok(())
    }

    /// [`ErrorKind::UnknownCharset`] if the backend does not know the
    /// charset (asked with no octets), so that an unknown charset is
    /// reported before invalid encoded-text, whatever the backend.
    pub(crate) fn unknown_charset<C: CharsetDecoder + ?Sized>(
        &self,
        charsets: &C,
        strictness: Strictness,
    ) -> Option<Error> {
        let mut scratch = String::new();
        match charsets.decode(self.charset, &[], strictness, &mut scratch) {
            Err(CharsetError::UnknownCharset) => {
                Some(Error::new(ErrorKind::UnknownCharset, 0).with_charset(self.charset))
            }
            _ => None,
        }
    }

    /// Decodes the word strictly, as in unstructured text, with the IANA
    /// charsets of `utilify-codepages`.
    ///
    /// # Errors
    ///
    /// As [`EncodedWord::decode_into`].
    #[cfg(feature = "codepages")]
    #[cfg_attr(docsrs, doc(cfg(feature = "codepages")))]
    pub fn decode(&self) -> Result<String, Error> {
        let mut out = String::new();
        self.decode_into(
            &crate::CodePages,
            Strictness::Strict,
            Placement::Text,
            &mut out,
        )
        .map_err(|e| e.located(self.raw.as_bytes()))?;
        Ok(out)
    }
}

impl fmt::Display for EncodedWord<'_> {
    /// Writes the word as it was written.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.raw)
    }
}
