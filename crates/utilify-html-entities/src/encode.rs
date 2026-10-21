//! Encoding characters as character references.

#[cfg(feature = "alloc")]
use alloc::{borrow::Cow, string::String};
use core::fmt;

use crate::table::{ENCODE, NAMED};

/// Which characters the encoder replaces with references.
///
/// A set of ASCII characters, plus optionally U+00A0 NO-BREAK SPACE, plus
/// optionally every non-ASCII character. Start from a preset and adjust it
/// with the `with_*` / `without_*` methods.
///
/// `&` is in every set: it is the only character that can start a
/// reference, so leaving it unescaped could produce output that does not
/// decode back (or is a parse error). `without_ascii(b'&')` has no effect.
///
/// ```
/// use utilify_html_entities::EscapeSet;
/// let set = EscapeSet::MINIMAL.with_ascii(b'=').without_ascii(b'\'');
/// assert!(set.contains('=') && set.contains('&') && !set.contains('\''));
/// assert!(EscapeSet::NONE.without_ascii(b'&').contains('&'));
/// assert!(EscapeSet::ASCII_ONLY.contains('é'));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EscapeSet {
    ascii: u128,
    nbsp: bool,
    non_ascii: bool,
}

const fn mask(chars: &[u8]) -> u128 {
    let mut m = 0u128;
    let mut i = 0;
    while i < chars.len() {
        m |= 1 << chars[i];
        i += 1;
    }
    m
}

impl EscapeSet {
    /// Nothing but `&`.
    pub const NONE: Self = Self {
        ascii: 0,
        nbsp: false,
        non_ascii: false,
    };
    /// `&`, `<`, `>`, `"` and `'`: enough for text and for quoted attribute
    /// values in either kind of quotes. The default.
    pub const MINIMAL: Self = Self {
        ascii: mask(b"&<>\"'"),
        nbsp: false,
        non_ascii: false,
    };
    /// What the HTML fragment serialization algorithm escapes in text:
    /// `&`, U+00A0, `<` and `>` (section 13.3, "escaping a string").
    pub const SERIALIZE_TEXT: Self = Self {
        ascii: mask(b"&<>"),
        nbsp: true,
        non_ascii: false,
    };
    /// What the HTML fragment serialization algorithm escapes in attribute
    /// values: `&`, U+00A0, `"`, `<` and `>` (section 13.3).
    pub const SERIALIZE_ATTRIBUTE: Self = Self {
        ascii: mask(b"&<>\""),
        nbsp: true,
        non_ascii: false,
    };
    /// Attribute-safe: the characters an unquoted attribute value must not
    /// contain (section 13.1.2.3: ASCII whitespace, `"`, `'`, `=`, `<`, `>`,
    /// `` ` ``) plus `&`. The output is valid in double-quoted, single-quoted
    /// and unquoted attribute values (an unquoted value must still not be
    /// empty).
    pub const UNQUOTED_ATTRIBUTE: Self = Self {
        ascii: mask(b"&<>\"'=`\t\n\x0C\r "),
        nbsp: false,
        non_ascii: false,
    };
    /// [`EscapeSet::MINIMAL`] plus every non-ASCII character, for output that
    /// must be ASCII.
    pub const ASCII_ONLY: Self = Self {
        ascii: mask(b"&<>\"'"),
        nbsp: true,
        non_ascii: true,
    };
    /// Every character.
    pub const ALL: Self = Self {
        ascii: u128::MAX,
        nbsp: true,
        non_ascii: true,
    };

    /// Whether `c` is escaped.
    #[must_use]
    pub const fn contains(&self, c: char) -> bool {
        let u = c as u32;
        if u < 0x80 {
            u == 0x26 || self.ascii >> u & 1 == 1
        } else {
            self.non_ascii || (u == 0xA0 && self.nbsp)
        }
    }

    /// Adds an ASCII character. Bytes above 0x7F are ignored.
    #[must_use]
    pub const fn with_ascii(mut self, c: u8) -> Self {
        if c < 0x80 {
            self.ascii |= 1 << c;
        }
        self
    }

    /// Removes an ASCII character. Bytes above 0x7F are ignored.
    #[must_use]
    pub const fn without_ascii(mut self, c: u8) -> Self {
        if c < 0x80 {
            self.ascii &= !(1 << c);
        }
        self
    }

    /// Adds or removes U+00A0 NO-BREAK SPACE. (With
    /// [`with_non_ascii(true)`](EscapeSet::with_non_ascii) it is escaped
    /// regardless.)
    #[must_use]
    pub const fn with_nbsp(mut self, on: bool) -> Self {
        self.nbsp = on;
        self
    }

    /// Adds or removes all non-ASCII characters.
    #[must_use]
    pub const fn with_non_ascii(mut self, on: bool) -> Self {
        self.non_ascii = on;
        self
    }
}

impl Default for EscapeSet {
    fn default() -> Self {
        Self::MINIMAL
    }
}

/// When an escaped character is written as a named reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Names {
    /// Never: always numeric.
    None,
    /// Only `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;` and `&nbsp;`; numeric
    /// for everything else.
    Basic,
    /// Whenever the character has a name (the one [`name_of`] picks).
    #[default]
    All,
}

/// The numeric form for characters written without a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Numeric {
    /// `&#233;`.
    #[default]
    Decimal,
    /// `&#xe9;`.
    Hex,
}

/// What the encoder does with a character in the escape set that has no
/// valid reference: U+0000, U+000D, controls other than ASCII whitespace,
/// and noncharacters. A numeric reference to one of these is a parse error
/// (13.2.5.84), and none of them has a name, so the encoder never writes
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Unrepresentable {
    /// Write the character itself, unescaped (lossless; the output may then
    /// contain controls even with an ASCII-only or attribute-safe set).
    #[default]
    Literal,
    /// Write a reference to U+FFFD REPLACEMENT CHARACTER instead (lossy, but
    /// keeps the escape set's guarantee).
    Replace,
}

/// Whether a numeric reference to `c` is a parse error (13.2.5.84).
pub(crate) fn unrepresentable(c: char) -> bool {
    let u = u32::from(c);
    u == 0
        || u == 0x0D
        || (u < 0x20 && !matches!(u, 0x09 | 0x0A | 0x0C))
        || (0x7F..=0x9F).contains(&u)
        || crate::decode::is_noncharacter(u)
}

/// Options for the encoders.
///
/// ```
/// use utilify_html_entities::{encode_with, EncodeOptions, Names, Numeric};
/// let o = EncodeOptions::ASCII_ONLY.names(Names::None).numeric(Numeric::Decimal);
/// assert_eq!(encode_with("é&", &o), "&#233;&#38;");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// Which characters to replace.
    pub escape: EscapeSet,
    /// When to use names.
    pub names: Names,
    /// The numeric form when no name is used.
    pub numeric: Numeric,
    /// Upper-case hex digits (`&#xE9;`).
    pub hex_uppercase: bool,
    /// Pad hex numbers with zeros to at least this many digits. Values above
    /// 8 are treated as 8.
    pub hex_min_digits: u8,
    /// Characters in the escape set that have no valid reference.
    pub unrepresentable: Unrepresentable,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl EncodeOptions {
    /// [`EscapeSet::MINIMAL`], named references. The default.
    pub const MINIMAL: Self = Self {
        escape: EscapeSet::MINIMAL,
        names: Names::All,
        numeric: Numeric::Decimal,
        hex_uppercase: false,
        hex_min_digits: 1,
        unrepresentable: Unrepresentable::Literal,
    };
    /// Same as [`EncodeOptions::MINIMAL`].
    pub const DEFAULT: Self = Self::MINIMAL;
    /// Exactly the HTML fragment serializer's text escaping (13.3).
    pub const SERIALIZE_TEXT: Self = Self::MINIMAL.escape(EscapeSet::SERIALIZE_TEXT);
    /// Exactly the HTML fragment serializer's attribute value escaping (13.3).
    pub const SERIALIZE_ATTRIBUTE: Self = Self::MINIMAL.escape(EscapeSet::SERIALIZE_ATTRIBUTE);
    /// Attribute-safe: [`EscapeSet::UNQUOTED_ATTRIBUTE`] with basic names and
    /// decimal references (`&#9;`, `&#32;`, `&#61;`, `&#96;`). CR has no
    /// valid reference and is replaced ([`Unrepresentable::Replace`]).
    pub const UNQUOTED_ATTRIBUTE: Self = Self::MINIMAL
        .escape(EscapeSet::UNQUOTED_ATTRIBUTE)
        .names(Names::Basic)
        .unrepresentable(Unrepresentable::Replace);
    /// ASCII-only output: [`EscapeSet::ASCII_ONLY`], basic names, hex for
    /// everything else (`caf&#xe9;`). C1 controls and non-ASCII
    /// noncharacters are replaced ([`Unrepresentable::Replace`]).
    pub const ASCII_ONLY: Self = Self::MINIMAL
        .escape(EscapeSet::ASCII_ONLY)
        .names(Names::Basic)
        .numeric(Numeric::Hex)
        .unrepresentable(Unrepresentable::Replace);
    /// Named-preferred ASCII-only output: [`EscapeSet::ASCII_ONLY`], a name
    /// wherever one exists, decimal otherwise (`caf&eacute; &#128512;`).
    /// Unrepresentable characters are replaced as in
    /// [`ASCII_ONLY`](EncodeOptions::ASCII_ONLY).
    pub const NAMED: Self = Self::MINIMAL
        .escape(EscapeSet::ASCII_ONLY)
        .unrepresentable(Unrepresentable::Replace);

    /// Same as [`EncodeOptions::DEFAULT`].
    #[must_use]
    pub const fn new() -> Self {
        Self::DEFAULT
    }

    /// Sets which characters to escape.
    #[must_use]
    pub const fn escape(mut self, escape: EscapeSet) -> Self {
        self.escape = escape;
        self
    }

    /// Sets when names are used.
    #[must_use]
    pub const fn names(mut self, names: Names) -> Self {
        self.names = names;
        self
    }

    /// Sets the numeric form.
    #[must_use]
    pub const fn numeric(mut self, numeric: Numeric) -> Self {
        self.numeric = numeric;
        self
    }

    /// Upper- or lower-case hex digits.
    #[must_use]
    pub const fn hex_uppercase(mut self, upper: bool) -> Self {
        self.hex_uppercase = upper;
        self
    }

    /// Minimum number of hex digits (at most 8).
    #[must_use]
    pub const fn hex_min_digits(mut self, digits: u8) -> Self {
        self.hex_min_digits = digits;
        self
    }

    /// Sets what happens to characters without a valid reference.
    #[must_use]
    pub const fn unrepresentable(mut self, u: Unrepresentable) -> Self {
        self.unrepresentable = u;
        self
    }
}

/// Escapes `&<>"'` with named references. Same as
/// `encode_with(input, &EncodeOptions::DEFAULT)`. Borrows `input` when there
/// is nothing to escape.
///
/// ```
/// assert_eq!(utilify_html_entities::encode("<a href=\"x\">Tom & Jerry's</a>"),
///            "&lt;a href=&quot;x&quot;&gt;Tom &amp; Jerry&apos;s&lt;/a&gt;");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode(input: &str) -> Cow<'_, str> {
    encode_with(input, &EncodeOptions::DEFAULT)
}

/// Replaces the characters selected by `options.escape` with references.
/// Borrows `input` when there is nothing to escape.
///
/// Every reference written is complete (ends with `;`) and valid, so the
/// result always decodes without parse errors under [`decode`](crate::decode),
/// and back to `input` unless a character without a valid reference (see
/// [`Unrepresentable`]) was replaced.
///
/// ```
/// use utilify_html_entities::{encode_with, EncodeOptions, Numeric};
/// let o = EncodeOptions::NAMED;
/// assert_eq!(encode_with("café ☃ 😀", &o), "caf&eacute; &#9731; &#128512;");
/// let o = EncodeOptions::ASCII_ONLY.hex_uppercase(true);
/// assert_eq!(encode_with("café", &o), "caf&#xE9;");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode_with<'a>(input: &'a str, options: &EncodeOptions) -> Cow<'a, str> {
    let Some(first) = input.find(|c| {
        options.escape.contains(c)
            && !(unrepresentable(c) && options.unrepresentable == Unrepresentable::Literal)
    }) else {
        return Cow::Borrowed(input);
    };
    let mut out = String::with_capacity((input.len() + input.len() / 4 + 8).min(64 * 1024));
    out.push_str(&input[..first]);
    // Writing to a String cannot fail.
    let _ = encode_to(&input[first..], &mut out, options);
    Cow::Owned(out)
}

/// Encodes `input` and appends the result to `out`.
///
/// ```
/// let mut s = String::from("<p>");
/// utilify_html_entities::encode_into("1 < 2", &mut s, &Default::default());
/// assert_eq!(s, "<p>1 &lt; 2");
/// ```
#[cfg(feature = "alloc")]
pub fn encode_into(input: &str, out: &mut String, options: &EncodeOptions) {
    // Writing to a String cannot fail.
    let _ = encode_to(input, out, options);
}

/// Encodes `input` into a [`fmt::Write`]. Needs no allocator. Successive
/// calls on consecutive pieces of a text give the same output as one call on
/// the whole.
///
/// ```
/// let mut s = String::new();
/// utilify_html_entities::encode_to("a&b", &mut s, &Default::default()).unwrap();
/// assert_eq!(s, "a&amp;b");
/// ```
pub fn encode_to<W: fmt::Write + ?Sized>(
    input: &str,
    out: &mut W,
    options: &EncodeOptions,
) -> fmt::Result {
    let mut copied = 0;
    for (i, c) in input.char_indices() {
        if !options.escape.contains(c) {
            continue;
        }
        let written = if unrepresentable(c) {
            match options.unrepresentable {
                // Left in place: copied with the text around it.
                Unrepresentable::Literal => continue,
                Unrepresentable::Replace => '\u{FFFD}',
            }
        } else {
            c
        };
        out.write_str(&input[copied..i])?;
        copied = i + c.len_utf8();
        write_reference(written, out, options)?;
    }
    out.write_str(&input[copied..])
}

fn write_reference<W: fmt::Write + ?Sized>(
    c: char,
    out: &mut W,
    options: &EncodeOptions,
) -> fmt::Result {
    let name = match options.names {
        Names::None => None,
        Names::Basic if !matches!(c, '&' | '<' | '>' | '"' | '\'' | '\u{A0}') => None,
        Names::Basic | Names::All => name_of(c),
    };
    if let Some(name) = name {
        out.write_char('&')?;
        return out.write_str(name);
    }
    let cp = u32::from(c);
    let w = usize::from(options.hex_min_digits.min(8));
    match (options.numeric, options.hex_uppercase) {
        (Numeric::Decimal, _) => write!(out, "&#{cp};"),
        (Numeric::Hex, false) => write!(out, "&#x{cp:0w$x};"),
        (Numeric::Hex, true) => write!(out, "&#x{cp:0w$X};"),
    }
}

/// `input` encoded with `options`, as a [`Display`](fmt::Display) value: for
/// `write!` and `format!` without an intermediate `String`. Needs no
/// allocator.
///
/// ```
/// use utilify_html_entities::{encode_display, EncodeOptions};
/// let title = "Q&A <draft>";
/// let html = format!("<h1>{}</h1>", encode_display(title, &EncodeOptions::SERIALIZE_TEXT));
/// assert_eq!(html, "<h1>Q&amp;A &lt;draft&gt;</h1>");
/// ```
#[must_use]
pub fn encode_display<'a>(input: &'a str, options: &EncodeOptions) -> Encoded<'a> {
    Encoded {
        input,
        options: *options,
    }
}

/// The value returned by [`encode_display`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Encoded<'a> {
    input: &'a str,
    options: EncodeOptions,
}

impl fmt::Display for Encoded<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        encode_to(self.input, f, &self.options)
    }
}

/// The preferred name of `c` (with its `;`), if it has one.
///
/// The spec doesn't rank the names of a character (`&amp;` / `&AMP;`,
/// `&nbsp;` / `&NonBreakingSpace;`). This picks HTML 4.01 names first, then
/// the shortest, then names without capitals, then byte order. Only
/// single-character names that end in `;` are considered.
///
/// ```
/// assert_eq!(utilify_html_entities::name_of('\u{A0}'), Some("nbsp;"));
/// assert_eq!(utilify_html_entities::name_of('&'), Some("amp;"));
/// assert_eq!(utilify_html_entities::name_of('x'), None);
/// ```
#[must_use]
pub fn name_of(c: char) -> Option<&'static str> {
    let cp = u32::from(c);
    ENCODE
        .binary_search_by_key(&cp, |&(k, _)| k)
        .ok()
        .map(|i| NAMED[usize::from(ENCODE[i].1)].0)
}
