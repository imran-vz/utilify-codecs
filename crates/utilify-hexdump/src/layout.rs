//! Dump layouts and line rendering.

use alloc::borrow::Cow;
use core::fmt::{self, Write};

/// A string field of a layout: borrowed for the presets (so they are
/// `const`), owned when built at run time.
type Text = Cow<'static, str>;

/// Number base of the offset column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Radix {
    /// Base 16 (`hexdump`, `xxd`, `od -A x`).
    Hex,
    /// Base 10 (`xxd -d`, `od -A d`).
    Decimal,
    /// Base 8 (`od -A o`, the `od` default).
    Octal,
}

impl Radix {
    pub(crate) fn base(self) -> u64 {
        match self {
            Radix::Hex => 16,
            Radix::Decimal => 10,
            Radix::Octal => 8,
        }
    }

    pub(crate) fn digit(self, c: char) -> Option<u64> {
        let d = c.to_digit(16)? as u64;
        (d < self.base()).then_some(d)
    }
}

/// How the offset at the start of each line is written.
///
/// ```
/// use utilify_hexdump::{OffsetFormat, Radix};
/// let xxd_decimal = OffsetFormat::new(Radix::Decimal, 8).with_suffix(":");
/// assert_eq!(xxd_decimal.suffix, ":");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct OffsetFormat {
    /// Number base.
    pub radix: Radix,
    /// Minimum number of digits; shorter offsets are zero-padded, longer ones
    /// are written in full (like `printf("%08x")`). At most
    /// [`Layout::MAX_OFFSET_WIDTH`] (checked when the layout is used).
    pub min_width: usize,
    /// Upper-case hex letters in data-line offsets.
    pub uppercase: bool,
    /// Text written right after the digits, e.g. `":"` for `xxd`.
    pub suffix: Cow<'static, str>,
}

impl OffsetFormat {
    /// A lower-case offset in `radix` of at least `min_width` digits, with
    /// no suffix.
    #[must_use]
    pub const fn new(radix: Radix, min_width: usize) -> Self {
        OffsetFormat {
            radix,
            min_width,
            uppercase: false,
            suffix: Cow::Borrowed(""),
        }
    }

    /// A lower-case hexadecimal offset of at least `min_width` digits.
    #[must_use]
    pub const fn hex(min_width: usize) -> Self {
        OffsetFormat::new(Radix::Hex, min_width)
    }

    /// Sets [`uppercase`](Self::uppercase).
    #[must_use]
    pub const fn with_uppercase(mut self, uppercase: bool) -> Self {
        self.uppercase = uppercase;
        self
    }

    /// Sets [`suffix`](Self::suffix).
    #[must_use]
    pub fn with_suffix(mut self, suffix: impl Into<Cow<'static, str>>) -> Self {
        self.suffix = suffix.into();
        self
    }
}

/// Which bytes the character column shows as themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Charset {
    /// Printable ASCII, `0x20..=0x7e` (`hexdump`'s `%_p` and `xxd` in the C
    /// locale; checked against the macOS tools in every locale).
    Ascii,
    /// Printable ASCII plus the printable ISO 8859-1 (Latin-1) characters
    /// `0xa0..=0xff` except the soft hyphen `0xad` (an invisible format
    /// character), shown as U+00A0..U+00FF; for viewing Latin-1 text.
    Latin1,
}

impl Charset {
    pub(crate) fn show(self, b: u8) -> Option<char> {
        match (self, b) {
            (_, 0x20..=0x7e) => Some(b as char),
            (Charset::Latin1, 0xa0..=0xff) if b != 0xad => Some(char::from(b)),
            _ => None,
        }
    }
}

/// The character column to the right of the hex bytes.
///
/// ```
/// use utilify_hexdump::{CharColumn, Charset};
/// let col = CharColumn::hexdump().with_charset(Charset::Latin1).with_replacement('·');
/// assert_eq!(col.open, "|");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CharColumn {
    /// Text between the (padded) hex area and the column.
    pub separator: Cow<'static, str>,
    /// Text before the characters, e.g. `"|"`.
    pub open: Cow<'static, str>,
    /// Text after the characters, e.g. `"|"`.
    pub close: Cow<'static, str>,
    /// Which bytes are shown as characters.
    pub charset: Charset,
    /// What other bytes are shown as.
    pub replacement: char,
}

impl CharColumn {
    /// A column with the given separator, opening and closing text, printable
    /// ASCII and `.` for other bytes.
    #[must_use]
    pub fn new(
        separator: impl Into<Cow<'static, str>>,
        open: impl Into<Cow<'static, str>>,
        close: impl Into<Cow<'static, str>>,
    ) -> Self {
        CharColumn {
            separator: separator.into(),
            open: open.into(),
            close: close.into(),
            charset: Charset::Ascii,
            replacement: '.',
        }
    }

    /// `hexdump -C`'s column: one space, then the characters between `|`.
    #[must_use]
    pub const fn hexdump() -> Self {
        CharColumn {
            separator: Cow::Borrowed(" "),
            open: Cow::Borrowed("|"),
            close: Cow::Borrowed("|"),
            charset: Charset::Ascii,
            replacement: '.',
        }
    }

    /// `xxd`'s column: two spaces, then the characters.
    #[must_use]
    pub const fn xxd() -> Self {
        CharColumn {
            separator: Cow::Borrowed("  "),
            open: Cow::Borrowed(""),
            close: Cow::Borrowed(""),
            charset: Charset::Ascii,
            replacement: '.',
        }
    }

    /// Sets [`charset`](Self::charset).
    #[must_use]
    pub const fn with_charset(mut self, charset: Charset) -> Self {
        self.charset = charset;
        self
    }

    /// Sets [`replacement`](Self::replacement).
    #[must_use]
    pub const fn with_replacement(mut self, replacement: char) -> Self {
        self.replacement = replacement;
        self
    }
}

/// Suppression of repeated lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Squeeze {
    /// Every line is written (`hexdump -v`, `od -v`, plain `xxd`).
    Off,
    /// A full line identical to the line before it is not written; the first
    /// one in each run is replaced by a line holding `*`. This is
    /// `hexdump`'s and `od`'s default (see their man pages, `-v`).
    /// Without a final offset line, repeats at the very end cannot be
    /// recovered by a parser.
    Repeated,
    /// `xxd -a` ("a single '*' replaces nul-lines"), as observed on the
    /// macOS binary: the last line is always written; among the others, a
    /// run of three or more full all-zero lines is written as its first
    /// line followed by `*`; shorter runs are written in full.
    XxdNul,
}

/// Line terminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineEnding {
    /// `\n`.
    Lf,
    /// `\r\n`.
    CrLf,
}

impl LineEnding {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

const LOWER: &[u8; 16] = b"0123456789abcdef";
const UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// A complete description of a line-oriented hex dump: offset column, hex
/// bytes with grouping, optional character column, repeat suppression and an
/// optional final length line.
///
/// The presets reproduce the macOS tools byte for byte (checked against
/// them by the reference fixtures) and are `const`; every field can be
/// changed with the `with_*` methods to build other layouts.
///
/// A data line is: offset, offset suffix, offset separator, then for each
/// byte `byte_prefix` + two hex digits, with `group_separator` after every
/// `group_size` bytes and `gap` after every `gap_every` bytes (both only
/// between bytes of the line), then `hex_trailer`, then the character
/// column. A short last line is padded with spaces to full width when
/// `pad` is on.
///
/// The builders accept any values (bytes per line are clamped to
/// [`MAX_BYTES_PER_LINE`](Layout::MAX_BYTES_PER_LINE)); formatting checks
/// the layout first with [`validate`](Layout::validate) and refuses
/// ([`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout)) a layout
/// whose output [`parse`](Layout::parse) could not read back, or which is
/// over the size limits ([`MAX_OFFSET_WIDTH`](Layout::MAX_OFFSET_WIDTH),
/// [`MAX_LINE_LEN`](Layout::MAX_LINE_LEN)), so nothing is written in such
/// a layout. The parsers and readers refuse a layout over the size limits.
///
/// ```
/// use utilify_hexdump::Layout;
/// const HD: Layout = Layout::hexdump_canonical();
/// let dump = HD.format(b"FreeBSD: The power to serve\n").unwrap();
/// assert_eq!(dump, "\
/// 00000000  46 72 65 65 42 53 44 3a  20 54 68 65 20 70 6f 77  |FreeBSD: The pow|
/// 00000010  65 72 20 74 6f 20 73 65  72 76 65 0a              |er to serve.|
/// 0000001c
/// ");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Layout {
    pub(crate) offset: Option<OffsetFormat>,
    pub(crate) offset_separator: Text,
    pub(crate) bytes_per_line: usize,
    pub(crate) byte_prefix: Text,
    pub(crate) group_size: usize,
    pub(crate) group_separator: Text,
    pub(crate) gap_every: usize,
    pub(crate) gap: Text,
    pub(crate) hex_trailer: Text,
    pub(crate) uppercase: bool,
    pub(crate) pad: bool,
    pub(crate) chars: Option<CharColumn>,
    pub(crate) squeeze: Squeeze,
    pub(crate) final_offset: Option<bool>,
    pub(crate) line_ending: LineEnding,
    pub(crate) trailing_newline: bool,
}

impl Default for Layout {
    /// [`Layout::hexdump_canonical`].
    fn default() -> Self {
        Layout::hexdump_canonical()
    }
}

/// `n` clamped to `1..=Layout::MAX_BYTES_PER_LINE`.
const fn clamp_bpl(n: usize) -> usize {
    if n == 0 {
        1
    } else if n > Layout::MAX_BYTES_PER_LINE {
        Layout::MAX_BYTES_PER_LINE
    } else {
        n
    }
}

impl Layout {
    /// The largest number of bytes per line (4,096). Builders clamp to it;
    /// `xxd` itself allows at most 256.
    pub const MAX_BYTES_PER_LINE: usize = 1 << 12;

    /// The largest [`OffsetFormat::min_width`] (64 digits, more than a
    /// 128-bit offset needs even in octal); [`validate`](Layout::validate)
    /// and the parsers refuse wider ones.
    pub const MAX_OFFSET_WIDTH: usize = 64;

    /// The longest line a layout may produce, in bytes, terminator
    /// excluded (64 KiB; the presets need under 100 bytes, `hexdump -C`
    /// with 4,096 bytes per line about 17 KiB).
    /// [`validate`](Layout::validate) and the parsers refuse a layout
    /// whose longest line (offset at its widest, every byte, separator,
    /// text and character) could be longer, so a line is always a bounded
    /// unit of work.
    pub const MAX_LINE_LEN: usize = 64 << 10;

    /// `hexdump -C` (BSD/macOS `hexdump(1)`, "Canonical hex+ASCII display"):
    /// 8-digit hex offset, sixteen space-separated bytes with an extra space
    /// after the eighth, the same bytes in `%_p` format between `|`
    /// characters, repeated lines squeezed to `*`, and a final line with the
    /// length.
    #[must_use]
    pub const fn hexdump_canonical() -> Self {
        Layout {
            offset: Some(OffsetFormat::hex(8)),
            offset_separator: Cow::Borrowed("  "),
            bytes_per_line: 16,
            byte_prefix: Cow::Borrowed(""),
            group_size: 1,
            group_separator: Cow::Borrowed(" "),
            gap_every: 8,
            gap: Cow::Borrowed(" "),
            hex_trailer: Cow::Borrowed(" "),
            uppercase: false,
            pad: true,
            chars: Some(CharColumn::hexdump()),
            squeeze: Squeeze::Repeated,
            final_offset: Some(false),
            line_ending: LineEnding::Lf,
            trailing_newline: true,
        }
    }

    /// `xxd` with its defaults (`xxd(1)`): `00000000: ` offset, 16 bytes per
    /// line in groups of 2, two spaces, then the ASCII column. Use
    /// [`Layout::xxd_with`] for `-c`, `-g` and `-u`, and
    /// [`with_squeeze`](Layout::with_squeeze)`(`[`Squeeze::XxdNul`]`)` for
    /// `-a`.
    #[must_use]
    pub const fn xxd() -> Self {
        Layout::xxd_with(16, 2, false)
    }

    /// `xxd -c cols -g group [-u]`. `group` 0 means no grouping (`-g 0`).
    /// `-u` upper-cases the hex bytes but not the offsets. `cols` is clamped
    /// to `1..=`[`MAX_BYTES_PER_LINE`](Layout::MAX_BYTES_PER_LINE).
    #[must_use]
    pub const fn xxd_with(cols: usize, group: usize, uppercase: bool) -> Self {
        Layout {
            offset: Some(OffsetFormat {
                radix: Radix::Hex,
                min_width: 8,
                uppercase: false,
                suffix: Cow::Borrowed(":"),
            }),
            offset_separator: Cow::Borrowed(" "),
            bytes_per_line: clamp_bpl(cols),
            byte_prefix: Cow::Borrowed(""),
            group_size: group,
            group_separator: Cow::Borrowed(" "),
            gap_every: 0,
            gap: Cow::Borrowed(""),
            hex_trailer: Cow::Borrowed(""),
            uppercase,
            pad: true,
            chars: Some(CharColumn::xxd()),
            squeeze: Squeeze::Off,
            final_offset: None,
            line_ending: LineEnding::Lf,
            trailing_newline: true,
        }
    }

    /// BSD/macOS `od -A x -t x1`: 7-digit hex offset, sixteen bytes each
    /// written as two spaces and two hex digits, short lines padded with
    /// spaces, repeats squeezed, final length line. `radix` selects
    /// `-A x`, `-A o` or `-A d`; `None` is `-A n -v` (no offsets, no
    /// squeezing: a `*` without offsets loses the repeat count, so plain
    /// `-A n` output cannot be read back and is not produced).
    #[must_use]
    pub const fn od(radix: Option<Radix>) -> Self {
        let offset = match radix {
            Some(radix) => Some(OffsetFormat::new(radix, 7)),
            None => None,
        };
        let offset_separator = if radix.is_some() {
            Cow::Borrowed("  ")
        } else {
            Cow::Borrowed("         ")
        };
        Layout {
            offset,
            offset_separator,
            bytes_per_line: 16,
            byte_prefix: Cow::Borrowed("  "),
            group_size: 1,
            group_separator: Cow::Borrowed(""),
            gap_every: 0,
            gap: Cow::Borrowed(""),
            hex_trailer: Cow::Borrowed(""),
            uppercase: false,
            pad: true,
            chars: None,
            squeeze: if radix.is_some() {
                Squeeze::Repeated
            } else {
                Squeeze::Off
            },
            final_offset: Some(false),
            line_ending: LineEnding::Lf,
            trailing_newline: true,
        }
    }

    // ------------------------------------------------------------ builders

    /// Sets the offset column (`None`: no offsets, like `od -A n`).
    #[must_use]
    pub fn with_offset(mut self, offset: Option<OffsetFormat>) -> Self {
        self.offset = offset;
        self
    }
    /// Sets the text between the offset (and its suffix) and the hex bytes.
    #[must_use]
    pub fn with_offset_separator(mut self, s: impl Into<Cow<'static, str>>) -> Self {
        self.offset_separator = s.into();
        self
    }
    /// Sets the number of bytes per line, clamped to
    /// `1..=`[`MAX_BYTES_PER_LINE`](Layout::MAX_BYTES_PER_LINE).
    #[must_use]
    pub const fn with_bytes_per_line(mut self, n: usize) -> Self {
        self.bytes_per_line = clamp_bpl(n);
        self
    }
    /// Sets the text written before each byte's two hex digits.
    #[must_use]
    pub fn with_byte_prefix(mut self, s: impl Into<Cow<'static, str>>) -> Self {
        self.byte_prefix = s.into();
        self
    }
    /// Groups bytes: `separator` is written after every `size` bytes
    /// (between bytes only). `size` 0 disables grouping.
    #[must_use]
    pub fn with_grouping(mut self, size: usize, separator: impl Into<Cow<'static, str>>) -> Self {
        self.group_size = size;
        self.group_separator = separator.into();
        self
    }
    /// Writes an extra `gap` after every `every` bytes (between bytes only),
    /// in addition to the group separator. `every` 0 disables it.
    #[must_use]
    pub fn with_gap(mut self, every: usize, gap: impl Into<Cow<'static, str>>) -> Self {
        self.gap_every = every;
        self.gap = gap.into();
        self
    }
    /// Sets the text written after the last byte position of the hex area.
    #[must_use]
    pub fn with_hex_trailer(mut self, s: impl Into<Cow<'static, str>>) -> Self {
        self.hex_trailer = s.into();
        self
    }
    /// Upper- or lower-case hex digits for bytes.
    #[must_use]
    pub const fn with_uppercase(mut self, upper: bool) -> Self {
        self.uppercase = upper;
        self
    }
    /// Pads a short last line with spaces to the full width.
    #[must_use]
    pub const fn with_padding(mut self, pad: bool) -> Self {
        self.pad = pad;
        self
    }
    /// Sets the character column (`None`: none).
    #[must_use]
    pub fn with_chars(mut self, chars: Option<CharColumn>) -> Self {
        self.chars = chars;
        self
    }
    /// Sets repeat suppression.
    #[must_use]
    pub const fn with_squeeze(mut self, squeeze: Squeeze) -> Self {
        self.squeeze = squeeze;
        self
    }
    /// Ends a non-empty dump with a line holding just the total length,
    /// written like an offset (`Some(uppercase)`), or not (`None`).
    #[must_use]
    pub const fn with_final_offset(mut self, final_offset: Option<bool>) -> Self {
        self.final_offset = final_offset;
        self
    }
    /// Sets the line terminator.
    #[must_use]
    pub const fn with_line_ending(mut self, e: LineEnding) -> Self {
        self.line_ending = e;
        self
    }
    /// Terminates the last line too (the tools do).
    /// When off, lines are joined by the line ending with none after the last.
    #[must_use]
    pub const fn with_trailing_newline(mut self, on: bool) -> Self {
        self.trailing_newline = on;
        self
    }

    // ------------------------------------------------------------ getters

    /// Bytes per line.
    #[must_use]
    pub const fn bytes_per_line(&self) -> usize {
        self.bytes_per_line
    }
    /// The offset column.
    #[must_use]
    pub const fn offset(&self) -> Option<&OffsetFormat> {
        self.offset.as_ref()
    }
    /// The character column.
    #[must_use]
    pub const fn chars(&self) -> Option<&CharColumn> {
        self.chars.as_ref()
    }
    /// Repeat suppression.
    #[must_use]
    pub const fn squeeze(&self) -> Squeeze {
        self.squeeze
    }
    /// Whether hex digits are upper case.
    #[must_use]
    pub const fn uppercase(&self) -> bool {
        self.uppercase
    }
    /// The final offset line setting.
    #[must_use]
    pub const fn final_offset(&self) -> Option<bool> {
        self.final_offset
    }
    /// The line terminator.
    #[must_use]
    pub const fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    // ------------------------------------------------------------ validation

    /// The size limits, which formatting and parsing both need: a line of
    /// the layout is a bounded unit of work.
    pub(crate) fn check_limits(&self) -> Result<(), crate::Error> {
        let invalid = |reason| {
            Err(crate::Error::new(
                crate::ErrorKind::InvalidLayout { reason },
                None,
            ))
        };
        if self
            .offset
            .as_ref()
            .is_some_and(|o| o.min_width > Layout::MAX_OFFSET_WIDTH)
        {
            return invalid("the offset width is over Layout::MAX_OFFSET_WIDTH");
        }
        if self.bytes_per_line > Layout::MAX_BYTES_PER_LINE {
            return invalid("bytes per line are over Layout::MAX_BYTES_PER_LINE");
        }
        if self.max_line_len() > Layout::MAX_LINE_LEN {
            return invalid("a line can be longer than Layout::MAX_LINE_LEN");
        }
        Ok(())
    }

    /// Checks that every dump in this layout can be parsed back by
    /// [`parse`](Layout::parse) (with the default and the
    /// [`strict`](crate::ParseOptions::strict) options). Every formatting
    /// entry point calls it before writing anything; the presets pass.
    ///
    /// The rules, each reported as [`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout):
    ///
    /// - size limits (also checked by the parsers): the offset width is at
    ///   most [`MAX_OFFSET_WIDTH`](Layout::MAX_OFFSET_WIDTH) and no line
    ///   can be longer than [`MAX_LINE_LEN`](Layout::MAX_LINE_LEN) bytes;
    /// - no text (suffix, separators, byte prefix, gap, trailer, character
    ///   column texts and replacement) holds a line terminator (`\n`, `\r`);
    /// - with offsets, the first character after the digits (of the suffix,
    ///   offset separator or byte prefix, one of which is not empty) is not
    ///   a digit of the offset radix;
    /// - [`Squeeze::Repeated`] needs offsets and a final offset line (a
    ///   trailing `*` is otherwise unresolved); [`Squeeze::XxdNul`] needs
    ///   offsets;
    /// - without padding, there is no character column and the hex trailer
    ///   holds no hex digit (a short line's bytes end where padding would
    ///   be);
    /// - without offsets, a final offset line (an empty line) needs a
    ///   trailing newline.
    ///
    /// ```
    /// use utilify_hexdump::{ErrorKind, Layout};
    /// assert!(Layout::xxd().validate().is_ok());
    /// let bad = Layout::xxd().with_byte_prefix("\n");
    /// assert!(matches!(bad.validate().unwrap_err().kind(), ErrorKind::InvalidLayout { .. }));
    /// assert!(bad.format(b"a").is_err());
    /// ```
    pub fn validate(&self) -> Result<(), crate::Error> {
        self.check_limits()?;
        let invalid = |reason| {
            Err(crate::Error::new(
                crate::ErrorKind::InvalidLayout { reason },
                None,
            ))
        };
        let terminator = |s: &str| s.contains(['\n', '\r']);
        let mut texts = [
            &self.offset_separator,
            &self.byte_prefix,
            &self.group_separator,
            &self.gap,
            &self.hex_trailer,
        ]
        .into_iter()
        .chain(self.offset.as_ref().map(|o| &o.suffix))
        .chain(
            self.chars
                .iter()
                .flat_map(|c| [&c.separator, &c.open, &c.close]),
        );
        if texts.any(|t| terminator(t))
            || self
                .chars
                .as_ref()
                .is_some_and(|c| matches!(c.replacement, '\n' | '\r'))
        {
            return invalid("a text holds a line terminator");
        }
        if let Some(of) = &self.offset {
            let next = of
                .suffix
                .chars()
                .chain(self.offset_separator.chars())
                .chain(self.byte_prefix.chars())
                .next();
            match next {
                None => return invalid("offset digits run into the hex digits"),
                Some(c) if of.radix.digit(c).is_some() => {
                    return invalid("offset digits run into a digit after them");
                }
                Some(_) => {}
            }
        }
        match self.squeeze {
            Squeeze::Off => {}
            Squeeze::Repeated if self.offset.is_none() || self.final_offset.is_none() => {
                return invalid("squeezing repeats needs offsets and a final offset line");
            }
            Squeeze::Repeated => {}
            Squeeze::XxdNul if self.offset.is_none() => {
                return invalid("squeezing zero lines needs offsets");
            }
            Squeeze::XxdNul => {}
        }
        if !self.pad
            && (self.chars.is_some() || self.hex_trailer.contains(|c: char| c.is_ascii_hexdigit()))
        {
            return invalid(
                "without padding, a short line needs no character column and a trailer without hex digits",
            );
        }
        if self.offset.is_none() && self.final_offset.is_some() && !self.trailing_newline {
            return invalid("without offsets, a final offset line needs a trailing newline");
        }
        Ok(())
    }

    // ------------------------------------------------------------ rendering

    /// Bytes per line, at least 1.
    pub(crate) fn bpl(&self) -> usize {
        self.bytes_per_line.max(1)
    }

    /// Writes the offset digits (no suffix); nothing without offsets.
    pub(crate) fn render_offset_digits<W: Write + ?Sized>(
        &self,
        out: &mut W,
        value: u64,
        upper: bool,
    ) -> fmt::Result {
        let Some(of) = &self.offset else {
            return Ok(());
        };
        let table = if upper { UPPER } else { LOWER };
        let mut digits = [0u8; 64];
        let mut k = 0;
        let mut v = value;
        let base = of.radix.base();
        loop {
            digits[k] = table[(v % base) as usize];
            k += 1;
            v /= base;
            if v == 0 {
                break;
            }
        }
        for _ in k..of.min_width {
            out.write_char('0')?;
        }
        for &d in digits[..k].iter().rev() {
            out.write_char(d as char)?;
        }
        Ok(())
    }

    /// Writes the text between bytes `i` and `i + 1` of a line.
    pub(crate) fn separator_after<W: Write + ?Sized>(&self, i: usize, out: &mut W) -> fmt::Result {
        if self.group_size > 0 && (i + 1) % self.group_size == 0 {
            out.write_str(&self.group_separator)?;
        }
        if self.gap_every > 0 && (i + 1) % self.gap_every == 0 {
            out.write_str(&self.gap)?;
        }
        Ok(())
    }

    /// Width in characters of the text between bytes `i` and `i + 1`.
    pub(crate) fn separator_width(&self, i: usize) -> usize {
        let mut w = 0;
        if self.group_size > 0 && (i + 1) % self.group_size == 0 {
            w += self.group_separator.chars().count();
        }
        if self.gap_every > 0 && (i + 1) % self.gap_every == 0 {
            w += self.gap.chars().count();
        }
        w
    }

    /// Approximate length in bytes of a full data line with its terminator,
    /// for reserving output space.
    pub(crate) fn line_len_hint(&self) -> usize {
        let bpl = self.bpl();
        let mut n = 24 + self.offset_separator.len() + self.hex_trailer.len();
        n += bpl * (2 + self.byte_prefix.len());
        if let Some(k) = (bpl - 1).checked_div(self.group_size) {
            n += k * self.group_separator.len();
        }
        if let Some(k) = (bpl - 1).checked_div(self.gap_every) {
            n += k * self.gap.len();
        }
        if let Some(c) = &self.chars {
            n += c.separator.len() + c.open.len() + c.close.len() + bpl * 2;
        }
        n
    }

    /// The number of cells in the hex area of `line`: a byte or its
    /// padding each.
    pub(crate) fn hex_cells(&self, line: &[u8]) -> usize {
        if self.pad { self.bpl() } else { line.len() }
    }

    /// Writes cell `i` of the hex area of `line` (of `cells` cells) and the
    /// text after it: a byte with its prefix, or padding past the end of a
    /// short line.
    pub(crate) fn render_hex_cell<W: Write + ?Sized>(
        &self,
        out: &mut W,
        line: &[u8],
        i: usize,
        cells: usize,
    ) -> fmt::Result {
        let digits = if self.uppercase { UPPER } else { LOWER };
        match line.get(i) {
            Some(&b) => {
                out.write_str(&self.byte_prefix)?;
                out.write_char(digits[(b >> 4) as usize] as char)?;
                out.write_char(digits[(b & 15) as usize] as char)?;
            }
            None => spaces(out, self.byte_prefix.chars().count() + 2)?,
        }
        if i + 1 < cells {
            if i + 1 < line.len() {
                self.separator_after(i, out)?;
            } else {
                spaces(out, self.separator_width(i))?;
            }
        }
        Ok(())
    }

    /// Writes the hex area of a line: the bytes, padding to the full width
    /// for a short line when `pad` is on, and the trailer.
    pub(crate) fn render_hex<W: Write + ?Sized>(&self, out: &mut W, line: &[u8]) -> fmt::Result {
        let cells = self.hex_cells(line);
        for i in 0..cells {
            self.render_hex_cell(out, line, i, cells)?;
        }
        out.write_str(&self.hex_trailer)
    }

    /// Writes the offset (with its suffix) and the offset separator.
    pub(crate) fn render_prefix<W: Write + ?Sized>(&self, out: &mut W, offset: u64) -> fmt::Result {
        if let Some(of) = &self.offset {
            self.render_offset_digits(out, offset, of.uppercase)?;
            out.write_str(&of.suffix)?;
        }
        out.write_str(&self.offset_separator)
    }

    /// Writes the start of the character column (its separator and
    /// opening text), if any.
    pub(crate) fn render_chars_open<W: Write + ?Sized>(&self, out: &mut W) -> fmt::Result {
        if let Some(c) = &self.chars {
            out.write_str(&c.separator)?;
            out.write_str(&c.open)?;
        }
        Ok(())
    }

    /// Writes byte `b` in the character column, if any.
    pub(crate) fn render_char<W: Write + ?Sized>(&self, out: &mut W, b: u8) -> fmt::Result {
        if let Some(c) = &self.chars {
            out.write_char(c.charset.show(b).unwrap_or(c.replacement))?;
        }
        Ok(())
    }

    /// Writes the end of the character column, if any.
    pub(crate) fn render_chars_close<W: Write + ?Sized>(&self, out: &mut W) -> fmt::Result {
        if let Some(c) = &self.chars {
            out.write_str(&c.close)?;
        }
        Ok(())
    }

    /// Writes the character column, if any.
    pub(crate) fn render_chars<W: Write + ?Sized>(&self, out: &mut W, line: &[u8]) -> fmt::Result {
        if self.chars.is_some() {
            self.render_chars_open(out)?;
            for &b in line {
                self.render_char(out, b)?;
            }
            self.render_chars_close(out)?;
        }
        Ok(())
    }

    /// An upper bound on the bytes (so also the characters) of any line
    /// of this layout (data or final offset line, terminator excluded):
    /// what [`MAX_LINE_LEN`](Layout::MAX_LINE_LEN) limits, and what the
    /// parser needs to see of a line to check it. Padding is spaces as
    /// wide (in characters) as what it replaces, so no longer in bytes.
    pub(crate) fn max_line_len(&self) -> usize {
        let bpl = self.bpl();
        let mut n = self.offset.as_ref().map_or(0, |o| {
            // A `u64` has at most 22 octal digits.
            o.min_width.max(22).saturating_add(o.suffix.len())
        });
        let between = bpl - 1;
        n = n
            .saturating_add(self.offset_separator.len())
            .saturating_add(bpl.saturating_mul(self.byte_prefix.len().saturating_add(2)))
            .saturating_add(self.hex_trailer.len());
        if let Some(k) = between.checked_div(self.group_size) {
            n = n.saturating_add(k.saturating_mul(self.group_separator.len()));
        }
        if let Some(k) = between.checked_div(self.gap_every) {
            n = n.saturating_add(k.saturating_mul(self.gap.len()));
        }
        if let Some(c) = &self.chars {
            // Latin-1 characters take two bytes.
            let shown = match c.charset {
                Charset::Ascii => 1,
                Charset::Latin1 => 2,
            };
            n = n
                .saturating_add(c.separator.len())
                .saturating_add(c.open.len())
                .saturating_add(c.close.len())
                .saturating_add(bpl.saturating_mul(c.replacement.len_utf8().max(shown)));
        }
        n
    }
}

fn spaces<W: Write + ?Sized>(out: &mut W, n: usize) -> fmt::Result {
    const SPACES: &str = "                                ";
    let mut n = n;
    while n > 0 {
        let k = n.min(SPACES.len());
        out.write_str(&SPACES[..k])?;
        n -= k;
    }
    Ok(())
}
