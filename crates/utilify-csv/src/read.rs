//! Reader options and the slice entry points (RFC 4180 §2, with optional
//! relaxations).

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::engine::CharSet;
use crate::error::{Error, Result};
use crate::record::StringRecord;
use crate::slice::SliceReader;

/// How records end.
///
/// RFC 4180 §2 rule 1 and the ABNF use CRLF; §3 ("Encoding considerations")
/// warns that other line breaks are common.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Terminator {
    /// CR LF only (RFC 4180). A bare CR or LF outside quotes is an error.
    CrLf,
    /// CR LF, LF or CR, each ending one record.
    ///
    /// A record ending in a lone CR is delivered once the next byte arrives
    /// (to see whether it is the LF of a CR LF) or the input ends: on a
    /// live stream that last record waits for more input. When that latency
    /// matters, use [`Terminator::CrLf`] or a [`Terminator::Char`].
    Any,
    /// A single custom character. CR and LF are then ordinary data.
    Char(char),
}

/// Options for reading CSV: the dialect, header handling and the record
/// size limit. The default, [`ReadOptions::RFC4180`], is strict RFC 4180.
///
/// | Option | `RFC4180` (default) | `LENIENT` | RFC 4180 |
/// |---|---|---|---|
/// | [`delimiters`](Self::delimiters), [`delimiter_str`](Self::delimiter_str) | `,` | `,` | §2 rule 4 |
/// | [`quote`](Self::quote) | `"` | `"` | §2 rules 5–7 |
/// | [`terminator`](Self::terminator), [`terminator_str`](Self::terminator_str), [`terminators`](Self::terminators), [`terminator_strs`](Self::terminator_strs) | [`Terminator::CrLf`] | [`Terminator::Any`] | §2 rule 1; §3 notes other line breaks |
/// | [`flexible`](Self::flexible) (ragged records) | no: [`ErrorKind::FieldCount`](crate::ErrorKind::FieldCount) | yes | §2 rules 3–4 ("should") |
/// | [`lenient_quotes`](Self::lenient_quotes) | no | yes | relaxes rule 5 and `escaped` |
/// | [`allow_control_chars`](Self::allow_control_chars) | no | yes | the ABNF excludes them |
/// | [`strip_bom`](Self::strip_bom) | yes | yes | a BOM is a signature, not data |
/// | [`ascii_only`](Self::ascii_only) | no | no | the ABNF's `TEXTDATA`; §3 allows other charsets |
/// | [`skip_empty_lines`](Self::skip_empty_lines) | no | no | the ABNF reads an empty line as one empty field |
/// | [`comment`](Self::comment) | none | none | not in RFC 4180 |
/// | [`has_headers`](Self::has_headers) | yes | yes | §2 rule 3, §3 `header=present` |
/// | [`max_record_len`](Self::max_record_len) | 64 MiB | 64 MiB | not in RFC 4180: bounds a streaming reader's memory |
/// | [`max_fields`](Self::max_fields) | 2²⁰ | 2²⁰ | not in RFC 4180: bounds the per-field bookkeeping |
/// | [`max_skip_len`](Self::max_skip_len) | 64 MiB | 64 MiB | not in RFC 4180: bounds the comments and empty lines skipped before a record |
///
/// ```
/// use utilify_csv::{ReadOptions, Terminator};
///
/// let tsv = ReadOptions::RFC4180.delimiter('\t').terminator(Terminator::Any);
/// assert_eq!(tsv.read("a\tb\n1\t2\n")?, [["a", "b"], ["1", "2"]]);
///
/// // Several alternative delimiters.
/// let multi = ReadOptions::RFC4180.delimiters(&[',', ';']);
/// assert_eq!(multi.read("a;b,c")?, [["a", "b", "c"]]);
///
/// // Comment lines.
/// let commented = ReadOptions::RFC4180.comment(Some('#'));
/// assert_eq!(commented.read("# generated\r\na,b\r\n")?, [["a", "b"]]);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
///
/// # Separator strings
///
/// A field delimiter or record terminator of two or more characters
/// ([`delimiter_str`](Self::delimiter_str), [`terminator_str`](Self::terminator_str);
/// not in RFC 4180) is matched as a whole, outside quoted fields:
///
/// - Reading left to right, a field (or record) ends where the first
///   complete separator starts; the characters of a partial match that
///   fails are field data. With `||`, `a|b||c` is `a|b` and `c`, and
///   `a|||b` is `a` and `|b`.
/// - At most one separator can start at any character: neither the quote
///   nor the comment character occurs in a separator string, and a
///   delimiter string and a terminator string do not contain one another
///   ([`validate`](Self::validate)). With a terminator string, CR and LF
///   are ordinary data, as with [`Terminator::Char`].
/// - Inside a quoted field separators are data, and their characters are
///   allowed there as the ABNF allows `COMMA` (they are exempt from the
///   control-character rule). After a closing quote only a whole
///   separator or the end of the input may follow, unless
///   [`lenient_quotes`](Self::lenient_quotes).
/// - A comment line ends at the first terminator string.
/// - Positions are those of the input: an error about a separator (too
///   many fields, say) is at its first character.
///
/// [`WriteOptions::delimiter_str`](crate::WriteOptions::delimiter_str) and
/// [`WriteOptions::line_ending_str`](crate::WriteOptions::line_ending_str)
/// write what this reads back, quoting a field wherever a separator could
/// be read inside it ([`QuoteStyle::Necessary`](crate::QuoteStyle::Necessary)).
///
/// Cost: each reader prepares the strings once, in O(m log m) time and
/// O(m) memory for `m` characters of separators; it holds the characters
/// of a partial match (at most the longest string's, 40 bytes each with
/// their positions), and each input character costs amortised O(1) more
/// (O(log k) for a step among `k` strings that share a prefix), so reading
/// stays O(n log k + m log m), O(n + m) for one or two strings.
///
/// # Terminator sets
///
/// [`terminators`](Self::terminators) and
/// [`terminator_strs`](Self::terminator_strs) (not in RFC 4180) end a
/// record at any of several terminators, outside quoted fields:
///
/// - Each terminator ends one record. Two in a row end two, the second an
///   empty record (one empty field, or nothing with
///   [`skip_empty_lines`](Self::skip_empty_lines)), whether they are the
///   same or different: with `\n` and `;`, `a;\nb` is `a`, an empty
///   record and `b`.
/// - The one exception is CR LF when the set holds both CR and LF: it is
///   one line break, as with [`Terminator::Any`] (a set of CR and LF only
///   is [`Terminator::Any`]). LF CR is two. A record ending in a CR is
///   then delivered once the next byte shows whether it is an LF (or the
///   input ends). A set holding only one of CR and LF reads the other as
///   data, as [`Terminator::Char`] does; so does a set without either.
/// - Strings of two or more characters follow the rules of
///   [separator strings](#separator-strings); the string `"\r\n"` among
///   them matches CR LF only, leaving a lone CR or LF as data.
/// - A comment line ends at its first terminator (CR LF being one, as
///   above).
/// - No member may contain the quote, the comment character, a
///   single-character delimiter or (while a BOM is stripped) U+FEFF; no
///   terminator character occurs in a terminator string or a delimiter
///   string; and no two strings among the terminator strings and the
///   delimiter string contain one another
///   ([`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions)).
///
/// The set is kept sorted and without repeats. Each reader prepares its
/// characters as it does [`delimiters`](Self::delimiters) (a bitmap for
/// ASCII, a sorted list for the rest): testing a character is O(1) for
/// ASCII and O(log k) otherwise, so reading stays linear. The
/// single-terminator options do not pay for sets.
///
/// ```
/// use utilify_csv::ReadOptions;
///
/// let opts = ReadOptions::RFC4180.terminators(&['\r', '\n', ';']).flexible(true);
/// // CR LF is one break; LF CR and ";\n" are two.
/// assert_eq!(
///     opts.read("a\r\nb\n\rc;\nd")?,
///     [vec!["a"], vec!["b"], vec![""], vec!["c"], vec![""], vec!["d"]]
/// );
/// assert_eq!(opts.clone().skip_empty_lines(true).read("a;\nb")?, [["a"], ["b"]]);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct ReadOptions {
    pub(crate) delimiters: Cow<'static, [char]>,
    pub(crate) quote: Option<char>,
    pub(crate) terminator: Terminator,
    pub(crate) comment: Option<char>,
    pub(crate) flexible: bool,
    pub(crate) lenient_quotes: bool,
    pub(crate) allow_control_chars: bool,
    pub(crate) strip_bom: bool,
    pub(crate) ascii_only: bool,
    pub(crate) skip_empty_lines: bool,
    pub(crate) has_headers: bool,
    pub(crate) max_record_len: usize,
    pub(crate) max_fields: usize,
    pub(crate) max_skip_len: usize,
    /// A field delimiter of two or more characters ([`ReadOptions::delimiter_str`]);
    /// `delimiters` is then empty.
    pub(crate) delimiter_str: Option<Cow<'static, str>>,
    /// A record terminator of two or more characters (or an empty one,
    /// which [`ReadOptions::validate`] refuses) overriding `terminator`
    /// while `terminator_is_str` (so that the `const`
    /// [`ReadOptions::terminator`] can turn it off without dropping it).
    pub(crate) terminator_str: Option<Cow<'static, str>>,
    pub(crate) terminator_is_str: bool,
    /// A set of record terminators ([`ReadOptions::terminators`],
    /// [`ReadOptions::terminator_strs`]): its characters and its strings of
    /// two or more characters, each sorted and without repeats, overriding
    /// `terminator` while `terminator_is_set`.
    pub(crate) terminator_set_chars: Vec<char>,
    pub(crate) terminator_set_strs: Vec<String>,
    pub(crate) terminator_is_set: bool,
}

impl ReadOptions {
    /// Every setting in effect (an inactive terminator string left out),
    /// for equality and hashing.
    #[allow(clippy::type_complexity)]
    fn key(
        &self,
    ) -> (
        (&[char], Option<char>, Terminator, Option<char>),
        (bool, bool, bool, bool, bool, bool, bool),
        (usize, usize, usize),
        (Option<&str>, Option<&str>),
        Option<(&[char], &[String])>,
    ) {
        (
            (&self.delimiters, self.quote, self.terminator, self.comment),
            (
                self.flexible,
                self.lenient_quotes,
                self.allow_control_chars,
                self.strip_bom,
                self.ascii_only,
                self.skip_empty_lines,
                self.has_headers,
            ),
            (self.max_record_len, self.max_fields, self.max_skip_len),
            (self.delimiter_string(), self.terminator_string()),
            self.terminator_set_parts(),
        )
    }
}

impl PartialEq for ReadOptions {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for ReadOptions {}

impl core::hash::Hash for ReadOptions {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl Default for ReadOptions {
    fn default() -> Self {
        ReadOptions::RFC4180
    }
}

/// The default [`ReadOptions::max_record_len`]: 64 MiB.
pub const DEFAULT_MAX_RECORD_LEN: usize = 64 << 20;

/// The default [`ReadOptions::max_skip_len`]: 64 MiB.
pub const DEFAULT_MAX_SKIP_LEN: usize = 64 << 20;

/// The default [`ReadOptions::max_fields`]: 2²⁰ (1 048 576) fields.
pub const DEFAULT_MAX_FIELDS: usize = 1 << 20;

impl ReadOptions {
    /// Strict RFC 4180: comma, double quote, CRLF, equal field counts, no
    /// control characters in fields, a header record.
    pub const RFC4180: ReadOptions = ReadOptions {
        delimiters: Cow::Borrowed(&[',']),
        quote: Some('"'),
        terminator: Terminator::CrLf,
        comment: None,
        flexible: false,
        lenient_quotes: false,
        allow_control_chars: false,
        strip_bom: true,
        ascii_only: false,
        skip_empty_lines: false,
        has_headers: true,
        max_record_len: DEFAULT_MAX_RECORD_LEN,
        max_fields: DEFAULT_MAX_FIELDS,
        max_skip_len: DEFAULT_MAX_SKIP_LEN,
        delimiter_str: None,
        terminator_str: None,
        terminator_is_str: false,
        terminator_set_chars: Vec::new(),
        terminator_set_strs: Vec::new(),
        terminator_is_set: false,
    };

    /// The common relaxations: any line break, ragged records, lenient
    /// quotes and control characters. Reads all UTF-8 text without error
    /// (within [`max_record_len`](Self::max_record_len)).
    pub const LENIENT: ReadOptions = ReadOptions {
        delimiters: Cow::Borrowed(&[',']),
        quote: Some('"'),
        terminator: Terminator::Any,
        comment: None,
        flexible: true,
        lenient_quotes: true,
        allow_control_chars: true,
        strip_bom: true,
        ascii_only: false,
        skip_empty_lines: false,
        has_headers: true,
        max_record_len: DEFAULT_MAX_RECORD_LEN,
        max_fields: DEFAULT_MAX_FIELDS,
        max_skip_len: DEFAULT_MAX_SKIP_LEN,
        delimiter_str: None,
        terminator_str: None,
        terminator_is_str: false,
        terminator_set_chars: Vec::new(),
        terminator_set_strs: Vec::new(),
        terminator_is_set: false,
    };

    /// Uses `c` as the only field delimiter.
    #[must_use]
    pub fn delimiter(mut self, c: char) -> Self {
        self.delimiters = Cow::Owned(alloc::vec![c]);
        self.delimiter_str = None;
        self
    }

    /// Uses each of `chars` as an alternative field delimiter. An empty list
    /// gives one field per record; repeats are harmless.
    ///
    /// The list is kept as given. Each reader prepares it once, in
    /// O(d log d) for `d` characters: ASCII delimiters go into a bitmap, and
    /// the others into a sorted list without repeats. Testing a character
    /// then costs O(1) for ASCII text and O(log d) otherwise (at most 21
    /// steps, the number of Unicode scalar values being below 2²¹), so
    /// reading is O(n) whatever the list's length.
    #[must_use]
    pub fn delimiters(mut self, chars: &[char]) -> Self {
        self.delimiters = Cow::Owned(chars.to_vec());
        self.delimiter_str = None;
        self
    }

    /// Uses the string `s` as the only field delimiter: `"||"`, `"; "`,
    /// `"<sep>"`. Not in RFC 4180 (§2 rule 4 uses a comma); it replaces
    /// any delimiter set before, and [`delimiter`](Self::delimiter) or
    /// [`delimiters`](Self::delimiters) replace it.
    ///
    /// A one-character string is [`delimiter`](Self::delimiter) with that
    /// character, and an empty one is `delimiters(&[])` (one field per
    /// record). A longer string is matched as a whole: see
    /// [Separator strings](#separator-strings).
    ///
    /// ```
    /// use utilify_csv::ReadOptions;
    ///
    /// let opts = ReadOptions::RFC4180.delimiter_str("||");
    /// assert_eq!(opts.read("a||\"b||c\"||d|e\r\n")?, [["a", "b||c", "d|e"]]);
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[must_use]
    pub fn delimiter_str(mut self, s: &str) -> Self {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (None, _) => return self.delimiters(&[]),
            (Some(c), None) => return self.delimiter(c),
            _ => {}
        }
        self.delimiters = Cow::Borrowed(&[]);
        self.delimiter_str = Some(Cow::Owned(String::from(s)));
        self
    }

    /// Ends records with the string `s`: `";;"`, `"\n\n"`, `"<eor>"`.
    /// Not in RFC 4180 (§2 rule 1 uses CRLF); it replaces the
    /// [`terminator`](Self::terminator), and a later
    /// [`terminator`](Self::terminator) replaces it.
    ///
    /// `"\r\n"` is [`Terminator::CrLf`] and a one-character string is
    /// [`Terminator::Char`]. A longer string is matched as a whole (CR and
    /// LF are then ordinary data, as with [`Terminator::Char`]): see
    /// [Separator strings](#separator-strings). An empty string is
    /// [`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions).
    ///
    /// ```
    /// use utilify_csv::ReadOptions;
    ///
    /// let opts = ReadOptions::RFC4180.delimiter_str("||").terminator_str(";;");
    /// assert_eq!(opts.read("a||b;;c||\"d;;\";;")?, [["a", "b"], ["c", "d;;"]]);
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[must_use]
    pub fn terminator_str(mut self, s: &str) -> Self {
        let mut chars = s.chars();
        if s == "\r\n" {
            return self.terminator(Terminator::CrLf);
        }
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return self.terminator(Terminator::Char(c));
        }
        self.terminator_str = Some(Cow::Owned(String::from(s)));
        self.terminator_is_str = true;
        self.terminator_is_set = false;
        self
    }

    /// Ends records at any of `chars` (outside quoted fields): `&['\n',
    /// ';']`, `&['\r', '\n', '\u{1e}']`. Not in RFC 4180 (§2 rule 1 uses
    /// CRLF); it replaces the [`terminator`](Self::terminator) or
    /// [`terminator_str`](Self::terminator_str), and either of them
    /// replaces it. See [Terminator sets](#terminator-sets) for how
    /// consecutive terminators read.
    ///
    /// Repeats are harmless and the order does not matter. One character
    /// is [`Terminator::Char`], CR with LF is [`Terminator::Any`], and an
    /// empty list is [`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions).
    ///
    /// ```
    /// use utilify_csv::ReadOptions;
    ///
    /// let opts = ReadOptions::RFC4180.terminators(&['\r', '\n', ';']);
    /// assert_eq!(
    ///     opts.read("a,b\r\nc,d;e,f\n")?,
    ///     [["a", "b"], ["c", "d"], ["e", "f"]]
    /// );
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[must_use]
    pub fn terminators(self, chars: &[char]) -> Self {
        self.terminator_set(chars.to_vec(), Vec::new())
    }

    /// Ends records at any of `terms` (outside quoted fields), each a
    /// character or a string matched as a whole: `&["\n", "<eor>"]`.
    /// Not in RFC 4180; it replaces the [`terminator`](Self::terminator)
    /// or [`terminator_str`](Self::terminator_str), and either of them
    /// replaces it. See [Terminator sets](#terminator-sets).
    ///
    /// A one-character string is a character of the set, as with
    /// [`terminators`](Self::terminators); a longer one follows the rules
    /// of [separator strings](#separator-strings). Repeats are harmless
    /// and the order does not matter. A set of one member is
    /// [`terminators`](Self::terminators) or
    /// [`terminator_str`](Self::terminator_str) with it. An empty list or
    /// an empty string is [`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions).
    ///
    /// ```
    /// use utilify_csv::ReadOptions;
    ///
    /// let opts = ReadOptions::RFC4180.terminator_strs(&["\n", "<eor>"]);
    /// assert_eq!(opts.read("a,b<eor>c,d\n")?, [["a", "b"], ["c", "d"]]);
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[must_use]
    pub fn terminator_strs(self, terms: &[&str]) -> Self {
        let mut chars = Vec::new();
        let mut strs = Vec::new();
        for &s in terms {
            let mut it = s.chars();
            match (it.next(), it.next()) {
                (Some(c), None) => chars.push(c),
                _ => strs.push(String::from(s)),
            }
        }
        self.terminator_set(chars, strs)
    }

    /// Sorts and deduplicates a terminator set, O(k log k) comparisons for
    /// `k` members, and turns a set of one member (or of CR and LF) into
    /// the equivalent single terminator.
    fn terminator_set(mut self, mut chars: Vec<char>, mut strs: Vec<String>) -> Self {
        chars.sort_unstable();
        chars.dedup();
        strs.sort_unstable();
        strs.dedup();
        match (chars.as_slice(), strs.as_slice()) {
            (&[c], []) => return self.terminator(Terminator::Char(c)),
            (['\n', '\r'], []) => return self.terminator(Terminator::Any),
            ([], [s]) => return self.terminator_str(s),
            _ => {}
        }
        chars.shrink_to_fit();
        strs.shrink_to_fit();
        self.terminator_set_chars = chars;
        self.terminator_set_strs = strs;
        self.terminator_is_set = true;
        self.terminator_is_str = false;
        self
    }

    /// The quote character (`None` turns quoting off: quote characters are
    /// then ordinary data).
    #[must_use]
    pub const fn quote(mut self, quote: Option<char>) -> Self {
        self.quote = quote;
        self
    }

    /// How records end.
    #[must_use]
    pub const fn terminator(mut self, terminator: Terminator) -> Self {
        self.terminator = terminator;
        self.terminator_is_str = false;
        self.terminator_is_set = false;
        self
    }

    /// A line whose first character is `comment` is skipped up to and
    /// including its record terminator: it is not a record, nothing in it
    /// is data, and the character rules do not apply to it. Only the start
    /// of a record counts (a comment character elsewhere is data). Off by
    /// default: RFC 4180 has no comments. The comment character cannot be
    /// a delimiter, the quote or part of the terminator
    /// ([`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions)).
    #[must_use]
    pub const fn comment(mut self, comment: Option<char>) -> Self {
        self.comment = comment;
        self
    }

    /// Allows records with different numbers of fields. When off, every
    /// record must have as many fields as the first one (RFC 4180 §2 rules 3
    /// and 4 say they "should").
    #[must_use]
    pub const fn flexible(mut self, yes: bool) -> Self {
        self.flexible = yes;
        self
    }

    /// Lenient quotes: a quote inside an unquoted field is data, text after a
    /// closing quote is appended to the field (later quotes in it are data),
    /// and a quoted field still open at the end of the input ends there.
    #[must_use]
    pub const fn lenient_quotes(mut self, yes: bool) -> Self {
        self.lenient_quotes = yes;
        self
    }

    /// Skips a leading byte order mark (U+FEFF). On by default: a BOM is an
    /// encoding signature, not data. While on, U+FEFF cannot be a
    /// delimiter, the quote, the comment character or the terminator
    /// ([`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions)):
    /// stripping it would silently drop a structural character.
    #[must_use]
    pub const fn strip_bom(mut self, yes: bool) -> Self {
        self.strip_bom = yes;
        self
    }

    /// Allows control characters in field data: U+0000–U+001F other than
    /// CR and LF (TAB among them), and U+007F. RFC 4180's ABNF excludes them
    /// from `TEXTDATA` and from quoted fields, so this is off by default and
    /// they are [`ErrorKind::InvalidCharacter`](crate::ErrorKind::InvalidCharacter).
    /// CR and LF are governed by the [`Terminator`], and a control
    /// character used as a delimiter, quote or terminator is structural,
    /// not data (it is also allowed inside quoted fields, as the ABNF
    /// allows `COMMA`).
    #[must_use]
    pub const fn allow_control_chars(mut self, yes: bool) -> Self {
        self.allow_control_chars = yes;
        self
    }

    /// Rejects field data above U+007F
    /// ([`ErrorKind::InvalidCharacter`](crate::ErrorKind::InvalidCharacter),
    /// or [`ErrorKind::InvalidByte`](crate::ErrorKind::InvalidByte) for a
    /// byte that is not UTF-8 in a byte read). With the default
    /// control-character rule this restricts fields to the ABNF's
    /// `TEXTDATA` (printable US-ASCII, `%x20-7E`), plus CR, LF and the
    /// delimiter inside quoted fields, as in RFC 4180 §2. Off by default
    /// because RFC 4180 §3 allows other character sets through the
    /// `charset` parameter.
    ///
    /// The check applies to every character that ends up in a field,
    /// including a non-ASCII delimiter, quote or terminator inside a quoted
    /// field, a doubled quote and (with lenient quotes) a stray one. Used
    /// structurally (separating fields, enclosing them, ending records) a
    /// non-ASCII delimiter, quote or terminator is allowed: it is not data.
    #[must_use]
    pub const fn ascii_only(mut self, yes: bool) -> Self {
        self.ascii_only = yes;
        self
    }

    /// Skips empty lines. When off, an empty line is a record with one empty
    /// field, as the ABNF reads it.
    #[must_use]
    pub const fn skip_empty_lines(mut self, yes: bool) -> Self {
        self.skip_empty_lines = yes;
        self
    }

    /// Whether the first record is a header (RFC 4180 §2 rule 3 and the §3
    /// `header` parameter). On by default. It affects the streaming
    /// readers (`Reader`, [`SliceReader`], the async
    /// readers), which return it from `headers()` instead of as a record,
    /// and deserialization, which maps it to struct fields by name.
    /// [`read`](Self::read), [`read_bytes`](Self::read_bytes) and the JSON
    /// conversions return every record, the header included.
    #[must_use]
    pub const fn has_headers(mut self, yes: bool) -> Self {
        self.has_headers = yes;
        self
    }

    /// The longest record, in bytes of input (its terminator included),
    /// any reader accepts; beyond it reading fails with
    /// [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded) and
    /// [`Limit::RecordLen`](crate::Limit::RecordLen). Default 64 MiB
    /// ([`DEFAULT_MAX_RECORD_LEN`]).
    ///
    /// Not in RFC 4180: it bounds the memory of the streaming readers,
    /// which hold one record at a time (its text, and 8 bytes per field,
    /// fields being at most one per input byte). Comment lines and skipped
    /// empty lines are not records and are never held.
    #[must_use]
    pub const fn max_record_len(mut self, max: usize) -> Self {
        self.max_record_len = max;
        self
    }

    /// The most fields one record may have; one more is
    /// [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded) with
    /// [`Limit::Fields`](crate::Limit::Fields), at the delimiter that would
    /// start it. Default 2²⁰ ([`DEFAULT_MAX_FIELDS`]). Every record has
    /// at least one field, so `0` is
    /// [`ErrorKind::InvalidOptions`](crate::ErrorKind::InvalidOptions).
    ///
    /// Not in RFC 4180. Each field costs its record 8 bytes of bookkeeping
    /// besides its text (and the slice reader 16 more), so a record of
    /// delimiters only (`,,,,…`) holds about 8 bytes per input byte; this
    /// bounds that part separately from
    /// [`max_record_len`](Self::max_record_len).
    #[must_use]
    pub const fn max_fields(mut self, max: usize) -> Self {
        self.max_fields = max;
        self
    }

    /// The most input, in bytes, a reader skips before a record (comment
    /// lines and, with [`skip_empty_lines`](Self::skip_empty_lines),
    /// empty lines; counted from the previous record); beyond it reading
    /// fails with [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded)
    /// and [`Limit::SkipLen`](crate::Limit::SkipLen). Default 64 MiB
    /// ([`DEFAULT_MAX_SKIP_LEN`]). Skipped input is never held, but it is
    /// work: with [`max_record_len`](Self::max_record_len) this bounds what
    /// one record's read consumes (the codec's per-call work, for one).
    #[must_use]
    pub const fn max_skip_len(mut self, max: usize) -> Self {
        self.max_skip_len = max;
        self
    }

    /// The single-character field delimiters (empty while a
    /// [`delimiter_str`](Self::delimiter_str) of two or more characters is
    /// set).
    #[must_use]
    pub fn delimiter_chars(&self) -> &[char] {
        &self.delimiters
    }

    /// The field delimiter set with [`delimiter_str`](Self::delimiter_str),
    /// if it has two or more characters.
    #[must_use]
    pub fn delimiter_string(&self) -> Option<&str> {
        self.delimiter_str.as_deref()
    }

    /// The record terminator set with [`terminator_str`](Self::terminator_str),
    /// if it is not one of the [`Terminator`] forms; it then overrides
    /// [`record_terminator`](Self::record_terminator).
    #[must_use]
    pub fn terminator_string(&self) -> Option<&str> {
        if self.terminator_is_str {
            self.terminator_str.as_deref()
        } else {
            None
        }
    }

    /// The characters of the [terminator set](#terminator-sets) in effect,
    /// sorted and without repeats; empty when there is none (a set of one
    /// member, or of CR and LF only, is a [`Terminator`] or a
    /// [`terminator_string`](Self::terminator_string)).
    #[must_use]
    pub fn terminator_set_chars(&self) -> &[char] {
        if self.terminator_is_set {
            &self.terminator_set_chars
        } else {
            &[]
        }
    }

    /// The strings (of two or more characters) of the
    /// [terminator set](#terminator-sets) in effect, sorted and without
    /// repeats; empty when there is none.
    #[must_use]
    pub fn terminator_set_strings(&self) -> &[String] {
        if self.terminator_is_set {
            &self.terminator_set_strs
        } else {
            &[]
        }
    }

    /// The terminator set, if one is in effect: (characters, strings).
    pub(crate) fn terminator_set_parts(&self) -> Option<(&[char], &[String])> {
        self.terminator_is_set.then_some((
            &self.terminator_set_chars[..],
            &self.terminator_set_strs[..],
        ))
    }

    /// The quote character.
    #[must_use]
    pub const fn quote_char(&self) -> Option<char> {
        self.quote
    }

    /// The record terminator (unused while a
    /// [`terminator_string`](Self::terminator_string) or a
    /// [terminator set](#terminator-sets) is set).
    #[must_use]
    pub const fn record_terminator(&self) -> Terminator {
        self.terminator
    }

    /// The comment character.
    #[must_use]
    pub const fn comment_char(&self) -> Option<char> {
        self.comment
    }

    /// Whether ragged records are allowed.
    #[must_use]
    pub const fn is_flexible(&self) -> bool {
        self.flexible
    }

    /// Whether the first record is a header.
    #[must_use]
    pub const fn headers_present(&self) -> bool {
        self.has_headers
    }

    /// The record size limit.
    #[must_use]
    pub const fn record_len_limit(&self) -> usize {
        self.max_record_len
    }

    /// The field count limit.
    #[must_use]
    pub const fn fields_limit(&self) -> usize {
        self.max_fields
    }

    /// Checks that the options are consistent: the quote, comment and
    /// delimiter characters are distinct and none of them is part of the
    /// record terminator, and (while a BOM is stripped) none is U+FEFF.
    /// For [separator strings](#separator-strings): the terminator string
    /// is not empty; neither the quote nor the comment character (nor,
    /// while a BOM is stripped, U+FEFF) occurs in a separator string; with
    /// a terminator string, no single-character delimiter occurs in it and
    /// a delimiter string and the terminator string do not contain one
    /// another; with a [`Terminator`], a delimiter string holds none of its
    /// characters (CR or LF for [`Terminator::CrLf`] and
    /// [`Terminator::Any`]). For a [terminator set](#terminator-sets): it is
    /// not empty, nor is any string in it, and its members follow the
    /// rules listed there. Every reader checks this when it is created.
    pub fn validate(&self) -> Result<()> {
        let term_str = self.terminator_string();
        let set = self.terminator_set_parts();
        // Every character of the terminator set's members.
        let set_all = set.map(|(chars, strs)| {
            let mut all = chars.to_vec();
            for s in strs {
                all.extend(s.chars());
            }
            CharSet::new(&all)
        });
        let line_break = |c: char| match (&set_all, term_str, self.terminator) {
            (Some(all), _, _) => all.contains(c),
            (None, Some(t), _) => t.contains(c),
            (None, None, Terminator::CrLf | Terminator::Any) => c == '\r' || c == '\n',
            (None, None, Terminator::Char(t)) => c == t,
        };
        if term_str == Some("") {
            return Err(Error::invalid_options("the record terminator is empty"));
        }
        if let Some((chars, strs)) = set {
            if chars.is_empty() && strs.is_empty() {
                return Err(Error::invalid_options("the record terminator set is empty"));
            }
            if strs.iter().any(String::is_empty) {
                return Err(Error::invalid_options("a record terminator is empty"));
            }
            // `chars` is sorted.
            let is_char = |c: char| chars.binary_search(&c).is_ok();
            if strs.iter().any(|s| s.chars().any(is_char)) {
                return Err(Error::invalid_options(
                    "a record terminator string contains a terminator character",
                ));
            }
            if let Some(d) = self.delimiter_string() {
                if d.chars().any(is_char) {
                    return Err(Error::invalid_options(
                        "the delimiter string contains a record terminator",
                    ));
                }
            }
            // At most one separator string may match at any point (see
            // `Separator strings`).
            let mut patterns: Vec<&str> = strs.iter().map(String::as_str).collect();
            patterns.extend(self.delimiter_string());
            if crate::engine::nested(&patterns) {
                return Err(Error::invalid_options(
                    "the record terminator strings and the delimiter string contain one another",
                ));
            }
        }
        if let Some(q) = self.quote {
            if self.delimiters.contains(&q) {
                return Err(Error::invalid_options(
                    "the quote character is also a delimiter",
                ));
            }
            if line_break(q) {
                return Err(Error::invalid_options(
                    "the quote character is also a record terminator",
                ));
            }
        }
        if self.max_fields == 0 {
            return Err(Error::invalid_options("max_fields must be at least 1"));
        }
        if self.delimiters.iter().any(|&c| line_break(c)) {
            return Err(Error::invalid_options(
                "a delimiter is also a record terminator",
            ));
        }
        if let Some(c) = self.comment {
            if self.delimiters.contains(&c) || self.quote == Some(c) || line_break(c) {
                return Err(Error::invalid_options(
                    "the comment character is also a delimiter, the quote or a terminator",
                ));
            }
        }
        let bom = '\u{feff}';
        if self.strip_bom
            && (self.delimiters.contains(&bom)
                || self.quote == Some(bom)
                || self.comment == Some(bom)
                || line_break(bom))
        {
            return Err(Error::invalid_options(
                "U+FEFF is structural while a leading BOM is stripped",
            ));
        }
        if let Some(d) = self.delimiter_string() {
            if self.quote.is_some_and(|q| d.contains(q)) {
                return Err(Error::invalid_options(
                    "the delimiter string contains the quote character",
                ));
            }
            if self.comment.is_some_and(|c| d.contains(c)) {
                return Err(Error::invalid_options(
                    "the delimiter string contains the comment character",
                ));
            }
            if self.strip_bom && d.contains(bom) {
                return Err(Error::invalid_options(
                    "U+FEFF is structural while a leading BOM is stripped",
                ));
            }
            match term_str {
                // Neither may contain the other, so at most one of them
                // matches at any point (see `Separator strings`).
                Some(t) if d.contains(t) || t.contains(d) => {
                    return Err(Error::invalid_options(
                        "the delimiter string and the record terminator contain one another",
                    ));
                }
                Some(_) => {}
                // Checked above.
                None if set.is_some() => {}
                None if d.chars().any(line_break) => {
                    return Err(Error::invalid_options(
                        "the delimiter string contains a record terminator",
                    ));
                }
                None => {}
            }
        }
        Ok(())
    }

    /// Reads CSV text into records of fields: every record, the header
    /// included whatever [`has_headers`](Self::has_headers) says.
    ///
    /// Time O(n + d log d) for `n` bytes and `d` delimiters (the delimiter
    /// list is prepared once per read, see [`delimiters`](Self::delimiters));
    /// preparation scratch O(d): 4 bytes per distinct non-ASCII delimiter,
    /// none for ASCII ones. Memory besides the result: one record buffer
    /// (at most [`max_record_len`](Self::max_record_len) bytes and 8 bytes
    /// per field). The result is O(n): the field text (never more than the
    /// input), a `String` (24 bytes) per field and a `Vec` per record, with
    /// the usual doubling slack; every field takes at least one byte of
    /// input except the last of a record.
    ///
    /// ```
    /// use utilify_csv::{ErrorKind, ReadOptions};
    ///
    /// let rows = ReadOptions::RFC4180.read("a,\"b,\"\"c\"\"\"\r\n1,2\r\n")?;
    /// assert_eq!(rows, [["a", "b,\"c\""], ["1", "2"]]);
    ///
    /// let err = ReadOptions::RFC4180.read("a,b\r\nc,d\"\r\n").unwrap_err();
    /// assert_eq!(err.kind(), &ErrorKind::QuoteInUnquotedField);
    /// let at = err.position().unwrap();
    /// assert_eq!((at.line, at.column, at.byte, at.record), (2, 4, 8, 1));
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    pub fn read(&self, text: &str) -> Result<Vec<Vec<String>>> {
        self.read_impl(text.as_bytes())
    }

    /// Reads UTF-8 bytes; invalid UTF-8 is
    /// [`ErrorKind::InvalidUtf8`](crate::ErrorKind::InvalidUtf8) at its
    /// position. Cost as for [`read`](Self::read).
    pub fn read_bytes(&self, bytes: &[u8]) -> Result<Vec<Vec<String>>> {
        self.read_impl(bytes)
    }

    fn read_impl(&self, bytes: &[u8]) -> Result<Vec<Vec<String>>> {
        let mut records = Vec::new();
        let mut reader = SliceReader::new(bytes, &self.clone().has_headers(false))?;
        let mut record = StringRecord::new();
        while reader.read_record(&mut record)? {
            records.push(record.iter().map(String::from).collect());
        }
        Ok(records)
    }
}

/// Reads RFC 4180 CSV with the default options ([`ReadOptions::RFC4180`]),
/// returning every record (the header included). Time and memory O(n), as
/// for [`ReadOptions::read`] with its single default delimiter.
///
/// ```
/// let rows = utilify_csv::read("name,qty\r\n\"Widget, large\",3\r\n")?;
/// assert_eq!(rows, [["name", "qty"], ["Widget, large", "3"]]);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn read(text: &str) -> Result<Vec<Vec<String>>> {
    ReadOptions::RFC4180.read(text)
}
