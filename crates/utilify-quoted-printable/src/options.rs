//! Encoder and decoder options.

/// How the encoder treats CR and LF octets in its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Mode {
    /// The input is text. A CRLF pair or a bare LF is a line break and is
    /// written as a hard line break (RFC 2045 §6.7 rule 4; accepting bare LF
    /// is the "local newline convention" optimisation that rule 4 permits).
    /// A CR that is not followed by LF is encoded as `=0D`.
    #[default]
    Text,
    /// The input is binary: CR and LF are always encoded as `=0D` and `=0A`
    /// and the output contains only soft line breaks (RFC 2045 §6.7,
    /// "WARNING TO IMPLEMENTORS").
    Binary,
}

/// Line break written to the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum LineEnding {
    /// `\r\n`, the canonical form required by RFC 2045.
    #[default]
    CrLf,
    /// `\n`, a local newline convention.
    Lf,
}

impl LineEnding {
    /// The line break as a string: `"\r\n"` or `"\n"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            LineEnding::CrLf => "\r\n",
            LineEnding::Lf => "\n",
        }
    }
}

/// How the decoder handles input that RFC 2045 calls illegal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Strictness {
    /// Reject anything the RFC 2045 §6.7 grammar does not allow.
    #[default]
    Strict,
    /// Decode anyway, following the robustness advice in RFC 2045 §6.7
    /// (the NOTE listing illegal substrings): lowercase hex digits are
    /// accepted, an invalid `=` sequence is passed through unchanged, and
    /// overlong lines are decoded.
    Lenient,
}

/// Where an RFC 2047 encoded-word written by
/// [`encode_q_with`](crate::encode_q_with) will appear. RFC 2047 §5 allows a
/// different set of literal characters in each place.
///
/// Every placement writes SPACE as `_` (RFC 2047 §4.2 rule 2) and `=`, `?`,
/// `_`, controls and octets above 126 as `=XX` (rules 1 and 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum QPlacement {
    /// RFC 2047 §5 (1): in `*text` of an unstructured header field such as
    /// `Subject`. Every printable ASCII character except `=`, `?` and `_` is
    /// literal.
    Text,
    /// RFC 2047 §5 (2): in a `comment`. As [`QPlacement::Text`], but `(`,
    /// `)` and `\` are encoded too.
    Comment,
    /// RFC 2047 §5 (3): in a `phrase` (for example a display name). Only
    /// letters, digits, `!`, `*`, `+`, `-` and `/` are literal. This is the
    /// most restrictive set, valid in every placement, and the default.
    #[default]
    Phrase,
}

/// Options for [`encode_with`](crate::encode_with) and the streaming
/// encoders.
///
/// ```
/// use utilify_quoted_printable::{EncodeOptions, LineEnding, Mode};
///
/// let options = EncodeOptions::RFC2045
///     .mode(Mode::Binary)
///     .line_length(40)
///     .line_ending(LineEnding::Lf);
/// assert_eq!(options.get_line_length(), 40);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EncodeOptions {
    pub(crate) mode: Mode,
    pub(crate) line_length: usize,
    pub(crate) line_ending: LineEnding,
}

impl EncodeOptions {
    /// RFC 2045 §6.7: text mode, at most 76 characters per line, CRLF.
    pub const RFC2045: Self = Self {
        mode: Mode::Text,
        line_length: 76,
        line_ending: LineEnding::CrLf,
    };

    /// The smallest accepted line length: room for an escape and a soft
    /// line break (`=XX=`).
    pub const MIN_LINE_LENGTH: usize = 4;

    /// Same as [`EncodeOptions::RFC2045`].
    #[must_use]
    pub const fn new() -> Self {
        Self::RFC2045
    }

    /// Sets text or binary mode.
    #[must_use]
    pub const fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets the maximum encoded line length, counting the soft-break `=` but
    /// not the line ending. RFC 2045 requires at most 76 (the default).
    /// Values below [`EncodeOptions::MIN_LINE_LENGTH`] are raised to it.
    ///
    /// Lines longer than 76 are a departure from RFC 2045 that only lenient
    /// decoding accepts. Such lines can hold white space the decoder must
    /// hold back while it decides whether it is padding: with very long
    /// lines whose white space alternates between SPACE and TAB, raise
    /// [`DecodeOptions::max_whitespace_segments`] to at least the line
    /// length (for example via [`DecodeOptions::for_line_length`]).
    #[must_use]
    pub const fn line_length(mut self, line_length: usize) -> Self {
        self.line_length = if line_length < Self::MIN_LINE_LENGTH {
            Self::MIN_LINE_LENGTH
        } else {
            line_length
        };
        self
    }

    /// Sets the line ending used for hard and soft line breaks.
    #[must_use]
    pub const fn line_ending(mut self, line_ending: LineEnding) -> Self {
        self.line_ending = line_ending;
        self
    }

    /// The mode.
    #[must_use]
    pub const fn get_mode(&self) -> Mode {
        self.mode
    }

    /// The maximum line length.
    #[must_use]
    pub const fn get_line_length(&self) -> usize {
        self.line_length
    }

    /// The line ending.
    #[must_use]
    pub const fn get_line_ending(&self) -> LineEnding {
        self.line_ending
    }
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self::RFC2045
    }
}

/// Options for [`decode_with`](crate::decode_with) and the streaming
/// decoders.
///
/// ```
/// use utilify_quoted_printable::{decode_with, DecodeOptions, LineEnding};
///
/// let options = DecodeOptions::LENIENT.line_ending(LineEnding::Lf);
/// assert_eq!(decode_with(b"a=3d\r\nb", &options).unwrap(), b"a=\nb");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DecodeOptions {
    pub(crate) strictness: Strictness,
    pub(crate) line_ending: LineEnding,
    pub(crate) max_whitespace_segments: usize,
}

impl DecodeOptions {
    /// RFC 2045 §6.7, rejecting illegal input; hard line breaks decode to
    /// CRLF.
    pub const STRICT: Self = Self {
        strictness: Strictness::Strict,
        line_ending: LineEnding::CrLf,
        max_whitespace_segments: Self::DEFAULT_MAX_WHITESPACE_SEGMENTS,
    };

    /// RFC 2045 §6.7 with the RFC's robustness recommendations; fails only
    /// on the white-space resource limit
    /// ([`max_whitespace_segments`](Self::max_whitespace_segments)).
    pub const LENIENT: Self = Self {
        strictness: Strictness::Lenient,
        ..Self::STRICT
    };

    /// Default for [`DecodeOptions::max_whitespace_segments`]: 1024.
    pub const DEFAULT_MAX_WHITESPACE_SEGMENTS: usize = 1024;

    /// Same as [`DecodeOptions::STRICT`].
    #[must_use]
    pub const fn new() -> Self {
        Self::STRICT
    }

    /// Sets strict or lenient decoding.
    #[must_use]
    pub const fn strictness(mut self, strictness: Strictness) -> Self {
        self.strictness = strictness;
        self
    }

    /// Sets the line ending that hard line breaks decode to.
    #[must_use]
    pub const fn line_ending(mut self, line_ending: LineEnding) -> Self {
        self.line_ending = line_ending;
        self
    }

    /// Bounds the memory decoding uses for a run of SPACE and TAB.
    ///
    /// RFC 2045 §6.7 rule 3 says white space at the end of an encoded line
    /// was added in transport and must be deleted, so the decoder holds a
    /// run of white space back until it sees what follows. It stores the run
    /// as segments of equal octets (a run of a million spaces is one
    /// segment). In lenient mode a run that switches between SPACE and TAB
    /// so often that it needs more than this many segments (default
    /// [`DEFAULT_MAX_WHITESPACE_SEGMENTS`](Self::DEFAULT_MAX_WHITESPACE_SEGMENTS))
    /// fails with [`Error::WhitespaceLimit`](crate::Error::WhitespaceLimit)
    /// rather than be decoded differently. Strict mode needs no such limit
    /// (a line holds at most 76 characters, so a longer run is either
    /// padding or an error) and ignores it. Values below 1 are raised to 1.
    #[must_use]
    pub const fn max_whitespace_segments(mut self, segments: usize) -> Self {
        self.max_whitespace_segments = if segments == 0 { 1 } else { segments };
        self
    }

    /// Lenient decoding whose white-space limit admits any line an encoder
    /// with this `line_length` writes: [`DecodeOptions::LENIENT`] with
    /// [`max_whitespace_segments`](Self::max_whitespace_segments) raised to
    /// `line_length` if that is above the default.
    ///
    /// ```
    /// use utilify_quoted_printable::{decode_with, encode_with, DecodeOptions, EncodeOptions};
    ///
    /// let data = b" \t".repeat(2048);
    /// let long = EncodeOptions::RFC2045.line_length(10_000);
    /// let encoded = encode_with(&[&data[..], b"x"].concat(), &long);
    /// assert!(decode_with(encoded.as_bytes(), &DecodeOptions::LENIENT).is_err());
    /// let options = DecodeOptions::for_line_length(10_000);
    /// assert!(decode_with(encoded.as_bytes(), &options).is_ok());
    /// ```
    #[must_use]
    pub const fn for_line_length(line_length: usize) -> Self {
        let segments = if line_length > Self::DEFAULT_MAX_WHITESPACE_SEGMENTS {
            line_length
        } else {
            Self::DEFAULT_MAX_WHITESPACE_SEGMENTS
        };
        Self::LENIENT.max_whitespace_segments(segments)
    }

    /// The strictness.
    #[must_use]
    pub const fn get_strictness(&self) -> Strictness {
        self.strictness
    }

    /// The line ending.
    #[must_use]
    pub const fn get_line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// The white-space segment limit for lenient decoding.
    #[must_use]
    pub const fn get_max_whitespace_segments(&self) -> usize {
        self.max_whitespace_segments
    }
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self::STRICT
    }
}
