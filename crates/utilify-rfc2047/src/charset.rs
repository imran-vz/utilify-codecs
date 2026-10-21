//! MIME charset names (IANA "Character Sets" registry) and their code pages.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use utilify_codepages::{OnError, Options};

use crate::{CharsetDecoder, CharsetEncoder, CharsetError, Strictness};

use crate::charsets_generated::{ENTRIES, ISO_8859_1, NAMES, US_ASCII, UTF_8};
use crate::narrow;

/// How the bytes of a charset are turned into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// Exactly the code page.
    Plain,
    /// "UTF-16" (RFC 2781 §4.3): a leading byte order mark selects the byte
    /// order and is removed; without one the text is big-endian.
    Utf16Bom,
    /// "UTF-32": as `Utf16Bom`, with UTF-32 byte order marks.
    Utf32Bom,
    /// "ISO-10646-UCS-2": big-endian 16-bit code units, no surrogates
    /// (ISO/IEC 10646 UCS-2 has no surrogate mechanism), so nothing above
    /// U+FFFF.
    Ucs2,
    /// "GB2312" (EUC-CN, RFC 1922 §2): GB 2312 within code page 936.
    Gb2312,
    /// "EUC-KR" (RFC 1557 §1), "KS_C_5601-1987": KS X 1001 within code
    /// page 949.
    EucKr,
    /// "Big5": Big5-1984 within code page 950.
    Big5,
    /// "Shift_JIS": JIS X 0201 katakana and JIS X 0208 (JIS mapping).
    ShiftJis,
    /// "EUC-JP": JIS X 0208, JIS X 0201 katakana, JIS X 0212 (JIS mapping).
    EucJp,
    /// "ISO-2022-JP" (RFC 1468, JIS mapping).
    Iso2022Jp,
}

/// One registered charset (generated from the IANA registry).
#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) struct Entry {
    /// Preferred MIME name, or the registry name when there is none.
    pub(crate) name: &'static str,
    /// The first registered name that is an RFC 2047 `token` (used when
    /// encoding).
    pub(crate) token: &'static str,
    pub(crate) mib_enum: u16,
    pub(crate) code_page: u32,
    pub(crate) kind: Kind,
}

/// A MIME charset from the IANA "Character Sets" registry, backed by a code
/// page of [`utilify_codepages`].
///
/// Names and aliases are matched without regard to ASCII case (RFC 2978
/// §2.3). 112 registered charsets have a code page; see the crate
/// documentation for the mapping rules.
///
/// ```
/// use utilify_rfc2047::Charset;
///
/// let latin1 = Charset::from_name("latin1").unwrap();
/// assert_eq!(latin1.name(), "ISO-8859-1");
/// assert_eq!(latin1.code_page(), 28591);
/// assert_eq!(Charset::from_name("CP367"), Some(Charset::US_ASCII));
/// assert_eq!(Charset::from_name("Shift_JIS").unwrap().code_page(), 932);
/// assert!(Charset::from_name("x-unknown").is_none());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Charset(pub(crate) &'static Entry);

impl Charset {
    /// UTF-8 (RFC 3629).
    pub const UTF_8: Charset = Charset(&ENTRIES[UTF_8]);
    /// US-ASCII.
    pub const US_ASCII: Charset = Charset(&ENTRIES[US_ASCII]);
    /// ISO-8859-1.
    pub const ISO_8859_1: Charset = Charset(&ENTRIES[ISO_8859_1]);

    /// Looks up a registered charset name or alias (ASCII case-insensitive).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Charset> {
        if name.is_empty() || name.len() > 40 || !name.is_ascii() {
            return None;
        }
        let mut key = [0u8; 40];
        let key = &mut key[..name.len()];
        key.copy_from_slice(name.as_bytes());
        key.make_ascii_lowercase();
        NAMES
            .binary_search_by(|(n, _)| n.as_bytes().cmp(key))
            .ok()
            .map(|i| Charset(&ENTRIES[usize::from(NAMES[i].1)]))
    }

    /// Every charset that has a code page, in registry order.
    pub fn all() -> impl ExactSizeIterator<Item = Charset> + Clone {
        ENTRIES.iter().map(Charset)
    }

    /// The preferred MIME name (or the registry's name when it has none).
    #[must_use]
    pub fn name(self) -> &'static str {
        self.0.name
    }

    /// The name written into encoded-words: the preferred name when it is
    /// an RFC 2047 `token`, otherwise the first alias that is.
    #[must_use]
    pub fn mime_name(self) -> &'static str {
        self.0.token
    }

    /// The registry's MIBenum.
    #[must_use]
    pub fn mib_enum(self) -> u16 {
        self.0.mib_enum
    }

    /// The code page number used: for "UTF-16" and "UTF-32", the
    /// big-endian page used when there is no byte order mark; for
    /// GB2312, EUC-KR, KS_C_5601-1987, Big5, Shift_JIS, EUC-JP and
    /// ISO-2022-JP, the Windows page used by [`Charset::decode_lenient`]
    /// (strict decoding and encoding use the registered charset, see
    /// [`Charset::decode`]).
    #[must_use]
    pub fn code_page(self) -> u32 {
        self.0.code_page
    }

    /// Decodes `bytes` in this charset strictly, as its standard defines it.
    ///
    /// The CJK charsets that Windows extends accept only their registered
    /// repertoire, and Windows' extra sequences are rejected (see
    /// [`Charset::decode_lenient`]):
    ///
    /// - GB2312: GB 2312 (EUC-CN), with code page 936's mapping;
    /// - EUC-KR and KS_C_5601-1987: KS X 1001 (EUC form), with 949's
    ///   mapping (the same as unicode.org's KSX1001.TXT);
    /// - Big5: Big5-1984 (A140-A3BF, A440-C67E, C940-F9D5), with 950's
    ///   mapping;
    /// - Shift_JIS, EUC-JP, ISO-2022-JP: JIS X 0208 (and JIS X 0201
    ///   katakana; JIS X 0212 in EUC-JP; JIS X 0201 Roman after `ESC ( J`
    ///   in ISO-2022-JP), with the JIS mappings of unicode.org's
    ///   JIS0208.TXT and JIS0212.TXT, so 1-33 is U+301C WAVE DASH, not
    ///   Windows' U+FF5E. Shift_JIS's single bytes are JIS X 0201
    ///   (SHIFTJIS.TXT: 0x5C is U+00A5, 0x7E U+203E; `\` is 0x815F and `~`
    ///   is not encodable); EUC-JP's are ASCII.
    ///
    /// ISO-10646-UCS-2 rejects surrogate code units. Windows-31J, CP51932,
    /// CP50220 and GBK are the Windows pages themselves.
    ///
    /// Code-switching charsets (ISO-2022-JP, CP50220, ISO-2022-KR,
    /// HZ-GB-2312, UTF-7) must end in ASCII: an unterminated escape, shift
    /// or base64 run is rejected from where it starts.
    ///
    /// ```
    /// use utilify_rfc2047::Charset;
    ///
    /// let jis = Charset::from_name("ISO-2022-JP").unwrap();
    /// assert_eq!(jis.decode(b"\x1B$B$\"\x1B(B").unwrap(), "あ");
    /// assert!(jis.decode(b"\x1B$B$\"").is_err());
    /// assert_eq!(jis.decode_lenient(b"\x1B$B$\"").unwrap(), "あ");
    ///
    /// let gb2312 = Charset::from_name("GB2312").unwrap();
    /// assert_eq!(gb2312.decode(b"\xC4\xE3").unwrap(), "你");
    /// // 0x81 0x40 is GBK's U+4E02, outside GB 2312.
    /// assert!(gb2312.decode(b"\x81\x40").is_err());
    /// assert_eq!(gb2312.decode_lenient(b"\x81\x40").unwrap(), "丂");
    /// ```
    ///
    /// # Errors
    ///
    /// [`CharsetError::Undecodable`] for invalid or unmapped bytes (the
    /// first such sequence; an unterminated shift from where it starts).
    pub fn decode(self, bytes: &[u8]) -> Result<String, CharsetError> {
        let text = self.decode_impl(bytes, OnError::Fail, false)?;
        // A code-switching charset must end in ASCII (RFC 1468, RFC 1557,
        // RFC 1843, RFC 2152 / RFC 2047 §3): an unterminated shift is
        // rejected from where it starts.
        if let Some(position) = self.unterminated(bytes) {
            return Err(CharsetError::Undecodable {
                position,
                length: bytes.len() - position,
            });
        }
        Ok(text)
    }

    /// Decodes `bytes` with the strict rules of [`Charset::decode`], but
    /// with U+FFFD for each rejected sequence (and at the end for an
    /// unterminated shift).
    ///
    /// ```
    /// use utilify_rfc2047::Charset;
    ///
    /// let gb2312 = Charset::from_name("GB2312").unwrap();
    /// assert_eq!(gb2312.decode_replacing(b"\x81\x40\xC4\xE3").unwrap(), "\u{FFFD}@你");
    /// ```
    ///
    /// # Errors
    ///
    /// Only if the code page is not compiled into `utilify-codepages`
    /// ([`CharsetError::UnknownCharset`]).
    pub fn decode_replacing(self, bytes: &[u8]) -> Result<String, CharsetError> {
        let mut text = self.decode_impl(bytes, OnError::Replace, false)?;
        if self.unterminated(bytes).is_some() {
            text.push('\u{FFFD}');
        }
        Ok(text)
    }

    /// Strict decoding without the end-in-ASCII check (encoded-words
    /// report that as [`CharsetError::NotEndingInAscii`]).
    pub(crate) fn decode_strict_unchecked(self, bytes: &[u8]) -> Result<String, CharsetError> {
        self.decode_impl(bytes, OnError::Fail, false)
    }

    /// Decodes `bytes` leniently: invalid sequences become U+FFFD (as
    /// `utilify-codepages` recovers from them), and GB2312, EUC-KR,
    /// KS_C_5601-1987, Big5, Shift_JIS, EUC-JP and ISO-2022-JP are decoded
    /// with the Windows code page for the charset (936, 949, 949, 950,
    /// 932, 51932, 50220): extension sequences are accepted and the
    /// Japanese charsets use Windows' mapping (0x8160 in Shift_JIS is
    /// U+FF5E); code page 51932 has no JIS X 0212, so EUC-JP's SS3
    /// sequences become U+FFFD (`8F B0 A1` gives U+FFFD and "亜"). These are Microsoft's code pages, not the WHATWG Encoding
    /// Standard's decoders, which differ from 932, 936 and 950 on some
    /// sequences. ISO-10646-UCS-2 is read as UTF-16BE.
    ///
    /// ```
    /// use utilify_rfc2047::Charset;
    ///
    /// let sjis = Charset::from_name("Shift_JIS").unwrap();
    /// assert_eq!(sjis.decode(b"\x81\x60").unwrap(), "\u{301C}");
    /// assert_eq!(sjis.decode_lenient(b"\x81\x60").unwrap(), "\u{FF5E}");
    /// ```
    ///
    /// # Errors
    ///
    /// Only if the code page is not compiled into `utilify-codepages`
    /// ([`CharsetError::UnknownCharset`]).
    pub fn decode_lenient(self, bytes: &[u8]) -> Result<String, CharsetError> {
        self.decode_impl(bytes, OnError::Replace, true)
    }

    fn decode_impl(
        self,
        bytes: &[u8],
        on_error: OnError,
        lenient: bool,
    ) -> Result<String, CharsetError> {
        let options = Options::new().with_on_error(on_error);
        let (page, body) = match self.0.kind {
            Kind::Plain => (self.0.code_page, bytes),
            Kind::Ucs2 if lenient => (1201, bytes),
            Kind::Ucs2 => return narrow::decode_ucs2(bytes, on_error).map_err(map_error),
            Kind::Gb2312
            | Kind::EucKr
            | Kind::Big5
            | Kind::ShiftJis
            | Kind::EucJp
            | Kind::Iso2022Jp => {
                if lenient {
                    // Lenient: the Windows code page for the charset.
                    (self.0.code_page, bytes)
                } else {
                    return narrow::decode(self.0.kind, self.0.code_page, bytes, on_error)
                        .map_err(map_error);
                }
            }
            Kind::Utf16Bom => match bytes {
                [0xFE, 0xFF, rest @ ..] => (1201, rest),
                [0xFF, 0xFE, rest @ ..] => (1200, rest),
                _ => (1201, bytes),
            },
            Kind::Utf32Bom => match bytes {
                [0x00, 0x00, 0xFE, 0xFF, rest @ ..] => (12001, rest),
                [0xFF, 0xFE, 0x00, 0x00, rest @ ..] => (12000, rest),
                _ => (12001, bytes),
            },
        };
        // Positions after a removed byte order mark are into `bytes`.
        let shift = bytes.len() - body.len();
        utilify_codepages::decode(page, body, &options).map_err(|e| match map_error(e) {
            CharsetError::Undecodable { position, length } => CharsetError::Undecodable {
                position: position + shift,
                length,
            },
            other => other,
        })
    }

    /// Encodes `text` in this charset, failing on unencodable characters.
    /// "UTF-16" and "UTF-32" are written big-endian; a leading U+FEFF gets
    /// a byte order mark in front so that decoding keeps it. The
    /// registered CJK charsets write only their repertoire with the strict
    /// mapping (see [`Charset::decode`]); ISO-10646-UCS-2 only the Basic
    /// Multilingual Plane. The ISO-2022 charsets reject ESC, SO and SI,
    /// which would read as shift functions, and every encoding ends in
    /// ASCII (RFC 2047 §3; a UTF-7 shift is closed with `-`).
    ///
    /// ```
    /// use utilify_rfc2047::Charset;
    ///
    /// let euc_kr = Charset::from_name("EUC-KR").unwrap();
    /// assert_eq!(euc_kr.encode("가").unwrap(), b"\xB0\xA1");
    /// assert!(euc_kr.encode("갂").is_err()); // only in UHC (code page 949)
    /// ```
    ///
    /// # Errors
    ///
    /// [`CharsetError::Unencodable`] for a character the charset lacks.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, CharsetError> {
        let mut out = match self.0.kind {
            Kind::Ucs2 => narrow::encode_ucs2(text),
            Kind::Gb2312
            | Kind::EucKr
            | Kind::Big5
            | Kind::ShiftJis
            | Kind::EucJp
            | Kind::Iso2022Jp => narrow::encode(self.0.kind, self.0.code_page, text),
            Kind::Plain | Kind::Utf16Bom | Kind::Utf32Bom => {
                utilify_codepages::encode(self.0.code_page, text, &Options::new())
            }
        }
        .map_err(map_error)?;
        // RFC 2047 §3: end every word's octets with any UTF-7 shift
        // explicitly terminated.
        if self.0.code_page == 65000 && !self.ends_in_ascii(&out) {
            out.push(b'-');
        }
        if text.starts_with('\u{FEFF}') {
            match self.0.kind {
                Kind::Utf16Bom => {
                    out.splice(0..0, [0xFE, 0xFF]);
                }
                Kind::Utf32Bom => {
                    out.splice(0..0, [0, 0, 0xFE, 0xFF]);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Whether encoding depends on the preceding characters (shift states),
    /// so that a word's octets are not the concatenation of its characters'.
    pub(crate) fn is_stateful(self) -> bool {
        matches!(self.0.code_page, 50220..=50222 | 50225 | 52936 | 65000)
    }

    /// RFC 2047 §3: octets in a code-switching charset (ISO-2022, HZ,
    /// UTF-7) must select ASCII again by the end of the encoded-word.
    /// `octets` must already decode without error.
    pub(crate) fn ends_in_ascii(self, octets: &[u8]) -> bool {
        self.unterminated(octets).is_none()
    }

    /// Where the octets leave ASCII for the last time without returning
    /// (`None` when they end in ASCII, or the charset does not switch).
    pub(crate) fn unterminated(self, octets: &[u8]) -> Option<usize> {
        // The start of the current non-ASCII stretch.
        let mut left: Option<usize> = None;
        match self.0.code_page {
            // ISO-2022-JP (RFC 1468): G0 designations, only ESC ( B is
            // ASCII; code page 50222 also shifts out with SO.
            50220..=50222 => {
                let mut g0_ascii = true;
                let mut shifted = false;
                let mut i = 0;
                while i < octets.len() {
                    let was_ascii = g0_ascii && !shifted;
                    match octets[i] {
                        0x1B => g0_ascii = octets.get(i + 1..i + 3) == Some(b"(B"),
                        0x0E => shifted = true,
                        0x0F => shifted = false,
                        _ => {}
                    }
                    if g0_ascii && !shifted {
                        left = None;
                    } else if was_ascii {
                        left = Some(i);
                    }
                    i += if octets[i] == 0x1B { 3 } else { 1 };
                }
            }
            // ISO-2022-KR (RFC 1557): SO / SI.
            50225 => {
                for (i, &b) in octets.iter().enumerate() {
                    match b {
                        0x0E if left.is_none() => left = Some(i),
                        0x0F => left = None,
                        _ => {}
                    }
                }
            }
            // HZ (RFC 1843): "~{" ... "~}"; "~~" is a tilde, "~\n" a line
            // continuation. GB 2312 text comes in pairs.
            52936 => {
                let mut i = 0;
                while i < octets.len() {
                    if octets[i] == b'~' {
                        match octets.get(i + 1) {
                            Some(b'{') if left.is_none() => left = Some(i),
                            Some(b'}') => left = None,
                            _ => {}
                        }
                        i += 2;
                    } else {
                        i += if left.is_none() { 1 } else { 2 };
                    }
                }
            }
            // UTF-7 (RFC 2152): "+" starts a shifted (base64) run unless it
            // is "+-"; "-" ends it, so does any other non-base64 character.
            65000 => {
                let mut i = 0;
                while i < octets.len() {
                    let b = octets[i];
                    if left.is_some() {
                        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
                            left = None;
                        }
                    } else if b == b'+' {
                        if octets.get(i + 1) == Some(&b'-') {
                            i += 1;
                        } else {
                            left = Some(i);
                        }
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        left
    }
}

impl fmt::Debug for Charset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Charset({} = code page {})",
            self.0.name, self.0.code_page
        )
    }
}

impl fmt::Display for Charset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.name)
    }
}

/// This crate's error for a code page error.
fn map_error(e: utilify_codepages::Error) -> CharsetError {
    match e {
        utilify_codepages::Error::Undecodable {
            position, length, ..
        } => CharsetError::Undecodable { position, length },
        utilify_codepages::Error::Unencodable {
            position,
            character,
            ..
        } => CharsetError::Unencodable {
            position,
            character,
        },
        _ => CharsetError::UnknownCharset,
    }
}

impl core::str::FromStr for Charset {
    type Err = CharsetError;

    /// [`Charset::from_name`].
    fn from_str(s: &str) -> Result<Self, CharsetError> {
        Charset::from_name(s).ok_or(CharsetError::UnknownCharset)
    }
}

impl CharsetEncoder for Charset {
    /// [`Charset::mime_name`].
    fn name(&self) -> &str {
        self.mime_name()
    }

    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        out.extend_from_slice(&Charset::encode(*self, text)?);
        Ok(())
    }

    fn is_stateless(&self) -> bool {
        !self.is_stateful() && !matches!(self.0.kind, Kind::Utf16Bom | Kind::Utf32Bom)
    }
}

/// The [`CharsetDecoder`] for every IANA-registered charset with a code
/// page in `utilify-codepages` ([`Charset`]): strict decoding uses
/// [`Charset::decode`]'s rules (reporting an unterminated shift as
/// [`CharsetError::NotEndingInAscii`]), lenient decoding
/// [`Charset::decode_lenient`].
///
/// ```
/// use utilify_rfc2047::{CodePages, DecodeOptions, Decoder};
///
/// let decoder = Decoder::new(CodePages, DecodeOptions::STRICT);
/// assert_eq!(decoder.decode("=?KOI8-R?B?8NLJ18XU?=")?, "Привет");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CodePages;

impl CharsetDecoder for CodePages {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        let charset = Charset::from_name(name).ok_or(CharsetError::UnknownCharset)?;
        let text = match strictness {
            Strictness::Strict => {
                let text = charset.decode_strict_unchecked(octets)?;
                // RFC 2047 §3: "ASCII mode is again selected at the end of
                // the 'encoded-word'".
                if let Some(position) = charset.unterminated(octets) {
                    return Err(CharsetError::NotEndingInAscii { position });
                }
                text
            }
            Strictness::Lenient => charset.decode_lenient(octets)?,
        };
        out.push_str(&text);
        Ok(())
    }

    /// Not for code-switching charsets (ISO-2022, HZ, UTF-7: each word
    /// starts and ends in ASCII, RFC 2047 §3) nor for "UTF-16" / "UTF-32"
    /// (a byte order mark is read at the start of each word).
    fn can_join(&self, name: &str) -> bool {
        Charset::from_name(name).is_some_and(|c| {
            !c.is_stateful() && !matches!(c.0.kind, Kind::Utf16Bom | Kind::Utf32Bom)
        })
    }
}
