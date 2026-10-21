//! Encoding and decoding options.

/// Encoding and decoding options.
///
/// Start from [`Options::SPEC`] (the default) or [`Options::LENIENT`] and
/// adjust with the `const` builder methods.
///
/// ```
/// use utilify_base92::{Options, decode_with, encode_with};
///
/// let opts = Options::SPEC.empty_marker(false);
/// assert_eq!(encode_with(b"", opts), "");
///
/// // "D," is the encoding of "a"; "D-" sets a padding bit.
/// assert!(decode_with("D-", Options::SPEC).is_err());
/// assert_eq!(decode_with("D-", Options::SPEC.strict(false))?, b"a");
/// assert_eq!(decode_with("D-\n", Options::LENIENT)?, b"a");
/// # Ok::<(), utilify_base92::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Options {
    pub(crate) empty_marker: bool,
    pub(crate) strict: bool,
    pub(crate) ignore_whitespace: bool,
}

impl Options {
    /// The specification, and the default: empty input encodes to `~`,
    /// decoding accepts `~` (and the empty string) as empty, decoding is
    /// strict, and whitespace is an invalid character.
    pub const SPEC: Options = Options {
        empty_marker: true,
        strict: true,
        ignore_whitespace: false,
    };

    /// [`Options::SPEC`] with both decoding relaxations on:
    /// [`strict(false)`](Options::strict) and
    /// [`ignore_whitespace(true)`](Options::ignore_whitespace). Encoding is
    /// unchanged.
    pub const LENIENT: Options = Options {
        empty_marker: true,
        strict: false,
        ignore_whitespace: true,
    };

    /// Same as [`Options::SPEC`].
    #[must_use]
    pub const fn new() -> Self {
        Self::SPEC
    }

    /// Whether `~` stands for the empty byte string, as README, DESIGN
    /// DECISIONS ¶3 specifies (default `true`).
    ///
    /// When `true`, encoding empty input yields `"~"` and decoding accepts a
    /// lone `~`. When `false`, empty input encodes to `""` (¶6: "it's not a
    /// requirement to use ~"), so every encoding consists of alphabet
    /// characters only, and `~` is an invalid character when decoding.
    /// Non-empty input encodes the same either way.
    #[must_use]
    pub const fn empty_marker(mut self, on: bool) -> Self {
        self.empty_marker = on;
        self
    }

    /// Whether decoding is strict (default `true`).
    ///
    /// Strict decoding accepts only canonical encodings, the exact output
    /// of the encoder (such as [`encode_to_slice`](crate::encode_to_slice)), with one
    /// exception: the empty
    /// string `""` is accepted as well as `"~"` (both decode to no bytes),
    /// as README, DESIGN DECISIONS ¶6 allows. It rejects lengths no byte
    /// string encodes to ([`ErrorKind::InvalidLength`]) and non-zero
    /// padding bits in the final group ([`ErrorKind::NonZeroPadding`]).
    ///
    /// Lenient decoding accepts any length and any padding bits: the
    /// groups' bits are concatenated (13 per pair, 6 for a final single
    /// character) and the trailing bits that do not fill a byte are
    /// discarded, whatever their value. This recovers data from encoders
    /// that pad differently or append a stray character.
    ///
    /// Both modes reject characters outside the alphabet and groups whose
    /// value does not fit in the bits they carry
    /// ([`ErrorKind::GroupOutOfRange`]), and both give the same bytes on
    /// every string strict decoding accepts.
    ///
    /// [`ErrorKind::InvalidLength`]: crate::ErrorKind::InvalidLength
    /// [`ErrorKind::NonZeroPadding`]: crate::ErrorKind::NonZeroPadding
    /// [`ErrorKind::GroupOutOfRange`]: crate::ErrorKind::GroupOutOfRange
    #[must_use]
    pub const fn strict(mut self, on: bool) -> Self {
        self.strict = on;
        self
    }

    /// Whether decoding skips ASCII whitespace (default `false`).
    ///
    /// The base92 alphabet has no whitespace (README, DESIGN DECISIONS ¶1),
    /// so by default a space or newline is an invalid character. With
    /// `true`, the bytes space, `\t`, `\n`, `\x0c` and `\r` are skipped
    /// wherever they occur, as if absent: wrapped text and a trailing
    /// newline decode. Error positions still count every input byte.
    #[must_use]
    pub const fn ignore_whitespace(mut self, on: bool) -> Self {
        self.ignore_whitespace = on;
        self
    }

    /// Whether `~` stands for the empty byte string.
    #[must_use]
    pub const fn uses_empty_marker(&self) -> bool {
        self.empty_marker
    }

    /// Whether decoding is strict.
    #[must_use]
    pub const fn is_strict(&self) -> bool {
        self.strict
    }

    /// Whether decoding skips ASCII whitespace.
    #[must_use]
    pub const fn ignores_whitespace(&self) -> bool {
        self.ignore_whitespace
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::SPEC
    }
}
