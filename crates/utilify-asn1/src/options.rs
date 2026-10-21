//! Encoding rules and decoder options.

/// Which set of encoding rules of ITU-T X.690 to enforce (decoding) or to
/// produce (encoding).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Rules {
    /// Basic Encoding Rules (X.690 clause 8): every encoding the basic rules
    /// allow, including indefinite lengths, non-minimal length octets and
    /// constructed strings. Character-string contents and time formats are
    /// not checked.
    Ber,
    /// Canonical Encoding Rules (X.690 clauses 9 and 11): indefinite lengths
    /// for constructed encodings, the fewest length octets for primitive
    /// ones, strings longer than 1000 octets split into 1000-octet
    /// primitive fragments, sorted SET components, and the value rules of
    /// clause 11 shared with DER.
    Cer,
    /// Distinguished Encoding Rules (X.690 clauses 10 and 11): definite
    /// lengths in the fewest octets, primitive strings, sorted SET
    /// components, and the value rules of clause 11.
    #[default]
    Der,
}

impl Rules {
    /// `true` for CER and DER, which add clause 11 and the canonical SET
    /// orders to the basic rules.
    #[must_use]
    pub const fn is_canonical(self) -> bool {
        !matches!(self, Rules::Ber)
    }
}

/// Default maximum nesting depth.
pub const DEFAULT_MAX_DEPTH: usize = 100;
/// Default [`DecodeOptions::max_buffered_len`]: 1 MiB.
pub const DEFAULT_MAX_BUFFERED_LEN: usize = 1 << 20;
/// Default [`DecodeOptions::max_element_len`]: 16 MiB.
pub const DEFAULT_MAX_ELEMENT_LEN: usize = 16 << 20;

/// Decoder options. Start from a preset ([`DecodeOptions::der`],
/// [`DecodeOptions::cer`], [`DecodeOptions::ber`], or the constants of the
/// same names) and adjust with the `const` builder methods.
///
/// ```
/// use utilify_asn1::{DecodeOptions, Rules};
/// const OPTS: DecodeOptions = DecodeOptions::ber().max_depth(32).detect_encapsulated(true);
/// assert_eq!(OPTS.rules, Rules::Ber);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DecodeOptions {
    /// Encoding rules to enforce.
    pub rules: Rules,
    /// Maximum nesting depth; the outermost element has depth 0. Elements
    /// deeper than this are rejected with
    /// [`ErrorKind::DepthLimit`](crate::ErrorKind::DepthLimit). Applies to
    /// every decoder, including encapsulated values and serde.
    ///
    /// No decoder recurses on the call stack, so the limit bounds memory
    /// (the frame stack) rather than stack use. The default is
    /// [`DEFAULT_MAX_DEPTH`]. Dropping a deep [`Element`](crate::Element)
    /// tree recurses once per level; the default fits a 512 KiB stack.
    pub max_depth: usize,
    /// Streaming readers only: the largest number of bytes buffered at once
    /// (default [`DEFAULT_MAX_BUFFERED_LEN`]).
    ///
    /// Primitive contents up to this size are delivered whole
    /// ([`Event::Primitive`](crate::Event::Primitive)). Longer OCTET STRING,
    /// BIT STRING, unassigned universal and non-universal contents are
    /// delivered in chunks; longer contents of a type that is validated as
    /// a whole (INTEGER, OBJECT IDENTIFIER, the character strings, …) are
    /// rejected with [`ErrorKind::LengthLimit`](crate::ErrorKind::LengthLimit).
    /// Under CER and DER the components of a universal SET are retained
    /// to check their order, and the retained bytes are bounded by the same
    /// limit.
    pub max_buffered_len: usize,
    /// Whole-element reads from a stream ([`read_element`](crate::read_element),
    /// `StreamReader::read_element` (sync and async), the tokio-util codec and
    /// `serde::from_reader`): the largest element accepted (default
    /// [`DEFAULT_MAX_ELEMENT_LEN`]).
    pub max_element_len: usize,
    /// Tree decoding only: decode OCTET STRING and BIT STRING contents that
    /// are themselves exactly one valid encoding as
    /// [`Content::Encapsulated`](crate::Content::Encapsulated) (a heuristic;
    /// off by default).
    pub detect_encapsulated: bool,
    /// Under CER and DER, accept TeletexString, VideotexString,
    /// GraphicString, GeneralString and ObjectDescriptor values without
    /// checking their contents (off by default).
    ///
    /// These types hold ISO/IEC 2022 byte streams (X.690 8.23.5) whose
    /// escape sequences clause 11.4 restricts. The crate does not interpret
    /// ISO 2022 (see [`StringType::checks_contents`](crate::StringType::checks_contents)),
    /// so the canonical rules reject a non-empty value of these types with
    /// [`ErrorKind::NotCanonical`](crate::ErrorKind::NotCanonical) unless
    /// this is set. [`Rules::Ber`] always accepts them.
    pub allow_unvalidated_strings: bool,
    /// Under [`Rules::Ber`] only, accept character strings whose contents
    /// are outside the type's repertoire (X.680 41, X.690 8.23) and
    /// UTCTime / GeneralizedTime values that do not follow the X.680 46 / 47
    /// syntax (off by default). Such values decode as
    /// [`Value::InvalidString`](crate::Value::InvalidString) or as an
    /// unparseable [`Time`](crate::Time). CER and DER always reject them.
    pub allow_invalid_strings: bool,
}

impl DecodeOptions {
    /// Strict DER with the default limits.
    pub const DER: DecodeOptions = DecodeOptions::with_rules(Rules::Der);
    /// Strict CER with the default limits.
    pub const CER: DecodeOptions = DecodeOptions::with_rules(Rules::Cer);
    /// BER with the default limits.
    pub const BER: DecodeOptions = DecodeOptions::with_rules(Rules::Ber);

    /// The given rules with the default limits, no encapsulation detection
    /// and strict string checks.
    #[must_use]
    pub const fn with_rules(rules: Rules) -> DecodeOptions {
        DecodeOptions {
            rules,
            max_depth: DEFAULT_MAX_DEPTH,
            max_buffered_len: DEFAULT_MAX_BUFFERED_LEN,
            max_element_len: DEFAULT_MAX_ELEMENT_LEN,
            detect_encapsulated: false,
            allow_unvalidated_strings: false,
            allow_invalid_strings: false,
        }
    }

    /// Same as [`DecodeOptions::DER`].
    #[must_use]
    pub const fn der() -> DecodeOptions {
        DecodeOptions::DER
    }

    /// Same as [`DecodeOptions::CER`].
    #[must_use]
    pub const fn cer() -> DecodeOptions {
        DecodeOptions::CER
    }

    /// Same as [`DecodeOptions::BER`].
    #[must_use]
    pub const fn ber() -> DecodeOptions {
        DecodeOptions::BER
    }

    /// Set the rules.
    #[must_use]
    pub const fn rules(mut self, rules: Rules) -> DecodeOptions {
        self.rules = rules;
        self
    }

    /// Set [`max_depth`](DecodeOptions#structfield.max_depth).
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> DecodeOptions {
        self.max_depth = depth;
        self
    }

    /// Set [`max_buffered_len`](DecodeOptions#structfield.max_buffered_len).
    #[must_use]
    pub const fn max_buffered_len(mut self, len: usize) -> DecodeOptions {
        self.max_buffered_len = len;
        self
    }

    /// Set [`max_element_len`](DecodeOptions#structfield.max_element_len).
    #[must_use]
    pub const fn max_element_len(mut self, len: usize) -> DecodeOptions {
        self.max_element_len = len;
        self
    }

    /// Turn encapsulated-contents detection on or off.
    #[must_use]
    pub const fn detect_encapsulated(mut self, on: bool) -> DecodeOptions {
        self.detect_encapsulated = on;
        self
    }

    /// Accept the ISO 2022 string types unchecked under CER and DER (see
    /// [`allow_unvalidated_strings`](DecodeOptions#structfield.allow_unvalidated_strings)).
    #[must_use]
    pub const fn allow_unvalidated_strings(mut self, on: bool) -> DecodeOptions {
        self.allow_unvalidated_strings = on;
        self
    }
}

impl DecodeOptions {
    /// Accept invalid string and time contents under BER (see
    /// [`allow_invalid_strings`](DecodeOptions#structfield.allow_invalid_strings)).
    #[must_use]
    pub const fn allow_invalid_strings(mut self, on: bool) -> DecodeOptions {
        self.allow_invalid_strings = on;
        self
    }

    /// `true` if string and time contents are checked for validity.
    #[cfg_attr(not(feature = "alloc"), allow(dead_code))]
    pub(crate) const fn checks_string_validity(&self) -> bool {
        self.rules.is_canonical() || !self.allow_invalid_strings
    }
}

impl Default for DecodeOptions {
    fn default() -> DecodeOptions {
        DecodeOptions::DER
    }
}
