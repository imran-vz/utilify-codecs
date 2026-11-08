//! Writer options and the writer core (RFC 4180 §2).

use alloc::string::String;
use alloc::vec::Vec;

use crate::engine::is_control;
use crate::error::{Error, ErrorKind, Position, Result};

/// When the writer encloses a field in quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum QuoteStyle {
    /// Only when needed (RFC 4180 §2 rule 6): the field contains the
    /// delimiter, the quote character, CR, LF or the record terminator; or
    /// it starts with U+FEFF (so a reader does not take it for a BOM); or it
    /// is the only field of its record and is empty (so the record is not
    /// an empty line that a reader might skip or lose at the end of input;
    /// see [`WriteOptions::quote_lone_empty_field`]).
    ///
    /// With a delimiter or line ending of two or more characters
    /// ([`WriteOptions::delimiter_str`], [`WriteOptions::line_ending_str`]),
    /// "contains" means contains the whole string, and a field is also
    /// quoted when:
    ///
    /// - it holds a control character (U+0000–U+001F, U+007F) that occurs
    ///   in the delimiter or the line ending: unquoted, it would be field
    ///   data, which the control-character rule refuses; or
    /// - it ends with a non-empty proper prefix `p` of the delimiter or the
    ///   line ending `s` whose rest (`s` without `p`) begins the delimiter
    ///   or the line ending: the separator written next could then
    ///   complete an `s` starting inside the field, which a reader would
    ///   take first. With the delimiter `||` a field ending in `|` is
    ///   quoted (`a|`, `||`, `b` would read as `a`, `|b`); with `", "` a field
    ///   ending in `,` is not (`x,` then `, ` holds `, ` only where the
    ///   delimiter starts).
    ///
    /// Comparisons are on bytes, which for UTF-8 text is the same as on
    /// characters; it may quote a field of non-UTF-8 bytes that did not
    /// need it, never the reverse.
    #[default]
    Necessary,
    /// Every field (RFC 4180 §2 rule 5 allows it).
    Always,
    /// Every field that is not a number (an optional sign, digits with an
    /// optional fraction, and an optional exponent, in ASCII: `-1`, `2.5`,
    /// `.5`, `1e9`), and any field that needs quotes. An empty field is
    /// not a number, so it is quoted. Readers that infer types read the
    /// quoted fields as text.
    NonNumeric,
    /// No field. A field that would need quotes (it holds the delimiter,
    /// the quote, CR, LF or the line ending, or starts with U+FEFF, or
    /// meets one of the separator-string rules of [`QuoteStyle::Necessary`]) is
    /// [`ErrorKind::NeedsQuotes`] instead of being written in a way that
    /// does not read back. A lone empty field is written as an empty line,
    /// which RFC 4180's ABNF reads as one empty field (but a reader
    /// skipping empty lines drops it).
    Never,
}

/// The line break the writer puts after each record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum LineEnding {
    /// CR LF (RFC 4180).
    #[default]
    CrLf,
    /// LF.
    Lf,
    /// A custom character.
    Char(char),
}

/// A delimiter or line ending as written: 1 to
/// [`WriteOptions::MAX_SEPARATOR_LEN`] bytes of UTF-8, or no bytes for a
/// string the setter refused (which `validate` reports). Inline, so
/// [`WriteOptions`] stays `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Sep {
    bytes: [u8; WriteOptions::MAX_SEPARATOR_LEN],
    len: u8,
}

impl core::fmt::Debug for Sep {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl Sep {
    const fn from_char(c: char) -> Sep {
        let mut bytes = [0u8; WriteOptions::MAX_SEPARATOR_LEN];
        let len = c.encode_utf8(&mut bytes).len() as u8;
        Sep { bytes, len }
    }

    /// `s`, or an invalid (empty) `Sep` if it is empty or too long.
    const fn from_str(s: &str) -> Sep {
        let src = s.as_bytes();
        let mut bytes = [0u8; WriteOptions::MAX_SEPARATOR_LEN];
        if src.len() > bytes.len() {
            return Sep { bytes, len: 0 };
        }
        let mut i = 0;
        while i < src.len() {
            bytes[i] = src[i];
            i += 1;
        }
        Sep {
            bytes,
            len: src.len() as u8,
        }
    }

    const fn from_line_ending(e: LineEnding) -> Sep {
        match e {
            LineEnding::CrLf => Sep::from_str("\r\n"),
            LineEnding::Lf => Sep::from_char('\n'),
            LineEnding::Char(c) => Sep::from_char(c),
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    const fn as_bytes_const(&self) -> &[u8] {
        self.bytes.split_at(self.len as usize).0
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or_default()
    }
}

/// Byte-level matching tables for the separator strings (all zero without
/// them), kept up to date by the setters: Knuth–Morris–Pratt borders, and
/// which partial matches at the end of a field need quotes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SepTables {
    /// `d_border[i]`: the longest proper border of the delimiter's first
    /// `i + 1` bytes; `e_border` the same for the line ending.
    d_border: [u8; WriteOptions::MAX_SEPARATOR_LEN],
    e_border: [u8; WriteOptions::MAX_SEPARATOR_LEN],
    /// Bit `k`: a field ending with the delimiter's (line ending's) first
    /// `k` bytes needs quotes, as the next separator written could
    /// complete a delimiter or line ending starting inside the field.
    d_overlap: u32,
    e_overlap: u32,
}

impl core::fmt::Debug for SepTables {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Derived from the separators shown beside them.
        f.debug_struct("SepTables").finish_non_exhaustive()
    }
}

impl SepTables {
    const NONE: SepTables = SepTables {
        d_border: [0; WriteOptions::MAX_SEPARATOR_LEN],
        e_border: [0; WriteOptions::MAX_SEPARATOR_LEN],
        d_overlap: 0,
        e_overlap: 0,
    };

    const fn new(d: &Sep, e: &Sep, multi: bool) -> SepTables {
        if !multi {
            return SepTables::NONE;
        }
        let d_border = borders(d.as_bytes_const());
        let e_border = borders(e.as_bytes_const());
        let d_overlap = overlaps(d.as_bytes_const(), &d_border, d, e);
        let e_overlap = overlaps(e.as_bytes_const(), &e_border, d, e);
        SepTables {
            d_border,
            e_border,
            d_overlap,
            e_overlap,
        }
    }
}

/// The Knuth–Morris–Pratt border lengths of `p`.
const fn borders(p: &[u8]) -> [u8; WriteOptions::MAX_SEPARATOR_LEN] {
    let mut border = [0u8; WriteOptions::MAX_SEPARATOR_LEN];
    let mut k = 0usize;
    let mut i = 1;
    while i < p.len() {
        while k > 0 && p[i] != p[k] {
            k = border[k - 1] as usize;
        }
        if p[i] == p[k] {
            k += 1;
        }
        border[i] = k as u8;
        i += 1;
    }
    border
}

/// Whether `s` starts with `p[k..]`.
const fn starts_with_rest(s: &[u8], p: &[u8], k: usize) -> bool {
    if s.len() < p.len() - k {
        return false;
    }
    let mut i = k;
    while i < p.len() {
        if s[i - k] != p[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Bit `k` (`0 < k < |p|`) is set if some suffix of `p[..k]` that is a
/// prefix `p[..j]` (`j > 0`) has its rest `p[j..]` at the start of the
/// delimiter `d` or the line ending `e`: a field ending with `p[..k]`,
/// followed by either, would hold the start of a `p` the reader matches
/// first.
const fn overlaps(
    p: &[u8],
    border: &[u8; WriteOptions::MAX_SEPARATOR_LEN],
    d: &Sep,
    e: &Sep,
) -> u32 {
    let mut bits = 0u32;
    let mut k = 1;
    while k < p.len() {
        let mut j = k;
        while j > 0 {
            if starts_with_rest(d.as_bytes_const(), p, j)
                || starts_with_rest(e.as_bytes_const(), p, j)
            {
                bits |= 1 << k;
                break;
            }
            j = border[j - 1] as usize;
        }
        k += 1;
    }
    bits
}

/// One byte of Knuth–Morris–Pratt matching of `p` (`k`: the bytes of `p`
/// matched so far); `true` when it completes `p`.
fn kmp_step(p: &[u8], border: &[u8; WriteOptions::MAX_SEPARATOR_LEN], k: &mut u8, b: u8) -> bool {
    let mut j = usize::from(*k);
    loop {
        if p[j] == b {
            j += 1;
            break;
        }
        if j == 0 {
            break;
        }
        j = usize::from(border[j - 1]);
    }
    if j == p.len() {
        *k = border[j - 1];
        return true;
    }
    *k = j as u8;
    false
}

/// The first character of `s` and its length in bytes (`'\0'` and 0 for
/// an empty string).
const fn first_char(s: &str) -> (char, usize) {
    let b = s.as_bytes();
    if b.is_empty() {
        return ('\0', 0);
    }
    let (n, mut cp) = match b[0] {
        0x00..=0x7F => (1, b[0] as u32),
        0xC0..=0xDF => (2, (b[0] & 0x1F) as u32),
        0xE0..=0xEF => (3, (b[0] & 0x0F) as u32),
        _ => (4, (b[0] & 0x07) as u32),
    };
    let mut i = 1;
    while i < n && i < b.len() {
        cp = (cp << 6) | (b[i] & 0x3F) as u32;
        i += 1;
    }
    match char::from_u32(cp) {
        Some(c) => (c, n),
        None => (char::REPLACEMENT_CHARACTER, n),
    }
}

/// The character `s` consists of, if it is exactly one.
const fn single_char(s: &str) -> Option<char> {
    let (c, n) = first_char(s);
    if n > 0 && n == s.len() { Some(c) } else { None }
}

/// Options for writing CSV. The default, [`WriteOptions::RFC4180`], writes
/// what RFC 4180 describes: comma, double quote, CRLF after every record,
/// records of equal length, and an error
/// ([`ErrorKind::InvalidOutputCharacter`]) for a field holding a control
/// character the format excludes.
///
/// | Option | Default | RFC 4180 |
/// |---|---|---|
/// | [`delimiter`](Self::delimiter), [`delimiter_str`](Self::delimiter_str) | `,` | §2 rule 4 |
/// | [`quote`](Self::quote) | `"` | §2 rules 5–7 |
/// | [`line_ending`](Self::line_ending), [`line_ending_str`](Self::line_ending_str) | CRLF | §2 rule 1 |
/// | [`quote_style`](Self::quote_style) | when needed | rule 5 allows quoting any field; rule 6 requires it for delimiter, quote, CR, LF |
/// | [`final_line_ending`](Self::final_line_ending) | on | §2 rule 2 allows both |
/// | [`quote_lone_empty_field`](Self::quote_lone_empty_field) | on | the ABNF reads an empty line as one empty field, but it cannot be told from no record |
/// | [`allow_control_chars`](Self::allow_control_chars) | off | the ABNF excludes them |
/// | [`flexible`](Self::flexible) | off | §2 rule 4: each line "should" have the same number of fields |
/// | [`has_headers`](Self::has_headers) | on | §2 rule 3, §3 `header=present` (for serialized structs) |
///
/// ```
/// use utilify_csv::{LineEnding, WriteOptions};
///
/// let out = WriteOptions::RFC4180
///     .delimiter(';')
///     .line_ending(LineEnding::Lf)
///     .write(&[vec!["a;b", "say \"hi\""], vec!["1", ""]])?;
/// assert_eq!(out, "\"a;b\";\"say \"\"hi\"\"\"\n1;\n");
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WriteOptions {
    delimiter: char,
    quote: char,
    line_ending: LineEnding,
    /// The delimiter and the line ending as written.
    delimiter_seq: Sep,
    line_ending_seq: Sep,
    /// Whether they are strings set with `delimiter_str` / `line_ending_str`
    /// (then `delimiter` / `line_ending` are unused).
    delimiter_multi: bool,
    line_ending_multi: bool,
    tables: SepTables,
    quote_lone_empty: bool,
    pub(crate) quote_style: QuoteStyle,
    final_line_ending: bool,
    allow_control_chars: bool,
    pub(crate) flexible: bool,
    pub(crate) has_headers: bool,
    pub(crate) max_record_len: usize,
    pub(crate) max_fields: usize,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions::RFC4180
    }
}

impl WriteOptions {
    /// RFC 4180: `,`, `"`, CRLF after every record, quotes only when needed,
    /// equal field counts, no control characters, a header for serialized
    /// structs.
    pub const RFC4180: WriteOptions = WriteOptions {
        delimiter: ',',
        quote: '"',
        line_ending: LineEnding::CrLf,
        delimiter_seq: Sep::from_char(','),
        line_ending_seq: Sep::from_line_ending(LineEnding::CrLf),
        delimiter_multi: false,
        line_ending_multi: false,
        tables: SepTables::NONE,
        quote_lone_empty: true,
        quote_style: QuoteStyle::Necessary,
        final_line_ending: true,
        allow_control_chars: false,
        flexible: false,
        has_headers: true,
        max_record_len: crate::read::DEFAULT_MAX_RECORD_LEN,
        max_fields: crate::read::DEFAULT_MAX_FIELDS,
    };

    /// The longest [`delimiter_str`](Self::delimiter_str) or
    /// [`line_ending_str`](Self::line_ending_str), in bytes: 32. The
    /// strings are kept inline so that `WriteOptions` stays `Copy`.
    pub const MAX_SEPARATOR_LEN: usize = 32;

    /// The field delimiter.
    #[must_use]
    pub const fn delimiter(mut self, c: char) -> Self {
        self.delimiter = c;
        self.delimiter_seq = Sep::from_char(c);
        self.delimiter_multi = false;
        self.update_tables()
    }

    const fn update_tables(mut self) -> Self {
        let multi = self.delimiter_multi || self.line_ending_multi;
        self.tables = SepTables::new(&self.delimiter_seq, &self.line_ending_seq, multi);
        self
    }

    /// The field delimiter as a string: `"||"`, `"; "`, `"<sep>"`. Not in
    /// RFC 4180 (§2 rule 4 uses a comma). A one-character string is
    /// [`delimiter`](Self::delimiter) with that character. An empty string,
    /// or one longer than [`MAX_SEPARATOR_LEN`](Self::MAX_SEPARATOR_LEN)
    /// bytes, is [`ErrorKind::InvalidOptions`] when a writer is created.
    /// Quoting with a separator string: see
    /// [`QuoteStyle::Necessary`]; [`ReadOptions::delimiter_str`](crate::ReadOptions::delimiter_str)
    /// reads it back.
    ///
    /// ```
    /// use utilify_csv::WriteOptions;
    ///
    /// let opts = WriteOptions::RFC4180.delimiter_str("||").line_ending_str(";;");
    /// let out = opts.write(&[["a", "b|", "c;;d"], ["|e", "", "f"]])?;
    /// assert_eq!(out, "a||\"b|\"||\"c;;d\";;|e||||f;;");
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[must_use]
    pub const fn delimiter_str(mut self, s: &str) -> Self {
        if let Some(c) = single_char(s) {
            return self.delimiter(c);
        }
        // The unused character is the string's first, so that equal
        // settings compare equal.
        self.delimiter = first_char(s).0;
        self.delimiter_seq = Sep::from_str(s);
        self.delimiter_multi = true;
        self.update_tables()
    }

    /// The quote character.
    #[must_use]
    pub const fn quote(mut self, c: char) -> Self {
        self.quote = c;
        self
    }

    /// The record terminator.
    #[must_use]
    pub const fn line_ending(mut self, ending: LineEnding) -> Self {
        self.line_ending = ending;
        self.line_ending_seq = Sep::from_line_ending(ending);
        self.line_ending_multi = false;
        self.update_tables()
    }

    /// The record terminator as a string: `";;"`, `"\n\n"`, `"<eor>"`.
    /// Not in RFC 4180 (§2 rule 1 uses CRLF). `"\r\n"` is
    /// [`LineEnding::CrLf`], `"\n"` [`LineEnding::Lf`] and any other
    /// one-character string [`LineEnding::Char`]. An empty string, or one
    /// longer than [`MAX_SEPARATOR_LEN`](Self::MAX_SEPARATOR_LEN) bytes, is
    /// [`ErrorKind::InvalidOptions`] when a writer is created.
    /// [`ReadOptions::terminator_str`](crate::ReadOptions::terminator_str)
    /// reads it back.
    #[must_use]
    pub const fn line_ending_str(mut self, s: &str) -> Self {
        if let b"\r\n" = s.as_bytes() {
            return self.line_ending(LineEnding::CrLf);
        }
        match single_char(s) {
            Some('\n') => self.line_ending(LineEnding::Lf),
            Some(c) => self.line_ending(LineEnding::Char(c)),
            None => {
                self.line_ending = LineEnding::Char(first_char(s).0);
                self.line_ending_seq = Sep::from_str(s);
                self.line_ending_multi = true;
                self.update_tables()
            }
        }
    }

    /// Whether a record of one empty field is written as `""` (on, the
    /// default) or as an empty line (off). RFC 4180's ABNF reads an empty
    /// line as a record of one empty field, but an empty line cannot be
    /// told apart from no record at all: at the end of the output it reads
    /// as nothing, and readers that skip empty lines (such as
    /// [`ReadOptions::skip_empty_lines`](crate::ReadOptions::skip_empty_lines))
    /// drop it. Quoting it keeps the record.
    ///
    /// It applies to [`QuoteStyle::Necessary`]: [`QuoteStyle::Always`] and
    /// [`QuoteStyle::NonNumeric`] quote every empty field, and
    /// [`QuoteStyle::Never`] none. With
    /// [`final_line_ending`](Self::final_line_ending) off the field is
    /// quoted anyway, as an unterminated empty last line would be lost.
    ///
    /// ```
    /// use utilify_csv::WriteOptions;
    ///
    /// let rows = [vec!["a"], vec![""], vec!["b"]];
    /// assert_eq!(WriteOptions::RFC4180.write(&rows)?, "a\r\n\"\"\r\nb\r\n");
    /// let empty_lines = WriteOptions::RFC4180.quote_lone_empty_field(false);
    /// assert_eq!(empty_lines.write(&rows)?, "a\r\n\r\nb\r\n");
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[must_use]
    pub const fn quote_lone_empty_field(mut self, yes: bool) -> Self {
        self.quote_lone_empty = yes;
        self
    }

    /// Whether [`QuoteStyle::Necessary`] quotes a lone empty field.
    pub(crate) const fn quotes_lone_empty(&self) -> bool {
        self.quote_lone_empty || !self.final_line_ending
    }

    /// When to quote fields.
    #[must_use]
    pub const fn quote_style(mut self, style: QuoteStyle) -> Self {
        self.quote_style = style;
        self
    }

    /// Whether the last record is followed by a line ending (RFC 4180 §2
    /// rule 2 allows both). On by default. When off, a streaming writer
    /// writes each line ending just before the next record.
    #[must_use]
    pub const fn final_line_ending(mut self, yes: bool) -> Self {
        self.final_line_ending = yes;
        self
    }

    /// Allows control characters in fields: U+0000–U+001F other than CR and
    /// LF (TAB among them), and U+007F. RFC 4180's ABNF excludes them, so by
    /// default a field holding one is [`ErrorKind::InvalidOutputCharacter`]
    /// (unless the character is the delimiter, the quote or the custom line
    /// ending, which are quoted as usual). When allowed they are written
    /// unchanged; [`ReadOptions::allow_control_chars`](crate::ReadOptions::allow_control_chars)
    /// reads them back.
    #[must_use]
    pub const fn allow_control_chars(mut self, yes: bool) -> Self {
        self.allow_control_chars = yes;
        self
    }

    /// Allows records with different numbers of fields. When off (the
    /// default), a record with more or fewer fields than the first one is
    /// [`ErrorKind::FieldCount`], as the strict reader would report it.
    #[must_use]
    pub const fn flexible(mut self, yes: bool) -> Self {
        self.flexible = yes;
        self
    }

    /// Whether serializing a struct or map as the first record writes its
    /// field names as a header record first (RFC 4180 §3
    /// `header=present`). On by default. Records written field by field are
    /// never given a header.
    #[must_use]
    pub const fn has_headers(mut self, yes: bool) -> Self {
        self.has_headers = yes;
        self
    }

    /// The longest record, in bytes of output (its line ending included),
    /// the writer produces; a field that would make the record longer is
    /// [`ErrorKind::LimitExceeded`] with [`Limit::RecordLen`](crate::Limit::RecordLen),
    /// before anything of it is written. Default 64 MiB, the reader's
    /// default ([`ReadOptions::max_record_len`](crate::ReadOptions::max_record_len)),
    /// so the default writer never produces a record the default reader
    /// refuses. It also bounds what an async writer buffers when it
    /// serializes a record.
    #[must_use]
    pub const fn max_record_len(mut self, max: usize) -> Self {
        self.max_record_len = max;
        self
    }

    /// The most fields a record may have; one more is
    /// [`ErrorKind::LimitExceeded`] with [`Limit::Fields`](crate::Limit::Fields).
    /// Default 2²⁰, the reader's default
    /// ([`ReadOptions::max_fields`](crate::ReadOptions::max_fields)); `0` is
    /// [`ErrorKind::InvalidOptions`].
    #[must_use]
    pub const fn max_fields(mut self, max: usize) -> Self {
        self.max_fields = max;
        self
    }

    /// The delimiter character; for a [`delimiter_str`](Self::delimiter_str)
    /// of two or more characters, its first character (the whole string is
    /// [`delimiter_string`](Self::delimiter_string)).
    #[must_use]
    pub const fn delimiter_char(&self) -> char {
        self.delimiter
    }

    /// The delimiter as written (one character or a string).
    #[must_use]
    pub fn delimiter_string(&self) -> &str {
        self.delimiter_seq.as_str()
    }

    /// The line ending as written (`"\r\n"`, `"\n"`, one character or a
    /// string).
    #[must_use]
    pub fn line_ending_string(&self) -> &str {
        self.line_ending_seq.as_str()
    }

    /// The quote character.
    #[must_use]
    pub const fn quote_char(&self) -> char {
        self.quote
    }

    /// The line ending; for a [`line_ending_str`](Self::line_ending_str)
    /// that is none of its forms, [`LineEnding::Char`] of the string's
    /// first character (the whole string is
    /// [`line_ending_string`](Self::line_ending_string)).
    #[must_use]
    pub const fn record_line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Checks that the delimiter and the quote differ, neither is a line
    /// break, none of them nor the line ending is U+FEFF, and `max_fields`
    /// is at least 1. With separator strings: each is 1 to
    /// [`MAX_SEPARATOR_LEN`](Self::MAX_SEPARATOR_LEN) bytes, neither holds
    /// the quote or U+FEFF, the delimiter holds no CR or LF, and the
    /// delimiter and the line ending do not contain one another. Every
    /// writer checks this when it is created.
    pub fn validate(&self) -> Result<()> {
        let multi = self.delimiter_multi || self.line_ending_multi;
        if self.delimiter_seq.len == 0 || self.line_ending_seq.len == 0 {
            return Err(Error::invalid_options(
                "a delimiter or line ending string is empty or longer than 32 bytes",
            ));
        }
        let d = self.delimiter_seq.as_str();
        let e = self.line_ending_seq.as_str();
        let q = self.quote;
        if d.contains(q) {
            return Err(Error::invalid_options(if self.delimiter_multi {
                "the delimiter string contains the quote character"
            } else {
                "the quote character is also the delimiter"
            }));
        }
        let line_break = |c: char| c == '\r' || c == '\n';
        if line_break(q) || e.contains(q) || (!multi && (d.chars().any(line_break) || d == e)) {
            return Err(Error::invalid_options(
                "the delimiter or quote character is a line break",
            ));
        }
        if d.chars().any(line_break) {
            return Err(Error::invalid_options(
                "the delimiter contains a line break",
            ));
        }
        if d.contains(e) || e.contains(d) {
            return Err(Error::invalid_options(
                "the delimiter and the line ending contain one another",
            ));
        }
        // Output starting with U+FEFF would lose it to a BOM-stripping
        // reader (the default), so it cannot be structural.
        let bom = '\u{feff}';
        if d.contains(bom) || q == bom || e.contains(bom) {
            return Err(Error::invalid_options(
                "U+FEFF cannot be the delimiter, the quote or the line ending",
            ));
        }
        if self.max_fields == 0 {
            return Err(Error::invalid_options("max_fields must be at least 1"));
        }
        Ok(())
    }

    /// A scanner for a field given in pieces (each a whole number of
    /// characters).
    pub(crate) fn scan(&self) -> Scan<'_> {
        let mut quote = [0u8; 4];
        let mut delimiter = [0u8; 4];
        let mut ending = [0u8; 4];
        let quote_len = self.quote.encode_utf8(&mut quote).len();
        let delimiter_len = self.delimiter.encode_utf8(&mut delimiter).len();
        let ending_len = match self.line_ending {
            LineEnding::Char(c) => c.encode_utf8(&mut ending).len(),
            _ => 0,
        };
        Scan {
            w: self,
            multi: self.delimiter_multi || self.line_ending_multi,
            kd: 0,
            ke: 0,
            quote,
            quote_len,
            delimiter,
            delimiter_len,
            ending,
            ending_len,
            len: 0,
            quotes: 0,
            special: false,
            bom: false,
            started: false,
            bad: None,
            number: Num::Start,
        }
    }

    /// Appends `piece` of a field, doubling quotes if it is quoted.
    #[cfg(any(feature = "serde_json", feature = "utilify-js-json"))]
    pub(crate) fn write_piece(&self, out: &mut Vec<u8>, piece: &[u8], quoted: bool) {
        if !quoted {
            out.extend_from_slice(piece);
            return;
        }
        let mut q = [0u8; 4];
        let q = self.quote.encode_utf8(&mut q).as_bytes();
        let mut run = 0;
        let mut i = 0;
        while i < piece.len() {
            if piece[i] == q[0] && piece[i..].starts_with(q) {
                out.extend_from_slice(&piece[run..i + q.len()]);
                out.extend_from_slice(q);
                i += q.len();
                run = i;
            } else {
                i += 1;
            }
        }
        out.extend_from_slice(&piece[run..]);
    }

    pub(crate) fn push_quote(&self, out: &mut Vec<u8>) {
        let mut b = [0u8; 4];
        out.extend_from_slice(self.quote.encode_utf8(&mut b).as_bytes());
    }

    pub(crate) const fn delimiter_len(&self) -> usize {
        self.delimiter_seq.len as usize
    }

    pub(crate) const fn line_ending_len(&self) -> usize {
        self.line_ending_seq.len as usize
    }

    #[cfg(any(
        feature = "serde_json",
        feature = "utilify-js-json",
        feature = "tokio-util"
    ))]
    pub(crate) const fn has_final_line_ending(&self) -> bool {
        self.final_line_ending
    }

    pub(crate) fn push_delimiter(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.delimiter_seq.as_bytes());
    }

    pub(crate) fn push_line_ending(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.line_ending_seq.as_bytes());
    }

    /// Whether the writer's line ending is the separator string `s`
    /// (for the codec's framing check).
    #[cfg(feature = "tokio-util")]
    pub(crate) fn line_ending_is_string(&self) -> Option<&str> {
        self.line_ending_multi
            .then(|| self.line_ending_seq.as_str())
    }

    /// Writes records as CSV text.
    ///
    /// Time O(total field length + fields), and no memory but the output,
    /// which is at most twice the field text (quotes doubled) plus two
    /// quotes and a delimiter per field and a line ending per record.
    ///
    /// A record with no fields is written as an empty line; reading it back
    /// gives one empty field, so round trips need at least one field per
    /// record. Records of different lengths need
    /// [`flexible`](Self::flexible).
    pub fn write<R, S>(&self, records: &[R]) -> Result<String>
    where
        R: AsRef<[S]>,
        S: AsRef<str>,
    {
        self.validate()?;
        let mut core = WriterCore::new(*self);
        let mut out = Vec::new();
        for record in records {
            core.record(
                &mut out,
                record.as_ref().iter().map(|f| f.as_ref().as_bytes()),
            )?;
        }
        Ok(into_string(out))
    }

    /// Writes records as CSV text, appending to `out`. Cost as for
    /// [`write`](Self::write); on error `out` is unchanged.
    pub fn write_into<R, S>(&self, out: &mut String, records: &[R]) -> Result<()>
    where
        R: AsRef<[S]>,
        S: AsRef<str>,
    {
        let text = self.write(records)?;
        out.push_str(&text);
        Ok(())
    }

    /// Writes records as CSV text to a [`core::fmt::Write`], one record at a
    /// time (memory: one record's text). An error from the formatter is
    /// [`ErrorKind::Fmt`].
    pub fn write_fmt<W, R, S>(&self, out: &mut W, records: &[R]) -> Result<()>
    where
        W: core::fmt::Write + ?Sized,
        R: AsRef<[S]>,
        S: AsRef<str>,
    {
        self.validate()?;
        let mut core = WriterCore::new(*self);
        let mut buf = Vec::new();
        for record in records {
            core.record(
                &mut buf,
                record.as_ref().iter().map(|f| f.as_ref().as_bytes()),
            )?;
            out.write_str(&into_string(core::mem::take(&mut buf)))
                .map_err(|_| Error::new(ErrorKind::Fmt))?;
        }
        Ok(())
    }
}

/// Text the writer produced from `&str` fields (always UTF-8).
pub(crate) fn into_string(out: Vec<u8>) -> String {
    match String::from_utf8(out) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

/// Writes records as RFC 4180 CSV ([`WriteOptions::RFC4180`]); a field
/// holding a control character other than CR or LF is
/// [`ErrorKind::InvalidOutputCharacter`], and records of different lengths
/// are [`ErrorKind::FieldCount`]. Cost as for [`WriteOptions::write`].
///
/// ```
/// let csv = utilify_csv::write(&[["id", "note"], ["1", "line 1\nline 2"]])?;
/// assert_eq!(csv, "id,note\r\n1,\"line 1\nline 2\"\r\n");
/// assert!(utilify_csv::write(&[["a\0b"]]).is_err());
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn write<R, S>(records: &[R]) -> Result<String>
where
    R: AsRef<[S]>,
    S: AsRef<str>,
{
    WriteOptions::RFC4180.write(records)
}

/// The facts about a field that writing it needs, gathered from its bytes
/// in pieces (so a field can be checked and measured before it exists).
pub(crate) struct Scan<'w> {
    w: &'w WriteOptions,
    /// With separator strings: the bytes of each matched so far.
    multi: bool,
    kd: u8,
    ke: u8,
    quote: [u8; 4],
    quote_len: usize,
    delimiter: [u8; 4],
    delimiter_len: usize,
    ending: [u8; 4],
    ending_len: usize,
    /// Length in bytes so far.
    pub(crate) len: usize,
    quotes: usize,
    /// Holds the delimiter, the quote, CR, LF or the custom line ending.
    special: bool,
    bom: bool,
    started: bool,
    /// The first character the character rules refuse.
    bad: Option<char>,
    /// How far the field matches the number grammar of
    /// [`QuoteStyle::NonNumeric`].
    number: Num,
}

/// States of the number grammar `[+-]? (D+ ('.' D*)? | '.' D+) ([eE] [+-]? D+)?`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Num {
    Start,
    Sign,
    Int,
    Dot,
    Frac,
    Exp,
    ExpSign,
    ExpInt,
    No,
}

impl Num {
    fn next(self, b: u8) -> Num {
        match (self, b) {
            (Num::Start, b'+' | b'-') => Num::Sign,
            (Num::Start | Num::Sign | Num::Int, b'0'..=b'9') => Num::Int,
            (Num::Start | Num::Sign, b'.') => Num::Dot,
            (Num::Int, b'.') => Num::Frac,
            (Num::Dot | Num::Frac, b'0'..=b'9') => Num::Frac,
            (Num::Int | Num::Frac, b'e' | b'E') => Num::Exp,
            (Num::Exp, b'+' | b'-') => Num::ExpSign,
            (Num::Exp | Num::ExpSign | Num::ExpInt, b'0'..=b'9') => Num::ExpInt,
            _ => Num::No,
        }
    }

    fn accepts(self) -> bool {
        matches!(self, Num::Int | Num::Frac | Num::ExpInt)
    }
}

impl Scan<'_> {
    /// Takes the next piece. Multi-byte quote, delimiter and line-ending
    /// characters are matched at lead bytes, so pieces must not split a
    /// character. O(piece).
    pub(crate) fn feed(&mut self, piece: &[u8]) {
        self.len = self.len.saturating_add(piece.len());
        if piece.is_empty() {
            return;
        }
        if !self.started {
            self.started = true;
            self.bom = piece.starts_with("\u{feff}".as_bytes());
        }
        if self.multi {
            self.feed_multi(piece);
            return;
        }
        let q = &self.quote[..self.quote_len];
        let d = &self.delimiter[..self.delimiter_len];
        let e = &self.ending[..self.ending_len];
        let numeric = self.w.quote_style == QuoteStyle::NonNumeric;
        for (i, &b) in piece.iter().enumerate() {
            if numeric && self.number != Num::No {
                self.number = self.number.next(b);
            }
            if b < 0x80 {
                if q == [b] {
                    self.quotes += 1;
                    self.special = true;
                } else if d == [b] || b == b'\r' || b == b'\n' || e == [b] {
                    self.special = true;
                } else if self.bad.is_none()
                    && !self.w.allow_control_chars
                    && is_control(char::from(b))
                {
                    self.bad = Some(char::from(b));
                }
            } else if b >= 0xC0 {
                let rest = &piece[i..];
                if q.len() > 1 && rest.starts_with(q) {
                    self.quotes += 1;
                    self.special = true;
                } else if (d.len() > 1 && rest.starts_with(d))
                    || (e.len() > 1 && rest.starts_with(e))
                {
                    self.special = true;
                }
            }
        }
    }

    /// [`feed`](Self::feed) with separator strings: a field needs quotes
    /// if it holds the quote, CR, LF, a control character that occurs in
    /// a separator, or a whole separator (matched byte by byte across
    /// pieces), or (see [`needed`](Self::needed)) if it ends with the start
    /// of a separator that the next one written would complete.
    fn feed_multi(&mut self, piece: &[u8]) {
        let w = self.w;
        let d = w.delimiter_seq.as_bytes();
        let e = w.line_ending_seq.as_bytes();
        let q = &self.quote[..self.quote_len];
        if d.is_empty() || e.is_empty() {
            // Refused by `validate` before any writer scans.
            return;
        }
        let numeric = w.quote_style == QuoteStyle::NonNumeric;
        let t = &w.tables;
        for (i, &b) in piece.iter().enumerate() {
            if numeric && self.number != Num::No {
                self.number = self.number.next(b);
            }
            if kmp_step(d, &t.d_border, &mut self.kd, b) | kmp_step(e, &t.e_border, &mut self.ke, b)
            {
                self.special = true;
            }
            if b < 0x80 {
                if q == [b] {
                    self.quotes += 1;
                    self.special = true;
                } else if b == b'\r' || b == b'\n' {
                    self.special = true;
                } else if is_control(char::from(b)) {
                    if d.contains(&b) || e.contains(&b) {
                        self.special = true;
                    } else if self.bad.is_none() && !w.allow_control_chars {
                        self.bad = Some(char::from(b));
                    }
                }
            } else if b >= 0xC0 && q.len() > 1 && piece[i..].starts_with(q) {
                self.quotes += 1;
                self.special = true;
            }
        }
    }

    /// Whether the field needs quotes (besides being a lone empty one).
    /// Without separator strings `kd` and `ke` are 0 and the overlap bits
    /// clear.
    fn needed(&self) -> bool {
        let t = &self.w.tables;
        self.bom || self.special || ((t.d_overlap >> self.kd) | (t.e_overlap >> self.ke)) & 1 != 0
    }

    /// The character rules ([`WriteOptions::allow_control_chars`]) and,
    /// with [`QuoteStyle::Never`], whether the field can do without quotes.
    pub(crate) fn check(&self, at: Position) -> Result<()> {
        if let Some(found) = self.bad {
            return Err(Error::at(ErrorKind::InvalidOutputCharacter { found }, at));
        }
        if self.w.quote_style == QuoteStyle::Never && self.needed() {
            return Err(Error::at(ErrorKind::NeedsQuotes, at));
        }
        Ok(())
    }

    /// Whether the field is quoted ([`QuoteStyle`]).
    pub(crate) fn quoted(&self, only_field: bool) -> bool {
        let needed = self.needed();
        match self.w.quote_style {
            QuoteStyle::Always => true,
            QuoteStyle::Necessary => {
                (only_field && self.len == 0 && self.w.quotes_lone_empty()) || needed
            }
            QuoteStyle::NonNumeric => needed || !self.number.accepts(),
            QuoteStyle::Never => false,
        }
    }

    /// The length in bytes of the written field.
    pub(crate) fn field_len(&self, only_field: bool) -> usize {
        if self.quoted(only_field) {
            let q = self.quote_len;
            self.len
                .saturating_add(self.quotes.saturating_mul(q))
                .saturating_add(2 * q)
        } else {
            self.len
        }
    }
}

/// Splits `field` into pieces of about `len` bytes for a [`Scan`], each
/// boundary moved at most 3 bytes forward, past continuation bytes, so no
/// multi-byte delimiter, quote or line ending is split.
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
pub(crate) fn scan_pieces(field: &[u8], len: usize) -> impl Iterator<Item = &[u8]> {
    let mut rest = field;
    core::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = len.max(1).min(rest.len());
        // At most 3 steps: a needle (a multi-byte character) has at most 3
        // continuation bytes after its lead byte, so past 3 continuation
        // bytes no needle can span the boundary.
        let base = end;
        while end < rest.len() && end - base < 3 && (0x80..0xC0).contains(&rest[end]) {
            end += 1;
        }
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

/// A writer position for errors.
pub(crate) fn out_position(byte: u64, record: u64, field: u64) -> Position {
    Position::new(byte, 0, 0, record, field)
}

/// A field being written in pieces.
#[derive(Debug, Clone, Copy)]
struct Job {
    quoted: bool,
    /// Bytes of the field written so far.
    at: usize,
}

/// The writer's state between fields, shared by every writer: it appends
/// to a buffer the caller sends on.
///
/// Every check (field count, characters, quoting, limits) runs before
/// anything of a field is written. A data error is sticky: every later
/// call returns it again, so a writer never reports success after
/// producing output its reader would refuse.
#[derive(Debug, Clone)]
pub(crate) struct WriterCore {
    pub(crate) opts: WriteOptions,
    /// Fields of the current record so far (a deferred one included).
    fields: u64,
    /// The first field is empty and not written yet: whether it needs
    /// quotes depends on whether it is the only one.
    deferred_empty: bool,
    record: u64,
    expected: Option<u64>,
    /// A line ending owed before the next record (`final_line_ending`
    /// off).
    pending_ending: bool,
    /// Bytes written so far.
    written: u64,
    /// Output bytes of the current record so far.
    record_len: u64,
    /// The field being written in pieces.
    job: Option<Job>,
    /// The sticky data error.
    failed: Option<Error>,
    /// Whether a header was written (or ruled out) for serialized records.
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    pub(crate) header_done: bool,
    /// The header written from serialized names, which later serialized
    /// records must match.
    #[cfg(feature = "serde")]
    pub(crate) names: Option<crate::record::ByteRecord>,
}

impl WriterCore {
    /// A writer core for options the caller has validated.
    pub(crate) fn new(opts: WriteOptions) -> WriterCore {
        WriterCore {
            opts,
            fields: 0,
            deferred_empty: false,
            record: 0,
            expected: None,
            pending_ending: false,
            written: 0,
            record_len: 0,
            job: None,
            failed: None,
            header_done: !opts.has_headers,
            #[cfg(feature = "serde")]
            names: None,
        }
    }

    fn at(&self) -> Position {
        out_position(self.written, self.record, self.fields)
    }

    /// Where the next field goes, for errors.
    #[cfg(feature = "serde")]
    pub(crate) fn position(&self) -> Position {
        self.at()
    }

    /// The sticky error, if any.
    pub(crate) fn check(&self) -> Result<()> {
        match &self.failed {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    /// Records a data error: it is returned now and by every later call.
    pub(crate) fn fail(&mut self, e: Error) -> Error {
        self.failed = Some(e.clone());
        e
    }

    /// Records `out`'s growth since `before`.
    fn count(&mut self, out: &[u8], before: usize) {
        let n = out.len().saturating_sub(before) as u64;
        self.written += n;
        self.record_len += n;
    }

    fn limit(&self, limit: crate::Limit, max: usize) -> Error {
        Error::at(ErrorKind::LimitExceeded { limit, max }, self.at())
    }

    fn pay_pending_ending(&mut self, out: &mut Vec<u8>) {
        if self.pending_ending {
            let before = out.len();
            self.opts.push_line_ending(out);
            self.pending_ending = false;
            self.written += out.len().saturating_sub(before) as u64;
        }
    }

    /// Checks one field and starts writing it: the delimiter, the opening
    /// quote. Nothing is written if a check fails (and the error is
    /// sticky). Time O(field) for the checks.
    pub(crate) fn begin_field(&mut self, out: &mut Vec<u8>, field: &[u8]) -> Result<()> {
        self.precheck(field.len())?;
        let opts = self.opts;
        let mut scan = opts.scan();
        scan.feed(field);
        self.begin_scanned(out, field, &scan)
    }

    /// The checks that need only the field's length: the sticky error, the
    /// field count, and a field longer than the room left in the record
    /// (its output is at least its length), so an oversized field is
    /// refused before it is scanned. A failure is sticky.
    pub(crate) fn precheck(&mut self, len: usize) -> Result<()> {
        self.check()?;
        if self.job.is_some() {
            return Err(self.fail(Error::new(ErrorKind::Serialize {
                message: "a field is already being written".into(),
            })));
        }
        let opts = self.opts;
        if self.fields + 1 > opts.max_fields as u64 {
            let e = self.limit(crate::Limit::Fields, opts.max_fields);
            return Err(self.fail(e));
        }
        if !opts.flexible {
            if let Some(expected) = self.expected {
                if self.fields >= expected {
                    let e = Error::at(
                        ErrorKind::FieldCount {
                            expected,
                            found: self.fields + 1,
                        },
                        self.at(),
                    );
                    return Err(self.fail(e));
                }
            }
        }
        if self.need(len) > opts.max_record_len as u64 {
            let e = self.limit(crate::Limit::RecordLen, opts.max_record_len);
            return Err(self.fail(e));
        }
        Ok(())
    }

    /// The record's length with a next field of `len` output bytes and the
    /// line ending.
    fn need(&self, len: usize) -> u64 {
        let opts = self.opts;
        let sep = if self.fields > 0 {
            opts.delimiter_len()
        } else {
            0
        };
        self.record_len
            .saturating_add(sep as u64)
            .saturating_add(len as u64)
            .saturating_add(opts.line_ending_len() as u64)
    }

    /// Starts writing `field`, already passed by [`precheck`](Self::precheck)
    /// and scanned (in one go, or in pieces with [`scan_pieces`]): checks
    /// the characters, quoting and the exact length, then writes the
    /// delimiter and the opening quote. Nothing is written if a check
    /// fails (and the error is sticky).
    pub(crate) fn begin_scanned(
        &mut self,
        out: &mut Vec<u8>,
        field: &[u8],
        scan: &Scan<'_>,
    ) -> Result<()> {
        let opts = self.opts;
        if let Err(e) = scan.check(self.at()) {
            return Err(self.fail(e));
        }
        if self.need(scan.field_len(false)) > opts.max_record_len as u64 {
            let e = self.limit(crate::Limit::RecordLen, opts.max_record_len);
            return Err(self.fail(e));
        }
        if self.fields == 0 {
            self.pay_pending_ending(out);
        }
        let before = out.len();
        if self.fields == 0
            && field.is_empty()
            && opts.quote_style == QuoteStyle::Necessary
            && opts.quotes_lone_empty()
        {
            self.deferred_empty = true;
            self.fields += 1;
            return Ok(());
        }
        if self.fields > 0 {
            // A deferred empty first field is written as nothing.
            self.deferred_empty = false;
            opts.push_delimiter(out);
        }
        let quoted = scan.quoted(false);
        if quoted {
            opts.push_quote(out);
        }
        self.count(out, before);
        self.job = Some(Job { quoted, at: 0 });
        Ok(())
    }

    /// Writes more of the field begun with [`begin_field`](Self::begin_field):
    /// about `room` bytes of output (a doubled quote is never split), then
    /// the closing quote. `true` when the field is complete.
    pub(crate) fn field_part(&mut self, out: &mut Vec<u8>, field: &[u8], room: usize) -> bool {
        let Some(mut job) = self.job else {
            return true;
        };
        let opts = self.opts;
        let before = out.len();
        let mut q = [0u8; 4];
        let q = opts.quote.encode_utf8(&mut q).as_bytes();
        let mut i = job.at;
        let mut run = i;
        // Output produced before `run`.
        let mut produced = 0usize;
        while i < field.len() {
            if produced.saturating_add(i - run) >= room {
                break;
            }
            if job.quoted && field[i] == q[0] && field[i..].starts_with(q) {
                out.extend_from_slice(&field[run..i + q.len()]);
                out.extend_from_slice(q);
                produced += i + q.len() - run + q.len();
                i += q.len();
                run = i;
            } else {
                i += 1;
            }
        }
        out.extend_from_slice(&field[run..i]);
        job.at = i;
        let done = i >= field.len();
        if done && job.quoted {
            opts.push_quote(out);
        }
        self.count(out, before);
        if done {
            self.job = None;
            self.fields += 1;
        } else {
            self.job = Some(job);
        }
        done
    }

    /// Appends one whole field to the current record. Time O(field). On
    /// error nothing of it is written.
    pub(crate) fn field(&mut self, out: &mut Vec<u8>, field: &[u8]) -> Result<()> {
        self.begin_field(out, field)?;
        self.field_part(out, field, usize::MAX);
        Ok(())
    }

    /// Ends the current record. A record with fewer fields than the first
    /// (without `flexible`), or a lone empty field that `QuoteStyle::Never`
    /// cannot write so that it reads back, is a sticky error and the
    /// record is not ended.
    pub(crate) fn end_record(&mut self, out: &mut Vec<u8>) -> Result<()> {
        self.check()?;
        let opts = self.opts;
        if self.job.is_some() {
            return Err(self.fail(Error::new(ErrorKind::Serialize {
                message: "a field is still being written".into(),
            })));
        }
        if !opts.flexible {
            if let Some(expected) = self.expected {
                if expected != self.fields {
                    let at = out_position(self.written, self.record, self.fields.min(expected));
                    let e = Error::at(
                        ErrorKind::FieldCount {
                            expected,
                            found: self.fields,
                        },
                        at,
                    );
                    return Err(self.fail(e));
                }
            }
        }
        let lone_empty = self.fields == 1 && self.record_len == 0;
        if lone_empty && opts.quote_style == QuoteStyle::Never && !opts.final_line_ending {
            // Written as nothing, it would vanish at the end of the output.
            let at = out_position(self.written, self.record, 0);
            return Err(self.fail(Error::at(ErrorKind::NeedsQuotes, at)));
        }
        // The whole record, line ending included, within the limit (a
        // zero-field record too), before anything more is written.
        let quotes = if self.deferred_empty {
            2 * opts.quote.len_utf8()
        } else {
            0
        };
        let total = self
            .record_len
            .saturating_add(quotes as u64)
            .saturating_add(opts.line_ending_len() as u64);
        if total > opts.max_record_len as u64 {
            return Err(self.fail(self.limit(crate::Limit::RecordLen, opts.max_record_len)));
        }
        if self.fields == 0 {
            self.pay_pending_ending(out);
        }
        let before = out.len();
        if self.deferred_empty {
            // The only field, and empty: quoted so the record survives.
            opts.push_quote(out);
            opts.push_quote(out);
            self.deferred_empty = false;
        }
        if !opts.flexible && self.expected.is_none() {
            self.expected = Some(self.fields);
        }
        if opts.final_line_ending {
            opts.push_line_ending(out);
        } else {
            self.pending_ending = true;
        }
        self.count(out, before);
        self.fields = 0;
        self.record_len = 0;
        self.record += 1;
        Ok(())
    }

    /// Writes a whole record.
    pub(crate) fn record<I, T>(&mut self, out: &mut Vec<u8>, fields: I) -> Result<()>
    where
        I: IntoIterator<Item = T>,
        T: AsRef<[u8]>,
    {
        for f in fields {
            self.field(out, f.as_ref())?;
        }
        self.end_record(out)
    }

    /// The most bytes the next field of the current record may have.
    #[cfg(feature = "serde")]
    pub(crate) fn record_room(&self) -> usize {
        let used = usize::try_from(self.record_len).unwrap_or(usize::MAX);
        self.opts.max_record_len.saturating_sub(used)
    }

    /// Bytes written so far.
    pub(crate) fn written(&self) -> u64 {
        self.written
    }

    /// Whether a record is open (fields written but not ended).
    #[cfg(feature = "serde")]
    pub(crate) fn in_record(&self) -> bool {
        self.fields > 0
    }

    /// Whether a field or record has been started.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn in_field_or_record(&self) -> bool {
        self.fields > 0 || self.job.is_some()
    }
}
