//! BER-TLV parsing options and the ISO/IEC 7816-4 and EMV presets.

use super::header::MAX_LENGTH_BYTES;
use crate::error::{Error, ErrorKind};

/// Default [`BerOptions::max_value_len`] and
/// [`FixedOptions::max_value_len`](crate::fixed::FixedOptions::max_value_len):
/// 16 MiB (saturated to `usize::MAX` on 16-bit targets).
pub const DEFAULT_MAX_VALUE_LEN: usize = if usize::BITS >= 32 {
    1 << 24
} else {
    usize::MAX
};

/// Which bytes between objects are skipped as padding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Padding {
    /// No padding: `00` and `FF` are parsed as tag bytes.
    #[default]
    None,
    /// Skip `00` (EMV Book 3 Annex B).
    Zero,
    /// Skip `00` and `FF` (ISO/IEC 7816-4 §5.2.2).
    ZeroAndFf,
}

impl Padding {
    /// Whether `byte` is skipped as padding.
    #[must_use]
    pub const fn is_padding(self, byte: u8) -> bool {
        match self {
            Padding::None => false,
            Padding::Zero => byte == 0x00,
            Padding::ZeroAndFf => byte == 0x00 || byte == 0xFF,
        }
    }
}

/// Options for BER-TLV parsing.
///
/// [`BerOptions::default()`] is [`BerOptions::STRICT`]: the ISO/IEC 7816-4
/// rules without padding. Tags of at most 3 bytes in shortest form,
/// definite lengths of at most 4 subsequent bytes (non-minimal long forms
/// such as `81 05` are accepted, as X.690 BER and ISO/IEC 7816-4 allow),
/// constructed objects parsed to a depth of 64, values of at most 16 MiB.
///
/// | Option | `STRICT` (default) | `ISO_7816` | `EMV` |
/// |---|---|---|---|
/// | [`padding`](Self::padding) | none | `00`, `FF` | `00` |
/// | [`padding_in_constructed`](Self::padding_in_constructed) | no | no | yes |
/// | [`require_minimal_tag`](Self::require_minimal_tag) | yes | yes | no |
/// | [`max_tag_len`](Self::max_tag_len) | 3 | 3 | 3 |
/// | [`max_length_bytes`](Self::max_length_bytes) | 4 | 4 | 2 |
/// | [`emv_length_limits`](Self::emv_length_limits) | no | no | yes |
/// | [`allow_ff_tags`](Self::allow_ff_tags) | no | no | yes |
/// | [`require_minimal_length`](Self::require_minimal_length) | no | no | no |
/// | [`max_depth`](Self::max_depth) | 64 | 64 | 64 |
/// | [`max_value_len`](Self::max_value_len) | 16 MiB | 16 MiB | 16 MiB |
/// | [`parse_constructed`](Self::parse_constructed) | yes | yes | yes |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct BerOptions {
    /// Maximum nesting of objects; an object whose depth (number of
    /// enclosing constructed objects) would reach this is an error. `64`
    /// allows 64 levels; `0` rejects every object.
    pub max_depth: usize,
    /// Maximum tag length in bytes, 1 to 4 (ISO/IEC 7816-4 §5.2.2.1 allows
    /// up to 3).
    pub max_tag_len: usize,
    /// Maximum number of bytes after a long-form first length byte, 1 to
    /// [`MAX_LENGTH_BYTES`] (126, `FE`: the most X.690 §8.1.3.5 allows).
    /// ISO/IEC 7816-4 §5.2.2.2 allows up to 4 (`81` to `84`). Lengths must
    /// fit in `u64`, so above 8 the extra leading bytes must be zero (a
    /// non-minimal form, refused with
    /// [`require_minimal_length`](Self::require_minimal_length)); otherwise
    /// [`ErrorKind::LengthOverflow`]. Generic BER input may use such
    /// zero-padded long forms: `max_length_bytes(MAX_LENGTH_BYTES)` accepts
    /// every one of them.
    pub max_length_bytes: usize,
    /// EMV Book 3 Annex B2 length sizes: a length field of one or two bytes
    /// (`00`-`7F`, `81 xx`), and of up to three bytes (`82 xx xx`) only for
    /// the tags `71`, `72` (issuer scripts) and `86` (issuer script
    /// command), which are not exchanged over the card interface as such.
    /// Applied on top of [`max_length_bytes`](Self::max_length_bytes).
    pub emv_length_limits: bool,
    /// Accept tags whose first byte is `FF` (private class, constructed,
    /// multi-byte number). By default ISO/IEC 7816-4 §5.2.2.1 uses neither
    /// `00` nor `FF` as the first byte of a tag field (`FF` is padding
    /// there), so the ISO presets reject such tags, inside templates too;
    /// the standard permits them when the data-coding byte enables them,
    /// which is `BerOptions::ISO_7816.allow_ff_tags(true).padding(Padding::Zero)`.
    /// EMV and generic BER (X.690 §8.1.2) allow them. Where `FF` is padding
    /// at the top level it is skipped before this rule applies, so
    /// `allow_ff_tags(true)` alone does not make a top-level `FF` a tag.
    pub allow_ff_tags: bool,
    /// Largest value length accepted, in every entry point. Bounds the
    /// memory a stream reader or codec buffers for one object.
    pub max_value_len: usize,
    /// Reject tag numbers below 31 written in the multi-byte form
    /// (X.690 §8.1.2.4, ISO/IEC 7816-4 §5.2.2.1), such as EMV's `9F02`.
    ///
    /// A first subsequent byte with bits 7-1 all zero (`9F 80 ..`) is
    /// rejected whatever this option says: X.690 §8.1.2.4.2 c and EMV
    /// Book 3 Annex B1 both forbid it.
    pub require_minimal_tag: bool,
    /// Reject long-form lengths that could be shorter (DER-style, X.690
    /// §10.1); BER allows them (§8.1.3.5 NOTE 2).
    pub require_minimal_length: bool,
    /// Bytes skipped before, between and after top-level objects.
    pub padding: Padding,
    /// Also skip [`padding`](Self::padding) bytes inside the value of
    /// constructed objects (EMV Book 3 Annex B allows `00` between the
    /// objects of a template; ISO/IEC 7816-4 §5.2.2 does not, its templates
    /// are plain concatenations of objects).
    pub padding_in_constructed: bool,
    /// Check and index the value of constructed objects as nested objects
    /// in [`parse`](crate::ber::parse), [`validate`](crate::ber::validate),
    /// the stream readers and the codecs. When `false`, every object is a
    /// leaf there. [`Tlv::children`](crate::ber::Tlv::children) parses on
    /// demand either way.
    pub parse_constructed: bool,
}

impl Default for BerOptions {
    fn default() -> Self {
        BerOptions::STRICT
    }
}

impl BerOptions {
    /// The default: ISO/IEC 7816-4 rules, no padding.
    pub const STRICT: BerOptions = BerOptions {
        max_depth: 64,
        max_tag_len: 3,
        max_length_bytes: 4,
        emv_length_limits: false,
        allow_ff_tags: false,
        max_value_len: DEFAULT_MAX_VALUE_LEN,
        require_minimal_tag: true,
        require_minimal_length: false,
        padding: Padding::None,
        padding_in_constructed: false,
        parse_constructed: true,
    };

    /// ISO/IEC 7816-4 §5.2: as [`STRICT`](Self::STRICT) but skipping `00`
    /// and `FF` padding between top-level objects (not inside templates).
    pub const ISO_7816: BerOptions = BerOptions {
        padding: Padding::ZeroAndFf,
        ..BerOptions::STRICT
    };

    /// EMV Book 3 Annex B: as [`STRICT`](Self::STRICT) but skipping `00`
    /// padding (also inside templates), accepting two-byte tags for
    /// numbers below 31 and tags starting with `FF`, and limiting length
    /// fields as Annex B2 does ([`emv_length_limits`](Self::emv_length_limits)). EMV defines many such tags (`9F02` Amount
    /// Authorised, `BF0C` FCI Issuer Discretionary Data), which X.690
    /// §8.1.2.4 and ISO/IEC 7816-4 §5.2.2.1 would write in one byte.
    pub const EMV: BerOptions = BerOptions {
        padding: Padding::Zero,
        padding_in_constructed: true,
        require_minimal_tag: false,
        max_length_bytes: 2,
        emv_length_limits: true,
        allow_ff_tags: true,
        ..BerOptions::STRICT
    };

    /// Sets [`max_depth`](Self::max_depth).
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Sets [`max_tag_len`](Self::max_tag_len).
    #[must_use]
    pub const fn max_tag_len(mut self, len: usize) -> Self {
        self.max_tag_len = len;
        self
    }

    /// Sets [`max_length_bytes`](Self::max_length_bytes).
    #[must_use]
    pub const fn max_length_bytes(mut self, n: usize) -> Self {
        self.max_length_bytes = n;
        self
    }

    /// Sets [`emv_length_limits`](Self::emv_length_limits).
    #[must_use]
    pub const fn emv_length_limits(mut self, yes: bool) -> Self {
        self.emv_length_limits = yes;
        self
    }

    /// Sets [`allow_ff_tags`](Self::allow_ff_tags).
    #[must_use]
    pub const fn allow_ff_tags(mut self, yes: bool) -> Self {
        self.allow_ff_tags = yes;
        self
    }

    /// Sets [`max_value_len`](Self::max_value_len).
    #[must_use]
    pub const fn max_value_len(mut self, n: usize) -> Self {
        self.max_value_len = n;
        self
    }

    /// Sets [`require_minimal_tag`](Self::require_minimal_tag).
    #[must_use]
    pub const fn require_minimal_tag(mut self, yes: bool) -> Self {
        self.require_minimal_tag = yes;
        self
    }

    /// Sets [`require_minimal_length`](Self::require_minimal_length).
    #[must_use]
    pub const fn require_minimal_length(mut self, yes: bool) -> Self {
        self.require_minimal_length = yes;
        self
    }

    /// Sets [`padding`](Self::padding).
    #[must_use]
    pub const fn padding(mut self, padding: Padding) -> Self {
        self.padding = padding;
        self
    }

    /// Sets [`padding_in_constructed`](Self::padding_in_constructed).
    #[must_use]
    pub const fn padding_in_constructed(mut self, yes: bool) -> Self {
        self.padding_in_constructed = yes;
        self
    }

    /// Sets [`parse_constructed`](Self::parse_constructed).
    #[must_use]
    pub const fn parse_constructed(mut self, yes: bool) -> Self {
        self.parse_constructed = yes;
        self
    }

    /// Checks that the options are consistent.
    pub fn validate(&self) -> Result<(), Error> {
        if !(1..=4).contains(&self.max_tag_len) {
            return Err(Error::new(ErrorKind::InvalidOptions(
                "max_tag_len must be 1 to 4",
            )));
        }
        if !(1..=MAX_LENGTH_BYTES).contains(&self.max_length_bytes) {
            return Err(Error::new(ErrorKind::InvalidOptions(
                "max_length_bytes must be 1 to 126",
            )));
        }
        Ok(())
    }

    /// Whether `byte` is padding at the given depth (0 = top level).
    pub(crate) const fn skips(&self, byte: u8, depth: usize) -> bool {
        (depth == 0 || self.padding_in_constructed) && self.padding.is_padding(byte)
    }
}
