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
    /// ISO 8859-1 has no graphic characters at `0x7f..=0x9f` (DEL and the
    /// C1 control codes), so those bytes are shown as the replacement.
    Latin1,
    /// Printable ASCII plus the characters Windows-1252 (the "ANSI" code
    /// page of Western-European Windows) assigns to `0x80..=0xff`, per the
    /// Unicode Consortium's mapping table `VENDORS/MICSFT/WINDOWS/CP1252.TXT`:
    /// `0x80..=0x9f` as the table maps them (`0x80` is `€` U+20AC, `0x99`
    /// is `™` U+2122, ...), and `0xa0..=0xff` as in [`Latin1`](Self::Latin1)
    /// (the same characters, the soft hyphen `0xad` excepted).
    ///
    /// The table leaves `0x81`, `0x8d`, `0x8f`, `0x90` and `0x9d` UNDEFINED
    /// (Windows' own conversion maps them to the C1 control codes U+0081,
    /// U+008D, U+008F, U+0090, U+009D, none printable), so they are shown as
    /// the replacement, like DEL `0x7f` and the controls below `0x20`.
    Windows1252,
}

impl Charset {
    pub(crate) fn show(self, b: u8) -> Option<char> {
        match (self, b) {
            (_, 0x20..=0x7e) => Some(b as char),
            (Charset::Latin1 | Charset::Windows1252, 0xa0..=0xff) if b != 0xad => {
                Some(char::from(b))
            }
            (Charset::Windows1252, 0x80..=0x9f) => crate::cp1252::HIGH[usize::from(b - 0x80)],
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
    /// Extra text written after every `gap_every` characters (between
    /// characters only; 0 for none), e.g. one space after the eighth as in
    /// some Wireshark copies, `........ ........`. See
    /// [`with_gap`](Self::with_gap).
    pub gap_every: usize,
    /// The text written by [`gap_every`](Self::gap_every).
    pub gap: Cow<'static, str>,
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
            gap_every: 0,
            gap: Cow::Borrowed(""),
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
            gap_every: 0,
            gap: Cow::Borrowed(""),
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
            gap_every: 0,
            gap: Cow::Borrowed(""),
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

    /// Writes an extra `gap` after every `every` characters (between
    /// characters only, so a short line's column has a gap only where it
    /// has characters on both sides), mirroring [`Layout::with_gap`] in the
    /// hex area. `0` turns it off. Wireshark's "Copy Bytes as Hex + ASCII
    /// Dump" can put one space after the eighth byte and after the eighth
    /// character:
    ///
    /// ```
    /// use utilify_hexdump::{CharColumn, Layout, OffsetFormat};
    /// let l = Layout::text2pcap()
    ///     .with_offset(Some(OffsetFormat::hex(4)))
    ///     .with_offset_separator("  ")
    ///     .with_final_offset(None)
    ///     .with_trailing_text(false)
    ///     .with_gap(8, " ")
    ///     .with_padding(true)
    ///     .with_chars(Some(CharColumn::new("   ", "", "").with_gap(8, " ")));
    /// let text = l.format(b"Hello, Wireshark").unwrap();
    /// assert_eq!(
    ///     text,
    ///     "0000  48 65 6c 6c 6f 2c 20 57  69 72 65 73 68 61 72 6b   Hello, W ireshark\n"
    /// );
    /// assert_eq!(utilify_hexdump::detect(&text).unwrap(), l);
    /// ```
    #[must_use]
    pub fn with_gap(mut self, every: usize, gap: impl Into<Cow<'static, str>>) -> Self {
        self.gap_every = every;
        self.gap = gap.into();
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

/// The size limits of a [`Layout`], checked by every formatter, parser
/// and reader (as [`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout)),
/// so that one line of the layout is a bounded unit of work.
///
/// The [default](LayoutLimits::DEFAULT) suits every real dump format
/// (4,096 bytes and 64 KiB a line). Raise them with
/// [`Layout::with_limits`] for wider lines, up to [`LayoutLimits::MAX`]
/// (1 MiB bytes and 16 MiB a line):
///
/// - a formatter or writer keeps one or two lines of bytes (the line being
///   filled, and the previous one when squeezing), so memory is
///   O(`max_bytes_per_line`);
/// - a parser or reader keeps the first bytes of a streamed line, at most
///   the layout's longest line plus two characters, four bytes each, and
///   an async reader may overshoot its per-poll budget by that one line's
///   parsing (about 4 × `max_line_len`; 256 KiB by default, 64 MiB at
///   [`LayoutLimits::MAX`]);
/// - offsets are `u64` (wrapping at `u64::MAX`) and the offset width is
///   capped separately by [`Layout::MAX_OFFSET_WIDTH`], which these limits
///   do not change. The ceiling keeps 4 × (`max_line_len` + 2) well inside
///   a 32-bit `usize`.
///
/// Streamed parsing also checks [`ParseOptions::max_line_len`](crate::ParseOptions::max_line_len)
/// (64 KiB by default), so raise it too to read such lines from a reader.
///
/// ```
/// use utilify_hexdump::{Layout, LayoutLimits, ParseOptions};
/// let limits = LayoutLimits::new()
///     .with_max_bytes_per_line(65_536)
///     .with_max_line_len(1 << 20);
/// // Raise the limits first: `with_bytes_per_line` clamps to them.
/// let wide = Layout::hexdump_canonical()
///     .with_limits(limits)
///     .with_bytes_per_line(65_536);
/// assert_eq!(wide.bytes_per_line(), 65_536);
/// let data = vec![0x41; 70_000];
/// let text = wide.format(&data).unwrap();
/// assert_eq!(text.lines().next().unwrap().len(), 270_348);
/// assert_eq!(wide.parse(&text).unwrap(), data);
/// // Streamed parsing (`DumpParser`, the readers) also needs a longer
/// // `ParseOptions::max_line_len`:
/// let opts = ParseOptions::new().max_line_len(1 << 20);
/// let mut p = utilify_hexdump::DumpParser::new(wide.clone(), opts).unwrap();
/// let first = text.lines().next().unwrap();
/// assert!(p.parse_line(first).is_ok());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LayoutLimits {
    /// The largest number of bytes per line;
    /// [`Layout::with_bytes_per_line`] clamps to it. 1 to
    /// [`LayoutLimits::MAX`]`.max_bytes_per_line`.
    pub max_bytes_per_line: usize,
    /// The longest line the layout may produce, in bytes, terminator
    /// excluded (offset at its widest, every byte, separator, text and
    /// character counted). At most [`LayoutLimits::MAX`]`.max_line_len`.
    pub max_line_len: usize,
}

impl Default for LayoutLimits {
    /// [`LayoutLimits::DEFAULT`].
    fn default() -> Self {
        LayoutLimits::DEFAULT
    }
}

impl LayoutLimits {
    /// The default limits: [`Layout::MAX_BYTES_PER_LINE`] (4,096) bytes
    /// and [`Layout::MAX_LINE_LEN`] (64 KiB) a line.
    pub const DEFAULT: LayoutLimits = LayoutLimits {
        max_bytes_per_line: Layout::MAX_BYTES_PER_LINE,
        max_line_len: Layout::MAX_LINE_LEN,
    };

    /// The largest limits that can be set: 1 Mi (1,048,576) bytes and
    /// 16 MiB a line. The setters clamp to them.
    pub const MAX: LayoutLimits = LayoutLimits {
        max_bytes_per_line: 1 << 20,
        max_line_len: 16 << 20,
    };

    /// [`LayoutLimits::DEFAULT`].
    #[must_use]
    pub const fn new() -> Self {
        LayoutLimits::DEFAULT
    }

    /// Sets [`max_bytes_per_line`](Self::max_bytes_per_line), clamped to
    /// `1..=`[`LayoutLimits::MAX`]`.max_bytes_per_line`.
    #[must_use]
    pub const fn with_max_bytes_per_line(mut self, n: usize) -> Self {
        self.max_bytes_per_line = if n == 0 {
            1
        } else if n > LayoutLimits::MAX.max_bytes_per_line {
            LayoutLimits::MAX.max_bytes_per_line
        } else {
            n
        };
        self
    }

    /// Sets [`max_line_len`](Self::max_line_len), clamped to
    /// [`LayoutLimits::MAX`]`.max_line_len`.
    #[must_use]
    pub const fn with_max_line_len(mut self, n: usize) -> Self {
        self.max_line_len = if n > LayoutLimits::MAX.max_line_len {
            LayoutLimits::MAX.max_line_len
        } else {
            n
        };
        self
    }
}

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
/// The builders accept any values (bytes per line are clamped to the
/// layout's [`LayoutLimits::max_bytes_per_line`], by default
/// [`MAX_BYTES_PER_LINE`](Layout::MAX_BYTES_PER_LINE)); formatting checks
/// the layout first with [`validate`](Layout::validate) and refuses
/// ([`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout)) a layout
/// whose output [`parse`](Layout::parse) could not read back, or which is
/// over the size limits ([`MAX_OFFSET_WIDTH`](Layout::MAX_OFFSET_WIDTH)
/// and the layout's [`LayoutLimits`], by default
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
    pub(crate) trailing_text: bool,
    pub(crate) limits: LayoutLimits,
}

impl Default for Layout {
    /// [`Layout::hexdump_canonical`].
    fn default() -> Self {
        Layout::hexdump_canonical()
    }
}

/// `n` clamped to `1..=max`.
const fn clamp_bpl(n: usize, max: usize) -> usize {
    if n == 0 {
        1
    } else if n > max {
        max
    } else {
        n
    }
}

impl Layout {
    /// The default largest number of bytes per line (4,096,
    /// [`LayoutLimits::DEFAULT`]). Builders clamp to the layout's limit;
    /// `xxd` itself allows at most 256. Raise it per layout with
    /// [`with_limits`](Layout::with_limits).
    pub const MAX_BYTES_PER_LINE: usize = 1 << 12;

    /// The largest [`OffsetFormat::min_width`] (64 digits, more than a
    /// 128-bit offset needs even in octal); [`validate`](Layout::validate)
    /// and the parsers refuse wider ones.
    pub const MAX_OFFSET_WIDTH: usize = 64;

    /// The default longest line a layout may produce, in bytes, terminator
    /// excluded (64 KiB, [`LayoutLimits::DEFAULT`]; the presets need under
    /// 100 bytes, `hexdump -C` with 4,096 bytes per line about 17 KiB).
    /// Raise it per layout with [`with_limits`](Layout::with_limits).
    /// [`validate`](Layout::validate) and the parsers refuse a layout
    /// whose longest line (offset at its widest, every byte, separator,
    /// text and character) could be longer than its limit, so a line is
    /// always a bounded unit of work.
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
            trailing_text: false,
            limits: LayoutLimits::DEFAULT,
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
    /// to `1..=`[`MAX_BYTES_PER_LINE`](Layout::MAX_BYTES_PER_LINE) (the
    /// default limits); for wider lines use
    /// `xxd().`[`with_limits`](Layout::with_limits)`(…).with_bytes_per_line(cols)`.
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
            bytes_per_line: clamp_bpl(cols, Layout::MAX_BYTES_PER_LINE),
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
            trailing_text: false,
            limits: LayoutLimits::DEFAULT,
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
            trailing_text: false,
            limits: LayoutLimits::DEFAULT,
        }
    }

    /// The hex dump input of Wireshark's `text2pcap(1)` (and its "Import
    /// from Hex Dump" dialog), as in the man page's DESCRIPTION example:
    /// a 6-digit hex offset, one space, sixteen bytes separated by single
    /// spaces, no character column, short lines not padded, and a final
    /// line with the length.
    ///
    /// Parsing follows the man page's rules where the layout model can:
    /// "Any text on a line after the bytes is ignored, e.g. an ASCII
    /// character dump" ([`with_trailing_text`](Layout::with_trailing_text)),
    /// offsets of more digits are accepted, and the final length line is
    /// optional. What it does not take: text before the offset (`>`
    /// quoting, direction and timestamp preamble lines), `#` comment lines,
    /// `0x` before offsets, octal or decimal offsets (`-o`; use
    /// [`with_offset`](Layout::with_offset)), several packets (a second
    /// offset 0), and byte groups of 2 to 4 bytes.
    ///
    /// ```
    /// use utilify_hexdump::Layout;
    /// // The text2pcap(1) DESCRIPTION example, without its preamble line.
    /// let sample = "\
    /// 000000 00 0e b6 00 00 02 00 0e b6 00 00 01 08 00 45 00
    /// 000010 00 28 00 00 00 00 ff 01 37 d1 c0 00 02 01 c0 00
    /// 000020 02 02 08 00 a6 2f 00 01 00 01 48 65 6c 6c 6f 20
    /// 000030 57 6f 72 6c 64 21
    /// 000036
    /// ";
    /// let bytes = Layout::text2pcap().parse(sample).unwrap();
    /// assert!(bytes.ends_with(b"Hello World!"));
    /// assert_eq!(Layout::text2pcap().format(&bytes).unwrap(), sample);
    /// ```
    #[must_use]
    pub const fn text2pcap() -> Self {
        Layout {
            offset: Some(OffsetFormat::hex(6)),
            offset_separator: Cow::Borrowed(" "),
            bytes_per_line: 16,
            byte_prefix: Cow::Borrowed(""),
            group_size: 1,
            group_separator: Cow::Borrowed(" "),
            gap_every: 0,
            gap: Cow::Borrowed(""),
            hex_trailer: Cow::Borrowed(""),
            uppercase: false,
            pad: false,
            chars: None,
            squeeze: Squeeze::Off,
            final_offset: Some(false),
            line_ending: LineEnding::Lf,
            trailing_newline: true,
            trailing_text: true,
            limits: LayoutLimits::DEFAULT,
        }
    }

    /// The address-prefixed hex text of the 010 Editor hex editor
    /// (SweetScape), as in `0000h: 48 65 6C 6C 6F ; Hello`.
    ///
    /// From the 010 Editor manual (Hex Editor Options): addresses have at
    /// least 4 digits ("Minimum Address Digits", default 4), hexadecimal
    /// addresses get an `h` suffix ("Show Type Specifiers") and a colon
    /// after them ("Show Colon After Addresses"), and hex numbers are upper
    /// case unless "Use Lowercase Hex" is on. The manual does not specify
    /// a text export with addresses, so the rest is an assumption, stated
    /// here: one space after the address, sixteen bytes per line separated
    /// by single spaces, then ` ; ` and the bytes as printable ASCII with
    /// `.` for other bytes, a short last line padded so the `;` lines up,
    /// no repeat squeezing and no final length line. Change any of these
    /// with the builders; [`detect`](crate::detect) works out the address
    /// width, case, spacing and bytes per line from the text, with or
    /// without the `; ` column. Addresses with "Show Colon In Addresses"
    /// (`0001:0000h`) are not read.
    ///
    /// ```
    /// use utilify_hexdump::Layout;
    /// let text = Layout::editor_010().format(b"Hello, 010 Editor!").unwrap();
    /// assert_eq!(text, "\
    /// 0000h: 48 65 6C 6C 6F 2C 20 30 31 30 20 45 64 69 74 6F ; Hello, 010 Edito
    /// 0010h: 72 21                                           ; r!
    /// ");
    /// assert_eq!(utilify_hexdump::detect(&text).unwrap(), Layout::editor_010());
    /// ```
    #[must_use]
    pub const fn editor_010() -> Self {
        Layout {
            offset: Some(OffsetFormat {
                radix: Radix::Hex,
                min_width: 4,
                uppercase: true,
                suffix: Cow::Borrowed("h:"),
            }),
            offset_separator: Cow::Borrowed(" "),
            bytes_per_line: 16,
            byte_prefix: Cow::Borrowed(""),
            group_size: 1,
            group_separator: Cow::Borrowed(" "),
            gap_every: 0,
            gap: Cow::Borrowed(""),
            hex_trailer: Cow::Borrowed(""),
            uppercase: true,
            pad: true,
            chars: Some(CharColumn {
                separator: Cow::Borrowed(" ; "),
                open: Cow::Borrowed(""),
                close: Cow::Borrowed(""),
                charset: Charset::Ascii,
                replacement: '.',
                gap_every: 0,
                gap: Cow::Borrowed(""),
            }),
            squeeze: Squeeze::Off,
            final_offset: None,
            line_ending: LineEnding::Lf,
            trailing_newline: true,
            trailing_text: false,
            limits: LayoutLimits::DEFAULT,
        }
    }

    // ------------------------------------------------------------ builders

    /// Ignores, when parsing, any text after the bytes of a data line that
    /// is separated from them by a space or tab, as `text2pcap(1)` does
    /// ("Any text on a line after the bytes is ignored"). Formatting writes
    /// no such text. A layout with a character column cannot also have
    /// this ([`validate`](Layout::validate)); parsing it with
    /// [`ParseOptions::verify_chars`](crate::ParseOptions::verify_chars)
    /// off ignores the column instead.
    ///
    /// Text after a short line's bytes that starts with two hex digits and
    /// a single space would continue the bytes, so it is read as bytes.
    #[must_use]
    pub const fn with_trailing_text(mut self, on: bool) -> Self {
        self.trailing_text = on;
        self
    }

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
    /// `1..=`[`LayoutLimits::max_bytes_per_line`] of the layout's
    /// [`limits`](Layout::limits) (by default
    /// [`MAX_BYTES_PER_LINE`](Layout::MAX_BYTES_PER_LINE)), so set wider
    /// limits first.
    #[must_use]
    pub const fn with_bytes_per_line(mut self, n: usize) -> Self {
        self.bytes_per_line = clamp_bpl(n, self.limits.max_bytes_per_line);
        self
    }
    /// Sets the size limits ([`LayoutLimits::DEFAULT`] in every preset).
    /// The bytes per line already set are kept as they are: call this
    /// before [`with_bytes_per_line`](Layout::with_bytes_per_line) to
    /// raise the width, and note that a layout already wider than lower
    /// limits is refused ([`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout))
    /// rather than narrowed.
    ///
    /// ```
    /// use utilify_hexdump::{Layout, LayoutLimits};
    /// let limits = LayoutLimits::new().with_max_bytes_per_line(65_536);
    /// let l = Layout::xxd().with_limits(limits).with_bytes_per_line(65_536);
    /// assert_eq!(l.bytes_per_line(), 65_536);
    /// // 65,536 bytes in `xxd` form need about 224 KiB a line: over the
    /// // default 64 KiB line limit, so this layout is refused...
    /// assert!(l.validate().is_err());
    /// // ...until the line limit is raised too.
    /// let l = l.with_limits(limits.with_max_line_len(256 << 10));
    /// assert!(l.validate().is_ok());
    /// ```
    #[must_use]
    pub const fn with_limits(mut self, limits: LayoutLimits) -> Self {
        self.limits = limits;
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
    /// Whether text after the bytes is ignored when parsing
    /// ([`with_trailing_text`](Layout::with_trailing_text)).
    #[must_use]
    pub const fn trailing_text(&self) -> bool {
        self.trailing_text
    }
    /// The size limits.
    #[must_use]
    pub const fn limits(&self) -> LayoutLimits {
        self.limits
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
        // The setters clamp the limits; a layout built otherwise is still
        // held to the ceiling.
        let max = LayoutLimits::MAX;
        if self.bytes_per_line > self.limits.max_bytes_per_line.min(max.max_bytes_per_line) {
            return invalid("bytes per line are over the layout's max_bytes_per_line");
        }
        if self.max_line_len() > self.limits.max_line_len.min(max.max_line_len) {
            return invalid("a line can be longer than the layout's max_line_len");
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
    ///   most [`MAX_OFFSET_WIDTH`](Layout::MAX_OFFSET_WIDTH), and the bytes
    ///   per line and the longest line are within the layout's
    ///   [`LayoutLimits`] (by default 4,096 bytes and
    ///   [`MAX_LINE_LEN`](Layout::MAX_LINE_LEN), 64 KiB);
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
    /// - ignored trailing text ([`with_trailing_text`](Layout::with_trailing_text))
    ///   and a character column exclude each other.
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
                .flat_map(|c| [&c.separator, &c.open, &c.close, &c.gap]),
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
        if self.trailing_text && self.chars.is_some() {
            return invalid("ignored trailing text and a character column exclude each other");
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
            if let Some(k) = (bpl - 1).checked_div(c.gap_every) {
                n += k * c.gap.len();
            }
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

    /// Writes byte `b`, the `i`th of its line, in the character column (if
    /// any), after the column's gap where one falls before it.
    pub(crate) fn render_char<W: Write + ?Sized>(
        &self,
        out: &mut W,
        i: usize,
        b: u8,
    ) -> fmt::Result {
        if let Some(c) = &self.chars {
            if i > 0 && c.gap_every > 0 && i % c.gap_every == 0 {
                out.write_str(&c.gap)?;
            }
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
            for (i, &b) in line.iter().enumerate() {
                self.render_char(out, i, b)?;
            }
            self.render_chars_close(out)?;
        }
        Ok(())
    }

    /// An upper bound on the bytes (so also the characters) of any line
    /// of this layout (data or final offset line, terminator excluded):
    /// what [`LayoutLimits::max_line_len`] limits, and what the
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
            // Latin-1 characters take two bytes, and Windows-1252's up to
            // three (U+20AC and the punctuation at U+2013..U+2122).
            let shown = match c.charset {
                Charset::Ascii => 1,
                Charset::Latin1 => 2,
                Charset::Windows1252 => 3,
            };
            if let Some(k) = between.checked_div(c.gap_every) {
                n = n.saturating_add(k.saturating_mul(c.gap.len()));
            }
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
