//! Conversion options.

/// What to do with characters that cannot be encoded and byte sequences
/// that cannot be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum OnError {
    /// Return an [`Error`](crate::Error).
    #[default]
    Fail,
    /// Decoding: insert U+FFFD REPLACEMENT CHARACTER for each rejected
    /// sequence. Encoding: write the code page's substitution character
    /// (`?` in that code page, as Windows does).
    Replace,
    /// Use this character instead: inserted as is when decoding, encoded
    /// with the code page when encoding.
    ReplaceWith(char),
    /// Encoding: write the character as a decimal numeric character
    /// reference `&#N;` (HTML, XML), encoded with the code page, as HTML
    /// form submission does. Decoding: as [`OnError::Replace`].
    CharRef,
}

/// Byte order mark handling when decoding. Encoders never write a BOM
/// (start the text with U+FEFF to get one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum BomHandling {
    /// A BOM is decoded like any other character (U+FEFF).
    #[default]
    Keep,
    /// A BOM of the decoder's own encoding at the start is removed: UTF-8
    /// (65001) `EF BB BF`, UTF-16LE/BE (1200/1201) `FF FE` / `FE FF`,
    /// UTF-32LE/BE (12000/12001) `FF FE 00 00` / `00 00 FE FF`. Other pages
    /// are unaffected.
    Remove,
    /// A UTF-8, UTF-16LE or UTF-16BE BOM at the start selects that encoding
    /// (code page 65001, 1200 or 1201) whatever the decoder's page, and is
    /// removed, as HTML's "BOM sniffing" does. UTF-32 BOMs are not sniffed
    /// (`FF FE 00 00` reads as a UTF-16LE BOM followed by U+0000).
    Sniff,
}

/// A byte order mark found by a `Decoder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Bom {
    /// `EF BB BF`.
    Utf8,
    /// `FF FE`.
    Utf16Le,
    /// `FE FF`.
    Utf16Be,
    /// `FF FE 00 00`.
    Utf32Le,
    /// `00 00 FE FF`.
    Utf32Be,
}

impl Bom {
    /// The bytes of the mark.
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Bom::Utf8 => &[0xEF, 0xBB, 0xBF],
            Bom::Utf16Le => &[0xFF, 0xFE],
            Bom::Utf16Be => &[0xFE, 0xFF],
            Bom::Utf32Le => &[0xFF, 0xFE, 0x00, 0x00],
            Bom::Utf32Be => &[0x00, 0x00, 0xFE, 0xFF],
        }
    }
}

/// Encoding and decoding options.
///
/// Every page uses its published mapping (see the crate documentation);
/// the options only choose what happens to input the mapping rejects, and
/// how a byte order mark is treated.
///
/// ```
/// use utilify_codepages::{BomHandling, OnError, Options};
///
/// let strict = Options::new();
/// assert_eq!(strict, Options::STRICT);
/// let lossy = Options::new().with_on_error(OnError::Replace);
/// assert_eq!(lossy.on_error, OnError::Replace);
/// let sniff = Options::REPLACE.with_bom(BomHandling::Sniff);
/// assert_eq!(sniff.bom, BomHandling::Sniff);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct Options {
    /// Handling of unencodable / undecodable input.
    pub on_error: OnError,
    /// Byte order mark handling (decoding only).
    pub bom: BomHandling,
    /// Decoding ISO-2022-JP (50220-50222): accept text that ends in a
    /// state other than ASCII. RFC 1468 requires the text to end in ASCII,
    /// so by default a strict decoder ([`OnError::Fail`]) rejects the bytes
    /// from the last switch away from ASCII to the end as one
    /// [`Error::Undecodable`](crate::Error::Undecodable). With a
    /// replacement policy nothing is replaced (every character decoded; the
    /// text only fails to switch back). The encoders always end in ASCII.
    pub accept_unterminated: bool,
}

impl Options {
    /// Strict published mappings; errors on anything unmapped; a BOM is an
    /// ordinary character.
    pub const STRICT: Options = Options {
        on_error: OnError::Fail,
        bom: BomHandling::Keep,
        accept_unterminated: false,
    };
    /// Published mappings; rejected input becomes U+FFFD when decoding and
    /// the page's `?` when encoding ([`OnError::Replace`]).
    pub const REPLACE: Options = Options {
        on_error: OnError::Replace,
        bom: BomHandling::Keep,
        accept_unterminated: false,
    };

    /// Same as [`Options::STRICT`].
    #[must_use]
    pub const fn new() -> Self {
        Self::STRICT
    }

    /// Sets the error handling.
    #[must_use]
    pub const fn with_on_error(mut self, on_error: OnError) -> Self {
        self.on_error = on_error;
        self
    }

    /// Sets the byte order mark handling.
    #[must_use]
    pub const fn with_bom(mut self, bom: BomHandling) -> Self {
        self.bom = bom;
        self
    }

    /// Sets whether ISO-2022-JP text may end outside ASCII (see
    /// [`Options::accept_unterminated`]).
    #[must_use]
    pub const fn with_accept_unterminated(mut self, accept: bool) -> Self {
        self.accept_unterminated = accept;
        self
    }
}
