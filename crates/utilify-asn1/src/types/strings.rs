//! Restricted character string types (X.680 clause 41, X.690 8.23).

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::error::{Error, ErrorKind, Result};
use crate::tag::universal;

/// The restricted character string types (X.680 41) and ObjectDescriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum StringType {
    /// UTF8String: UTF-8 without escape sequences, so no U+001B (8.23.10).
    Utf8,
    /// NumericString: digits and space.
    Numeric,
    /// PrintableString: `A-Z a-z 0-9 '()+,-./:=?` and space.
    Printable,
    /// TeletexString (T61String). Decoded as ISO 8859-1, not validated (see
    /// [`StringType::checks_contents`]).
    Teletex,
    /// VideotexString. Decoded as ISO 8859-1, not validated (see
    /// [`StringType::checks_contents`]).
    Videotex,
    /// IA5String: 7-bit, without ESC (explicit escape sequences are not
    /// allowed, 8.23.5.3 Table 3).
    Ia5,
    /// GraphicString. Decoded as ISO 8859-1, not validated (see
    /// [`StringType::checks_contents`]).
    Graphic,
    /// VisibleString (ISO646String): 0x20 to 0x7E.
    Visible,
    /// GeneralString. Decoded as ISO 8859-1, not validated (see
    /// [`StringType::checks_contents`]).
    General,
    /// UniversalString: UCS-4 big-endian (8.23.7), without ESC, SO, SI,
    /// SS2 or SS3 (8.23.9).
    Universal,
    /// BMPString: UCS-2 big-endian (8.23.8), without ESC, SO, SI, SS2 or
    /// SS3 (8.23.9).
    Bmp,
    /// ObjectDescriptor: GraphicString contents (not validated).
    ObjectDescriptor,
}

impl StringType {
    /// Every string type, in tag-number order.
    pub const ALL: [StringType; 12] = [
        StringType::ObjectDescriptor,
        StringType::Utf8,
        StringType::Numeric,
        StringType::Printable,
        StringType::Teletex,
        StringType::Videotex,
        StringType::Ia5,
        StringType::Graphic,
        StringType::Visible,
        StringType::General,
        StringType::Universal,
        StringType::Bmp,
    ];

    /// The string type for a universal tag number.
    #[must_use]
    pub fn from_tag_number(n: u64) -> Option<StringType> {
        use universal::*;
        Some(match n {
            UTF8_STRING => StringType::Utf8,
            NUMERIC_STRING => StringType::Numeric,
            PRINTABLE_STRING => StringType::Printable,
            TELETEX_STRING => StringType::Teletex,
            VIDEOTEX_STRING => StringType::Videotex,
            IA5_STRING => StringType::Ia5,
            GRAPHIC_STRING => StringType::Graphic,
            VISIBLE_STRING => StringType::Visible,
            GENERAL_STRING => StringType::General,
            UNIVERSAL_STRING => StringType::Universal,
            BMP_STRING => StringType::Bmp,
            OBJECT_DESCRIPTOR => StringType::ObjectDescriptor,
            _ => return None,
        })
    }

    /// The universal tag number of the type.
    #[must_use]
    pub const fn tag_number(self) -> u64 {
        use universal::*;
        match self {
            StringType::Utf8 => UTF8_STRING,
            StringType::Numeric => NUMERIC_STRING,
            StringType::Printable => PRINTABLE_STRING,
            StringType::Teletex => TELETEX_STRING,
            StringType::Videotex => VIDEOTEX_STRING,
            StringType::Ia5 => IA5_STRING,
            StringType::Graphic => GRAPHIC_STRING,
            StringType::Visible => VISIBLE_STRING,
            StringType::General => GENERAL_STRING,
            StringType::Universal => UNIVERSAL_STRING,
            StringType::Bmp => BMP_STRING,
            StringType::ObjectDescriptor => OBJECT_DESCRIPTOR,
        }
    }

    /// `true` if [`StringType::decode`] (and so the canonical rules) checks
    /// the contents against the type's character set.
    ///
    /// `false` for TeletexString, VideotexString, GraphicString,
    /// GeneralString and ObjectDescriptor: their contents are ISO/IEC 2022
    /// byte streams with escape sequences that designate and invoke
    /// registered character sets (X.690 8.23.5), and X.690 11.4 restricts
    /// those escape sequences in CER and DER. This crate does not interpret
    /// ISO 2022, so it neither validates such contents nor checks their
    /// canonical form: [`StringType::decode`] accepts any octets and shows
    /// them as ISO 8859-1, [`Rules::Ber`] accepts them, and CER and DER
    /// reject non-empty values of these types unless
    /// [`DecodeOptions::allow_unvalidated_strings`] is set.
    ///
    /// [`Rules::Ber`]: crate::Rules::Ber
    /// [`DecodeOptions::allow_unvalidated_strings`]: crate::DecodeOptions#structfield.allow_unvalidated_strings
    #[must_use]
    pub const fn checks_contents(self) -> bool {
        !matches!(
            self,
            StringType::Teletex
                | StringType::Videotex
                | StringType::Graphic
                | StringType::General
                | StringType::ObjectDescriptor
        )
    }

    /// `true` if `bytes` are valid contents for the type (always `true`
    /// when [`StringType::checks_contents`] is `false`).
    #[must_use]
    pub fn is_valid(self, bytes: &[u8]) -> bool {
        match self {
            StringType::Utf8 => core::str::from_utf8(bytes)
                .ok()
                .is_some_and(|s| conforms_10646(s.chars(), false)),
            StringType::Numeric => bytes.iter().all(|&b| is_numeric_char(b)),
            StringType::Printable => bytes.iter().all(|&b| is_printable_char(b)),
            StringType::Ia5 => bytes.iter().all(|&b| is_ia5_char(b)),
            StringType::Visible => bytes.iter().all(|&b| is_visible_char(b)),
            StringType::Teletex
            | StringType::Videotex
            | StringType::Graphic
            | StringType::General
            | StringType::ObjectDescriptor => true,
            StringType::Bmp => {
                bytes.len() % 2 == 0
                    && bmp_chars(bytes).all(|c| c.is_some())
                    && conforms_10646(bmp_chars(bytes).flatten(), true)
            }
            StringType::Universal => {
                bytes.len() % 4 == 0
                    && ucs4_chars(bytes).all(|c| c.is_some())
                    && conforms_10646(ucs4_chars(bytes).flatten(), true)
            }
        }
    }

    /// Decode contents octets. `None` if they are not valid for the type.
    /// Types for which [`StringType::checks_contents`] is `false` accept
    /// any octets and decode them as ISO 8859-1. UTF8String and the ASCII
    /// types borrow `bytes`.
    #[must_use]
    pub fn decode(self, bytes: &[u8]) -> Option<Cow<'_, str>> {
        if !self.is_valid(bytes) {
            return None;
        }
        Some(match self {
            StringType::Utf8
            | StringType::Numeric
            | StringType::Printable
            | StringType::Ia5
            | StringType::Visible => Cow::Borrowed(core::str::from_utf8(bytes).ok()?),
            StringType::Teletex
            | StringType::Videotex
            | StringType::Graphic
            | StringType::General
            | StringType::ObjectDescriptor => {
                Cow::Owned(bytes.iter().map(|&b| char::from(b)).collect())
            }
            StringType::Bmp => Cow::Owned(bmp_chars(bytes).flatten().collect()),
            StringType::Universal => Cow::Owned(ucs4_chars(bytes).flatten().collect()),
        })
    }

    /// Encode text as contents octets of the type, checking the type's
    /// repertoire. The ISO 2022 types (see [`StringType::checks_contents`])
    /// cannot be encoded from text; write their octets with
    /// [`Encoder::string_bytes`](crate::Encoder::string_bytes).
    pub fn encode(self, text: &str) -> Result<Cow<'_, [u8]>> {
        let bad = || {
            Error::new(
                ErrorKind::InvalidInput,
                None,
                "character outside the string type's repertoire (X.680 41)",
            )
        };
        let out = match self {
            StringType::Utf8
            | StringType::Numeric
            | StringType::Printable
            | StringType::Ia5
            | StringType::Visible => Cow::Borrowed(text.as_bytes()),
            // Validate the text before allocating, then grow only with
            // written characters (the first reservation is capped).
            StringType::Bmp => {
                if text.chars().any(|c| u32::from(c) > 0xffff)
                    || !conforms_10646(text.chars(), true)
                {
                    return Err(bad());
                }
                let mut v = Vec::with_capacity(text.len().min(INITIAL_CAPACITY) * 2);
                for c in text.chars() {
                    v.extend_from_slice(&(u32::from(c) as u16).to_be_bytes());
                }
                Cow::Owned(v)
            }
            StringType::Universal => {
                if !conforms_10646(text.chars(), true) {
                    return Err(bad());
                }
                let mut v = Vec::with_capacity(text.len().min(INITIAL_CAPACITY) * 4);
                for c in text.chars() {
                    v.extend_from_slice(&u32::from(c).to_be_bytes());
                }
                Cow::Owned(v)
            }
            _ => {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    None,
                    "ISO 2022 string types are not encoded from text (8.23.5); use their octets",
                ));
            }
        };
        if !self.is_valid(&out) {
            return Err(bad());
        }
        Ok(out)
    }
}

impl StringType {
    /// For BMPString and UniversalString, the width of one character in
    /// octets (2 or 4); `None` for the types whose text is its own octets.
    pub(crate) fn transcoded_width(self) -> Option<usize> {
        match self {
            StringType::Bmp => Some(2),
            StringType::Universal => Some(4),
            _ => None,
        }
    }

    /// `true` if `text` can be encoded as BMPString / UniversalString
    /// (repertoire and the 10646 code-extension rules), without allocating.
    pub(crate) fn text_is_valid(self, text: &str) -> bool {
        match self {
            StringType::Bmp => {
                text.chars().all(|c| u32::from(c) <= 0xffff) && conforms_10646(text.chars(), true)
            }
            StringType::Universal => conforms_10646(text.chars(), true),
            _ => false,
        }
    }
}

/// BMPString / UniversalString octets of `text`, `chars` characters at a
/// time (bounded chunks for streaming).
pub(crate) struct TextChunks<'a> {
    rest: &'a str,
    width: usize,
    chars: usize,
}

impl<'a> TextChunks<'a> {
    pub(crate) fn new(text: &'a str, width: usize, chars: usize) -> TextChunks<'a> {
        TextChunks {
            rest: text,
            width,
            chars,
        }
    }
}

impl Iterator for TextChunks<'_> {
    type Item = Vec<u8>;
    fn next(&mut self) -> Option<Vec<u8>> {
        if self.rest.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(self.chars * self.width);
        let mut it = self.rest.char_indices();
        let mut end = self.rest.len();
        for (n, (i, c)) in it.by_ref().enumerate() {
            if n == self.chars {
                end = i;
                break;
            }
            let v = u32::from(c);
            if self.width == 1 {
                out.push(v as u8);
            } else if self.width == 2 {
                out.extend_from_slice(&(v as u16).to_be_bytes());
            } else {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        self.rest = &self.rest[end..];
        Some(out)
    }
}

impl fmt::Display for StringType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(crate::tag::Tag::universal_name(self.tag_number()).unwrap_or("string"))
    }
}

/// First reservation (in characters) when encoding BMP / Universal text.
const INITIAL_CAPACITY: usize = 16 * 1024;

fn bmp_chars(bytes: &[u8]) -> impl Iterator<Item = Option<char>> + '_ {
    // UCS-2: every unit is a character; surrogates are not.
    bytes
        .chunks_exact(2)
        .map(|c| char::from_u32(u32::from(u16::from_be_bytes([c[0], c[1]]))))
}

fn ucs4_chars(bytes: &[u8]) -> impl Iterator<Item = Option<char>> + '_ {
    bytes
        .chunks_exact(4)
        .map(|c| char::from_u32(u32::from_be_bytes([c[0], c[1], c[2], c[3]])))
}

/// The control-function restrictions shared by UTF8String, BMPString and
/// UniversalString, applied to the decoded code points.
///
/// ISO/IEC 10646 clause 15 (the conformance X.680 41.7 invokes for
/// UniversalString and, by 41.16, UTF8String; X.690 8.23.9 d for BMPString):
/// "Code extension control functions for the ISO/IEC 2022 code extension
/// techniques (such as designation escape sequence, single shift, and
/// locking shift) shall not be used with this coded character set."
/// X.690 8.23.9 c: "Invoking escape sequence or control sequences of
/// ISO/IEC 2022 shall not be used, such as SHIFT IN (SI), SHIFT OUT (SO)";
/// 8.23.10 (UTF8String): "Announcers and escape sequences shall not be
/// used". So these are rejected:
///
/// - ESC (U+001B), which starts every escape sequence: announcers,
///   designations and identifications (8.23.9 a, b, f; 10646 16.2, 16.4,
///   16.5), LS2, LS3 and LS1R-LS3R, and the 7-bit forms of SS2, SS3 and
///   CSI;
/// - SO and SI (U+000E, U+000F), which are LS1 and LS0;
/// - SS2 and SS3 (U+008E, U+008F).
///
/// With `iucs` (BMPString and UniversalString), also X.690 8.23.9 e:
/// "Control sequences for identifying subsets of graphic characters
/// according to ISO/IEC 10646, 16.3, shall not be used." 10646 16.3 gives
/// their form as IDENTIFY UNIVERSAL CHARACTER SUBSET, "CSI Ps... 02/00
/// 06/13", parameters being digits 03/00-03/09 separated by 03/11. CSI is
/// U+009B here (its 7-bit form ESC 05/11 is already excluded with ESC); the
/// parameter run is matched as any ISO/IEC 6429 parameter bytes
/// (03/00-03/15). Other control sequences, such as `CSI 1 m` (SGR), remain
/// allowed (8.23.9: "The C0 and C1 control functions of ISO/IEC 6429 may be
/// used"). UTF8String has no such exception in 8.23.10, so IUCS is allowed
/// there.
fn conforms_10646(chars: impl Iterator<Item = char>, iucs: bool) -> bool {
    let mut c10646 = Conform::new(iucs);
    chars.into_iter().all(|c| c10646.push(c))
}

/// The ISO/IEC 10646 conformance check of [`conforms_10646`], one
/// character at a time (for incremental validation).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Conform {
    iucs: bool,
    state: IucsState,
}

/// States of the IUCS matcher: after CSI and parameter bytes, and after CSI,
/// parameters and SP.
#[derive(Clone, Copy, Debug, PartialEq)]
enum IucsState {
    Idle,
    Params,
    Space,
}

impl Conform {
    pub(crate) fn new(iucs: bool) -> Conform {
        Conform {
            iucs,
            state: IucsState::Idle,
        }
    }

    /// `false` if `c` breaks the rules.
    pub(crate) fn push(&mut self, c: char) -> bool {
        if matches!(c, '\u{1b}' | '\u{0e}' | '\u{0f}' | '\u{8e}' | '\u{8f}') {
            return false;
        }
        if !self.iucs {
            return true;
        }
        self.state = match (self.state, c) {
            (IucsState::Space, 'm') => return false,
            (IucsState::Params, '\u{30}'..='\u{3f}') => IucsState::Params,
            (IucsState::Params, ' ') => IucsState::Space,
            (_, '\u{9b}') => IucsState::Params,
            _ => IucsState::Idle,
        };
        true
    }
}

/// Byte-at-a-time repertoire checks of the ASCII-based types.
pub(crate) fn ascii_ok(kind: StringType, b: u8) -> bool {
    match kind {
        StringType::Numeric => is_numeric_char(b),
        StringType::Printable => is_printable_char(b),
        StringType::Ia5 => is_ia5_char(b),
        StringType::Visible => is_visible_char(b),
        _ => true,
    }
}

fn is_numeric_char(b: u8) -> bool {
    b.is_ascii_digit() || b == b' '
}

/// X.680 41.4 Table 10: the PrintableString repertoire.
fn is_printable_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b" '()+,-./:=?".contains(&b)
}

/// 8.23.5.3 Table 3: no explicit escape sequences in IA5String.
fn is_ia5_char(b: u8) -> bool {
    b < 0x80 && b != 0x1b
}

fn is_visible_char(b: u8) -> bool {
    (0x20..0x7f).contains(&b)
}

/// An owned or borrowed character string with its type (used by serde and
/// the encoder).
///
/// ```
/// use utilify_asn1::{CharString, StringType};
/// let s = CharString::new(StringType::Printable, "Test")?;
/// assert_eq!(s.as_str(), "Test");
/// assert!(CharString::new(StringType::Printable, "a@b").is_err());
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CharString<'a> {
    kind: StringType,
    text: Cow<'a, str>,
}

impl<'a> CharString<'a> {
    /// `text` as a value of `kind`, checked against the repertoire. The ISO
    /// 2022 types accept only text whose characters are all below U+0100
    /// (it is then encoded as those octets, unvalidated).
    pub fn new(kind: StringType, text: impl Into<Cow<'a, str>>) -> Result<CharString<'a>> {
        let text = text.into();
        if kind.transcoded_width().is_some() {
            // Checked without transcoding.
            if !kind.text_is_valid(&text) {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    None,
                    "character outside the string type's repertoire (X.680 41)",
                ));
            }
        } else if kind.checks_contents() {
            kind.encode(&text)?;
        } else if text.chars().any(|c| u32::from(c) > 0xff) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                None,
                "ISO 2022 string types hold octets; characters above U+00FF cannot be encoded",
            ));
        }
        Ok(CharString { kind, text })
    }

    /// The type.
    #[must_use]
    pub fn kind(&self) -> StringType {
        self.kind
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The contents octets.
    #[must_use]
    pub fn to_contents(&self) -> Cow<'_, [u8]> {
        if self.kind.checks_contents() {
            match self.kind.encode(&self.text) {
                Ok(c) => c,
                Err(_) => Cow::Borrowed(self.text.as_bytes()),
            }
        } else {
            Cow::Owned(self.text.chars().map(|c| c as u32 as u8).collect())
        }
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> CharString<'static> {
        CharString {
            kind: self.kind,
            text: Cow::Owned(self.text.into_owned()),
        }
    }

    /// The text, consuming the value.
    #[must_use]
    pub fn into_string(self) -> String {
        self.text.into_owned()
    }
}

impl fmt::Display for CharString<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl AsRef<str> for CharString<'_> {
    fn as_ref(&self) -> &str {
        &self.text
    }
}
