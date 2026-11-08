//! The code page registry and the `CodePage` handle.

use core::fmt;
use core::str::FromStr;

use crate::Error;
use crate::table::Cache;

/// Group of related code pages; each family is a cargo feature (except
/// [`Family::Unicode`], which is always available).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Family {
    /// UTF-8, UTF-7, UTF-16LE/BE, UTF-32LE/BE and US-ASCII.
    Unicode,
    /// Windows ANSI code pages (feature `windows`).
    Windows,
    /// OEM / DOS code pages (feature `oem`).
    Oem,
    /// ISO/IEC 8859 (feature `iso8859`).
    Iso8859,
    /// EBCDIC (feature `ebcdic`).
    Ebcdic,
    /// Single-byte Mac OS code pages (feature `mac`).
    Mac,
    /// Chinese, Japanese and Korean, including the Mac CJK pages (feature `cjk`).
    Cjk,
    /// ISCII (feature `iscii`).
    Iscii,
    /// Everything else (feature `misc`).
    Misc,
}

// Some variants are unused when cargo features are disabled.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JpVariant {
    Cp50220,
    Cp50221,
    Cp50222,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Table,
    Utf8,
    Utf7,
    Utf16 {
        big_endian: bool,
    },
    Utf32 {
        big_endian: bool,
    },
    Ascii,
    Iso2022Jp(JpVariant),
    Iso2022Kr,
    Iso2022Cn,
    Hz,
    Gb18030,
    /// Index of the script in ATR order (0 = Devanagari, 57002).
    Iscii(u8),
}

#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub(crate) struct PageDef {
    pub(crate) number: u16,
    pub(crate) name: &'static str,
    pub(crate) family: Family,
    pub(crate) kind: Kind,
    pub(crate) spec: Option<&'static [u8]>,
    pub(crate) base: Option<u16>,
    pub(crate) cache: &'static Cache,
    /// Windows name (if any) first, then IANA names and aliases.
    pub(crate) names: &'static [&'static str],
}

/// A code page compiled into this build.
///
/// ```
/// use utilify_codepages::{CodePage, Family, Options};
///
/// let utf7 = CodePage::new(65000).expect("always compiled in");
/// assert_eq!(utf7.family(), Family::Unicode);
/// assert_eq!(utf7.decode(b"Hi Mom -+Jjo--!", &Options::STRICT)?, "Hi Mom -☺-!");
/// # #[cfg(feature = "windows")] {
/// let cp: CodePage = "windows-1252".parse()?;
/// assert_eq!(cp.number(), 1252);
/// assert_eq!(cp.name(), "Windows-1252 Latin");
/// assert_eq!(&*cp.encode("café €5", &Options::STRICT)?, b"caf\xe9 \x805");
/// assert_eq!(cp.decode(b"caf\xe9", &Options::STRICT)?, "café");
/// # }
/// # Ok::<(), utilify_codepages::Error>(())
/// ```
#[derive(Clone, Copy)]
pub struct CodePage(pub(crate) &'static PageDef);

impl CodePage {
    /// Looks up a code page by its Windows code page number (e.g. 1252,
    /// 932, 20127, 65001). Returns `None` for unknown numbers and for pages
    /// whose cargo feature is disabled.
    #[must_use]
    pub fn new(number: u32) -> Option<CodePage> {
        let n = u16::try_from(number).ok()?;
        crate::generated::PAGES
            .binary_search_by_key(&n, |p| p.number)
            .ok()
            .map(|i| CodePage(&crate::generated::PAGES[i]))
    }

    /// Looks up a code page by name, ASCII case-insensitively, ignoring
    /// surrounding ASCII whitespace:
    ///
    /// * the page's Windows name (Microsoft "Code Page Identifiers", .NET
    ///   name column: `windows-1252`, `IBM437`, `shift_jis`, `x-mac-ce`,
    ///   `x-iscii-de`, ...);
    /// * the names and aliases of the IANA Character Sets registry entries
    ///   that denote the page (`ISO-8859-1`, `latin1`, `cp037`, `csIBM500`,
    ///   `KOI8-R`, ...); where a Windows name and an IANA alias collide, the
    ///   Windows name wins (`csISO2022JP` is 50221);
    /// * `cpN`, `windows-N` and `x-cpN` for any page number `N`, and `ibmN`
    ///   / `ibm-N` for OEM and EBCDIC pages and the IBM pages 895 and 1133.
    ///
    /// A name always means the page itself: `iso-8859-1` is 28591 (ISO
    /// 8859-1), not windows-1252 as in web browsers. For the WHATWG
    /// Encoding Standard's labels and behaviour, use the `encoding_rs`
    /// crate.
    ///
    /// ```
    /// use utilify_codepages::CodePage;
    ///
    /// assert_eq!(CodePage::from_name("UTF-8").map(|c| c.number()), Some(65001));
    /// # #[cfg(all(feature = "iso8859", feature = "oem", feature = "ebcdic"))] {
    /// assert_eq!(CodePage::from_name(" Latin1 ").map(|c| c.number()), Some(28591));
    /// assert_eq!(CodePage::from_name("cp850").map(|c| c.number()), Some(850));
    /// assert_eq!(CodePage::from_name("IBM273").map(|c| c.number()), Some(20273));
    /// # }
    /// assert!(CodePage::from_name("no-such-charset").is_none());
    /// ```
    #[must_use]
    pub fn from_name(name: &str) -> Option<CodePage> {
        let name = name.trim_matches(|c: char| c.is_ascii_whitespace());
        if name.is_empty() || name.len() > 64 {
            return None;
        }
        let mut buf = [0u8; 64];
        let key = &mut buf[..name.len()];
        key.copy_from_slice(name.as_bytes());
        key.make_ascii_lowercase();
        let key: &[u8] = key;
        let names = crate::generated::NAMES;
        if let Ok(i) = names.binary_search_by(|(n, _)| n.as_bytes().cmp(key)) {
            return CodePage::new(u32::from(names[i].1));
        }
        let number = |rest: &[u8]| -> Option<u32> {
            if rest.is_empty() || rest.len() > 5 || !rest.iter().all(u8::is_ascii_digit) {
                return None;
            }
            core::str::from_utf8(rest).ok()?.parse().ok()
        };
        for prefix in [&b"windows-"[..], b"x-cp", b"cp"] {
            if let Some(rest) = key.strip_prefix(prefix) {
                return number(rest).and_then(CodePage::new);
            }
        }
        let rest = key
            .strip_prefix(b"ibm-")
            .or_else(|| key.strip_prefix(b"ibm"))?;
        // OEM and EBCDIC pages, and the IBM CCSIDs of the misc family.
        number(rest).and_then(CodePage::new).filter(|c| {
            matches!(c.family(), Family::Oem | Family::Ebcdic) || matches!(c.number(), 895 | 1133)
        })
    }

    /// All code pages compiled into this build, in number order.
    pub fn all() -> impl ExactSizeIterator<Item = CodePage> + Clone {
        crate::generated::PAGES.iter().map(CodePage)
    }

    /// The code page number.
    #[must_use]
    pub fn number(self) -> u16 {
        self.0.number
    }

    /// Display name (Microsoft's description of the code page).
    #[must_use]
    pub fn name(self) -> &'static str {
        self.0.name
    }

    /// The page's Windows (.NET) name, or else its IANA preferred name, if
    /// it has either (`windows-1252`, `IBM437`, `ISO-8859-10`, ...).
    #[must_use]
    pub fn preferred_name(self) -> Option<&'static str> {
        self.0.names.first().copied()
    }

    /// Every name [`CodePage::from_name`] knows for this page (besides the
    /// `cpN` forms), the preferred one first.
    #[must_use]
    pub fn aliases(self) -> &'static [&'static str] {
        self.0.names
    }

    /// The family (cargo feature) the page belongs to.
    #[must_use]
    pub fn family(self) -> Family {
        self.0.family
    }

    /// Whether the encoding is stateful: a byte's meaning depends on escape,
    /// shift or script-switch sequences before it (ISO-2022, HZ, UTF-7,
    /// ISCII).
    #[must_use]
    pub fn is_stateful(self) -> bool {
        matches!(
            self.0.kind,
            Kind::Utf7
                | Kind::Iso2022Jp(_)
                | Kind::Iso2022Kr
                | Kind::Iso2022Cn
                | Kind::Hz
                | Kind::Iscii(_)
        )
    }
}

#[cfg(feature = "alloc")]
impl CodePage {
    /// Decodes `bytes` with this page's published mapping.
    ///
    /// The result borrows `bytes` when they decode to themselves (ASCII on
    /// a page whose ASCII bytes are ASCII, valid UTF-8 on 65001).
    ///
    /// # Errors
    ///
    /// With [`OnError::Fail`](crate::OnError::Fail),
    /// [`Error::Undecodable`] for the first rejected sequence.
    pub fn decode<'a>(
        self,
        bytes: &'a [u8],
        options: &crate::Options,
    ) -> Result<alloc::borrow::Cow<'a, str>, Error> {
        crate::codec::decode(self.0, bytes, options)
    }

    /// Decodes `bytes`, appending the text to `output`.
    ///
    /// # Errors
    ///
    /// As [`CodePage::decode`]. On error `output`'s length and contents
    /// are restored; its capacity may have grown, but only for output
    /// validated before the error (bounded by the input processed up to
    /// it).
    pub fn decode_into(
        self,
        bytes: &[u8],
        output: &mut alloc::string::String,
        options: &crate::Options,
    ) -> Result<(), Error> {
        crate::codec::decode_into(self.0, bytes, output, options)
    }

    /// Encodes `text` with this page's published mapping.
    ///
    /// The result borrows `text` when it encodes to its own bytes (65001,
    /// or ASCII text on a page that writes ASCII as is).
    ///
    /// # Errors
    ///
    /// With [`OnError::Fail`](crate::OnError::Fail),
    /// [`Error::Unencodable`] for the first character without a mapping;
    /// [`Error::UnencodableReplacement`] when the replacement cannot be
    /// encoded either.
    pub fn encode<'a>(
        self,
        text: &'a str,
        options: &crate::Options,
    ) -> Result<alloc::borrow::Cow<'a, [u8]>, Error> {
        crate::codec::encode(self.0, text, options)
    }

    /// Encodes `text`, appending the bytes to `output`.
    ///
    /// # Errors
    ///
    /// As [`CodePage::encode`]. On error `output`'s length and contents
    /// are restored; its capacity may have grown, but only for output
    /// validated before the error (bounded by the input processed up to
    /// it).
    pub fn encode_into(
        self,
        text: &str,
        output: &mut alloc::vec::Vec<u8>,
        options: &crate::Options,
    ) -> Result<(), Error> {
        crate::codec::encode_into(self.0, text, output, options)
    }

    /// An incremental decoder for this page.
    #[must_use]
    pub fn decoder(self, options: crate::Options) -> crate::Decoder {
        crate::Decoder::new(self.0, options)
    }

    /// An incremental encoder for this page.
    #[must_use]
    pub fn encoder(self, options: crate::Options) -> crate::Encoder {
        crate::Encoder::new(self.0, options)
    }
}

impl PartialEq for CodePage {
    fn eq(&self, other: &Self) -> bool {
        self.0.number == other.0.number
    }
}

impl Eq for CodePage {}

impl PartialOrd for CodePage {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CodePage {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.0.number.cmp(&other.0.number)
    }
}

impl core::hash::Hash for CodePage {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.0.number.hash(state);
    }
}

impl fmt::Debug for CodePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CodePage({} {:?})", self.0.number, self.0.name)
    }
}

impl fmt::Display for CodePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.0.name, self.0.number)
    }
}

impl FromStr for CodePage {
    type Err = Error;

    /// A code page number (`"1252"`) or a name ([`CodePage::from_name`]).
    fn from_str(s: &str) -> Result<Self, Error> {
        let t = s.trim_matches(|c: char| c.is_ascii_whitespace());
        if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
            let n: u32 = t.parse().map_err(|_| Error::UnknownName)?;
            return CodePage::new(n).ok_or(Error::UnknownCodePage(n));
        }
        CodePage::from_name(t).ok_or(Error::UnknownName)
    }
}

impl TryFrom<u32> for CodePage {
    type Error = Error;

    fn try_from(n: u32) -> Result<Self, Error> {
        CodePage::new(n).ok_or(Error::UnknownCodePage(n))
    }
}

impl From<CodePage> for u16 {
    fn from(c: CodePage) -> u16 {
        c.number()
    }
}

#[cfg(feature = "alloc")]
pub(crate) fn find(number: u16) -> Option<&'static PageDef> {
    CodePage::new(u32::from(number)).map(|c| c.0)
}
