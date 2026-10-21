//! Decoding and encoding options.

use alloc::string::String;

/// How strictly encoded-words are checked when decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Strictness {
    /// Words are recognised only where RFC 2047 §6.1 says (see
    /// [`Context`]), and every recognised word must be valid: errors carry
    /// its position. Only linear white space (SPACE, TAB, CRLF followed by
    /// SPACE or TAB) separates words.
    #[default]
    Strict,
    /// Anything shaped like an encoded-word (`=?…?…?…?=`, no white space)
    /// in a place the [`Context`] allows is decoded, even when it is not
    /// separated from adjacent text; malformed encoded-words, and words in
    /// unknown charsets, are left in the output as they are (RFC 2047
    /// §6.3); octets invalid in the charset become U+FFFD (the charset
    /// backend's lenient mode); invalid UTF-8 in the header text becomes
    /// U+FFFD; a bare CR or LF counts as white space.
    Lenient,
}

/// Where encoded-words may be recognised when decoding (RFC 2047 §5,
/// §6.1).
///
/// RFC 2047 allows encoded-words in exactly three places: in place of
/// `text` in unstructured fields, within comments of structured fields,
/// and as words of a phrase. The decoder needs to know which of these the
/// input is; it does not parse the grammar of every header field.
/// [`Context::for_field`] picks the context from the field name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Context {
    /// An unstructured field body (`*text`: Subject, Comments, `X-`
    /// fields, …). §6.1 (1): a word is recognised only as a whole run of
    /// printable characters between linear white space (or the ends of the
    /// input), so `(=?…?=)` and `a=?…?=` stay as they are (§8). Parentheses
    /// and quotes are ordinary characters.
    #[default]
    Unstructured,
    /// A structured field body that this crate does not parse further
    /// (Content-Type, Content-Disposition, Message-ID, Date, …): words are
    /// recognised only inside comments (§5 (2), §6.1 (3)); quoted strings,
    /// domain literals and everything else, including MIME parameters
    /// (§5), are left alone. Comments nest and may contain quoted-pairs
    /// (RFC 5322 §3.2.2). Within a comment a word must be separated from
    /// other comment text by linear white space, but may touch the
    /// parentheses.
    Structured,
    /// An address-list or mailbox-list field body (From, Sender,
    /// Reply-To, To, Cc, Bcc, Resent-*; RFC 5322 §3.4): the display names
    /// of mailboxes (the words before `<`) and group names (before `:`)
    /// are phrases (§5 (3)), and comments are recognised as in
    /// [`Context::Structured`]. Addresses (`addr-spec`, the part in angle
    /// brackets) and quoted strings are never decoded (§5).
    AddressList,
    /// A phrase on its own (a display name already split from its address,
    /// the phrases of a Keywords field): every atom is a candidate word
    /// (§5 (3), §6.1 (2)); comments are recognised as in
    /// [`Context::Structured`]; quoted strings are left alone. In strict
    /// mode a word in a phrase must be separated from adjacent words and
    /// specials by linear white space.
    Phrase,
    /// A field in which encoded-words never appear (Received, §5: "An
    /// 'encoded-word' MUST NOT be used in a Received header field"):
    /// nothing is decoded (the text is still unfolded if asked).
    Literal,
}

impl Context {
    /// The context of a header field body, by field name (ASCII
    /// case-insensitive, RFC 5322 §1.2.2):
    ///
    /// - [`Context::AddressList`]: From, Sender, Reply-To, To, Cc, Bcc and
    ///   their Resent- forms (RFC 5322 §3.6.2, §3.6.3, §3.6.6).
    /// - [`Context::Phrase`]: Keywords (§3.6.5).
    /// - [`Context::Literal`]: Received (RFC 2047 §5).
    /// - [`Context::Structured`]: Date, Resent-Date, Message-ID,
    ///   Resent-Message-ID, In-Reply-To, References, Return-Path (RFC 5322
    ///   §3.6), MIME-Version, Content-Type, Content-Transfer-Encoding,
    ///   Content-ID (RFC 2045), Content-Disposition (RFC 2183),
    ///   Content-Language (RFC 3282), Content-Location (RFC 2557).
    /// - [`Context::Unstructured`]: everything else: Subject, Comments,
    ///   Content-Description (RFC 2045 §8), `X-` fields and other optional
    ///   fields, which RFC 5322 §3.6.8 defines as `unstructured`.
    ///
    /// ```
    /// use utilify_rfc2047::Context;
    ///
    /// assert_eq!(Context::for_field("subject"), Context::Unstructured);
    /// assert_eq!(Context::for_field("Reply-To"), Context::AddressList);
    /// assert_eq!(Context::for_field("Content-Type"), Context::Structured);
    /// assert_eq!(Context::for_field("Received"), Context::Literal);
    /// ```
    #[must_use]
    pub fn for_field(name: &str) -> Context {
        const ADDRESS: [&str; 11] = [
            "from",
            "sender",
            "reply-to",
            "to",
            "cc",
            "bcc",
            "resent-from",
            "resent-sender",
            "resent-to",
            "resent-cc",
            "resent-bcc",
        ];
        const STRUCTURED: [&str; 14] = [
            "date",
            "resent-date",
            "message-id",
            "resent-message-id",
            "in-reply-to",
            "references",
            "return-path",
            "mime-version",
            "content-type",
            "content-transfer-encoding",
            "content-id",
            "content-disposition",
            "content-language",
            "content-location",
        ];
        let is = |n: &&str| n.eq_ignore_ascii_case(name);
        if ADDRESS.iter().any(is) {
            Context::AddressList
        } else if STRUCTURED.iter().any(is) {
            Context::Structured
        } else if name.eq_ignore_ascii_case("keywords") {
            Context::Phrase
        } else if name.eq_ignore_ascii_case("received") {
            Context::Literal
        } else {
            Context::Unstructured
        }
    }
}

/// The three places an encoded-word may stand (RFC 2047 §5), which decide
/// the characters its "Q" text may use and, when encoding, which text may
/// stay unencoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Placement {
    /// (1) In place of `text` in an unstructured field: no extra "Q"
    /// restriction.
    #[default]
    Text,
    /// (2) Within a `comment`: "Q" text may not contain `(`, `)` or `\`
    /// (verified erratum 504).
    Comment,
    /// (3) As a `word` of a `phrase`: "Q" text may only use letters,
    /// digits and `! * + - / = _` (with `=` followed by two hex digits,
    /// erratum 5469).
    Phrase,
}

impl Placement {
    /// Whether "Q" encoded-text in this placement may contain `c`.
    pub(crate) fn allows(self, c: u8) -> bool {
        match self {
            Placement::Text => true,
            Placement::Comment => !matches!(c, b'(' | b')' | b'\\'),
            Placement::Phrase => c.is_ascii_alphanumeric() || b"!*+-/=_".contains(&c),
        }
    }
}

/// The two encodings of RFC 2047 §4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Encoding {
    /// "B": base64 (RFC 2047 §4.1, RFC 2045 §6.8).
    B,
    /// "Q": the Quoted-Printable variant of RFC 2047 §4.2.
    #[default]
    Q,
}

impl Encoding {
    /// The letter written in encoded-words (`"B"` or `"Q"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Encoding::B => "B",
            Encoding::Q => "Q",
        }
    }
}

impl core::fmt::Display for Encoding {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl core::str::FromStr for Encoding {
    type Err = crate::Error;

    /// `B`, `b`, `Q` or `q` (RFC 2047 §4: case-insensitive).
    fn from_str(s: &str) -> Result<Self, crate::Error> {
        match s {
            "B" | "b" => Ok(Encoding::B),
            "Q" | "q" => Ok(Encoding::Q),
            _ => Err(crate::Error::new(crate::ErrorKind::UnknownEncoding, 0)),
        }
    }
}

/// Options for decoding ([`Decoder`](crate::Decoder),
/// [`decode_with`](crate::decode_with), [`tokens`](crate::tokens)).
///
/// ```
/// use utilify_rfc2047::{Context, DecodeOptions, Strictness};
///
/// let opts = DecodeOptions::LENIENT.with_context(Context::AddressList);
/// assert_eq!(opts.strictness(), Strictness::Lenient);
/// assert!(opts.join_adjacent());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DecodeOptions {
    strictness: Strictness,
    context: Context,
    unfold: bool,
    max_word_length: Option<usize>,
    join_adjacent: bool,
}

impl DecodeOptions {
    /// Strict RFC 2047, unstructured field, unfolding, 75-character limit
    /// (§2), every word decoded on its own (§5).
    pub const STRICT: Self = Self {
        strictness: Strictness::Strict,
        context: Context::Unstructured,
        unfold: true,
        max_word_length: Some(75),
        join_adjacent: false,
    };

    /// Lenient decoding, unstructured field, unfolding, no length limit,
    /// adjacent words in the same charset joined
    /// ([`DecodeOptions::with_join_adjacent`]).
    pub const LENIENT: Self = Self {
        strictness: Strictness::Lenient,
        context: Context::Unstructured,
        unfold: true,
        max_word_length: None,
        join_adjacent: true,
    };

    /// Same as [`DecodeOptions::STRICT`].
    #[must_use]
    pub const fn new() -> Self {
        Self::STRICT
    }

    /// Sets the strictness (does not change the other settings).
    #[must_use]
    pub const fn with_strictness(mut self, strictness: Strictness) -> Self {
        self.strictness = strictness;
        self
    }

    /// Sets where encoded-words may be recognised (default
    /// [`Context::Unstructured`]).
    #[must_use]
    pub const fn with_context(mut self, context: Context) -> Self {
        self.context = context;
        self
    }

    /// Whether to unfold the text (RFC 5322 §2.2.3: remove each CRLF that
    /// is followed by SPACE or TAB; in lenient mode also a bare LF). On by
    /// default. White space between adjacent encoded-words is dropped
    /// either way (RFC 2047 §6.2).
    #[must_use]
    pub const fn with_unfold(mut self, unfold: bool) -> Self {
        self.unfold = unfold;
        self
    }

    /// Sets the maximum encoded-word length (`None`: no limit). RFC 2047 §2
    /// allows 75 characters.
    #[must_use]
    pub const fn with_max_word_length(mut self, max: Option<usize>) -> Self {
        self.max_word_length = max;
        self
    }

    /// Whether to recover characters a sender split across adjacent
    /// encoded-words, which RFC 2047 §5 forbids ("A multi-octet character
    /// may not be split across adjacent 'encoded-word's"). Every word that
    /// decodes on its own is decoded on its own (words are self-contained,
    /// §5). Only a word whose octets are invalid alone is joined with the
    /// following adjacent words (separated only by linear white space, up
    /// to four words in all) in the same charset and language, when such a
    /// word is invalid alone too or the joined octets are valid, and only
    /// in charsets the backend allows
    /// ([`CharsetDecoder::can_join`](crate::CharsetDecoder::can_join): not
    /// for byte-order-mark or code-switching charsets). Off in
    /// [`DecodeOptions::STRICT`], on in [`DecodeOptions::LENIENT`].
    #[must_use]
    pub const fn with_join_adjacent(mut self, join: bool) -> Self {
        self.join_adjacent = join;
        self
    }

    /// The strictness.
    #[must_use]
    pub const fn strictness(&self) -> Strictness {
        self.strictness
    }

    /// The context.
    #[must_use]
    pub const fn context(&self) -> Context {
        self.context
    }

    /// Whether the text is unfolded.
    #[must_use]
    pub const fn unfold(&self) -> bool {
        self.unfold
    }

    /// The maximum encoded-word length.
    #[must_use]
    pub const fn max_word_length(&self) -> Option<usize> {
        self.max_word_length
    }

    /// Whether adjacent words in the same charset are joined.
    #[must_use]
    pub const fn join_adjacent(&self) -> bool {
        self.join_adjacent
    }

    pub(crate) const fn is_strict(&self) -> bool {
        matches!(self.strictness, Strictness::Strict)
    }
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self::STRICT
    }
}

/// The longest encoded-word [`EncodeOptions::with_max_word_length`]
/// accepts: RFC 5322 §2.1.1 limits a line to 998 characters, and a folded
/// continuation line starts with a space.
pub const MAX_WORD_LENGTH: usize = 997;

/// The longest line [`EncodeOptions::with_line_length`] accepts (RFC 5322
/// §2.1.1: "Each line of characters MUST be no more than 998 characters").
pub const MAX_LINE_LENGTH: usize = 998;

/// What the encoder encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum EncodeMode {
    /// Only the runs of text (between SPACE / TAB) that cannot stand as
    /// they are in the [`Placement`], or that contain `=?`; RFC 2047 §5:
    /// "Use of encoded-words to represent strings of purely ASCII
    /// characters is allowed, but discouraged."
    #[default]
    AsNeeded,
    /// The whole text, as one or more encoded-words.
    Always,
}

/// Options for encoding ([`Encoder`](crate::Encoder),
/// [`encode_with`](crate::encode_with)).
///
/// By default only what needs encoding is encoded
/// ([`EncodeMode::AsNeeded`]), as "Q" words for unstructured text, folded
/// so that every line stays within 76 characters (RFC 2047 §2);
/// [`EncodeOptions::with_first_line_offset`] accounts for text before the
/// body on the first line (or use
/// [`Encoder::encode_field`](crate::Encoder::encode_field)).
///
/// ```
/// use utilify_rfc2047::{BasicCharset, EncodeMode, EncodeOptions, Encoder, Encoding};
///
/// let opts = EncodeOptions::new()
///     .with_mode(EncodeMode::Always)
///     .with_language("da");
/// let encoder = Encoder::new(BasicCharset::Iso8859_1).with_options(opts);
/// assert_eq!(encoder.encode("Keld Jørn")?, "=?ISO-8859-1*da?Q?Keld_J=F8rn?=");
///
/// let subject = Encoder::new(BasicCharset::Utf8).encode_field("Subject", &"é".repeat(40))?;
/// assert!(subject.split("\r\n").all(|line| line.len() <= 76));
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EncodeOptions {
    encoding: Encoding,
    mode: EncodeMode,
    placement: Placement,
    language: Option<String>,
    fold: bool,
    line_length: usize,
    first_line_offset: usize,
    max_word_length: usize,
}

impl EncodeOptions {
    /// "Q" encoding, [`EncodeMode::AsNeeded`], [`Placement::Text`], no
    /// language, folded with lines of at most 76 characters, nothing
    /// before the first word, at most 75 characters per word.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            encoding: Encoding::Q,
            mode: EncodeMode::AsNeeded,
            placement: Placement::Text,
            language: None,
            fold: true,
            line_length: 76,
            first_line_offset: 0,
            max_word_length: 75,
        }
    }

    /// Sets the encoding ("Q" by default).
    #[must_use]
    pub const fn with_encoding(mut self, encoding: Encoding) -> Self {
        self.encoding = encoding;
        self
    }

    /// Sets what is encoded ([`EncodeMode::AsNeeded`] by default).
    #[must_use]
    pub const fn with_mode(mut self, mode: EncodeMode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets where the output will stand (RFC 2047 §5), which decides what
    /// may stay unencoded with [`EncodeMode::AsNeeded`]: in
    /// [`Placement::Text`] any printable ASCII run, in
    /// [`Placement::Comment`] runs without `(`, `)` and `\`, in
    /// [`Placement::Phrase`] runs of RFC 5322 `atext`. The "Q" text the
    /// encoder writes is valid in all three.
    #[must_use]
    pub const fn with_placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    /// Adds an RFC 2231 §5 language tag (`charset*language`).
    #[must_use]
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    /// Whether to fold (on by default): lines are kept within
    /// [`EncodeOptions::with_line_length`] by inserting CRLF before white
    /// space and CRLF SPACE between encoded-words. Off: one line of any
    /// length, words of one run separated by a space.
    #[must_use]
    pub const fn with_folding(mut self, fold: bool) -> Self {
        self.fold = fold;
        self
    }

    /// The longest line when folding (76 by default, the RFC 2047 §2 limit
    /// for lines holding encoded-words; at most [`MAX_LINE_LENGTH`]).
    #[must_use]
    pub const fn with_line_length(mut self, length: usize) -> Self {
        self.line_length = if length > MAX_LINE_LENGTH {
            MAX_LINE_LENGTH
        } else {
            length
        };
        self
    }

    /// The number of characters already on the first line before the
    /// encoded text (such as `"Subject: "`, 9). When folding, the first
    /// line is kept within the line length. When not even one character
    /// of a first encoded-word fits and the text has no leading white
    /// space to fold at, encoding fails with
    /// [`ErrorKind::NoRoom`](crate::ErrorKind::NoRoom) (a fold would need
    /// a SPACE the text does not have);
    /// [`Encoder::encode_field`](crate::Encoder::encode_field) instead
    /// folds in place of the space after the colon.
    /// Values above [`MAX_LINE_LENGTH`] are reduced to it. Ignored without
    /// folding.
    #[must_use]
    pub const fn with_first_line_offset(mut self, offset: usize) -> Self {
        self.first_line_offset = if offset > MAX_LINE_LENGTH {
            MAX_LINE_LENGTH
        } else {
            offset
        };
        self
    }

    /// Sets the maximum encoded-word length (RFC 2047 §2: 75, the
    /// default). Values above [`MAX_WORD_LENGTH`] are reduced to it. Words
    /// over 75 characters, and lines over 76, are not RFC 2047 conformant.
    #[must_use]
    pub const fn with_max_word_length(mut self, max: usize) -> Self {
        self.max_word_length = if max > MAX_WORD_LENGTH {
            MAX_WORD_LENGTH
        } else {
            max
        };
        self
    }

    /// The encoding.
    #[must_use]
    pub const fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// The mode.
    #[must_use]
    pub const fn mode(&self) -> EncodeMode {
        self.mode
    }

    /// The placement.
    #[must_use]
    pub const fn placement(&self) -> Placement {
        self.placement
    }

    /// The language tag.
    #[must_use]
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// Whether the output is folded.
    #[must_use]
    pub const fn folding(&self) -> bool {
        self.fold
    }

    /// The line length when folding.
    #[must_use]
    pub const fn line_length(&self) -> usize {
        self.line_length
    }

    /// The first-line offset.
    #[must_use]
    pub const fn first_line_offset(&self) -> usize {
        self.first_line_offset
    }

    /// The maximum encoded-word length.
    #[must_use]
    pub const fn max_word_length(&self) -> usize {
        self.max_word_length
    }
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self::new()
    }
}
