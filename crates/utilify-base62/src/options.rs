//! Settings, input scanning and the integer APIs.

use crate::alphabet::Alphabet;
use crate::error::{Error, ErrorKind, Result};
use crate::int::EncodedInt;
use crate::width;

/// What happens to zero bytes at the start of the input.
///
/// A byte string read as a big-endian integer loses its leading zero bytes
/// (`[0, 1]` and `[1]` are both the number 1). The policies differ only
/// there.
///
/// | Policy | `[0, 0, 1]` | `[]` | Round trip |
/// |---|---|---|---|
/// | `Preserve` | `"001"` | `""` | every byte string |
/// | `Integer` | `"1"` | `""` | the value only |
/// | `FixedWidth` | `"00001"` (5 = width of 3 bytes) | `""` | every byte string |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum LeadingZeros {
    /// Each leading zero byte becomes one zero symbol (`0` in the presets)
    /// and vice versa, as Base58 does (draft-msporny-base58-03, section 3).
    /// Every byte string round-trips. This is the default.
    #[default]
    Preserve,
    /// Pure integer conversion (positional notation, nothing more): leading
    /// zero bytes are dropped, non-empty input with the value zero encodes
    /// as a single zero symbol, and decoding yields the minimal big-endian
    /// bytes of the number (`[0]` for zero; leading zero symbols are
    /// accepted). Empty input (or, when skipping invalid symbols, input
    /// without any alphabet symbol) maps to empty output.
    Integer,
    /// `n` bytes always encode as exactly `w(n)` symbols, the fewest that
    /// can hold every `n`-byte value (`w(n) = min { w : 62^w ≥ 256^n }`:
    /// 1 byte → 2, 4 → 6, 8 → 11, 16 → 22, 20 → 27), left-padded with the
    /// zero symbol. Decoding requires a symbol count that is `w(n)` for
    /// some `n` ([`ErrorKind::InvalidLength`] otherwise) and a value below
    /// `256^n` ([`ErrorKind::Overflow`] otherwise), and yields exactly `n`
    /// bytes. Every byte string round-trips, and with an alphabet in
    /// code-point order ([`Alphabet::GMP`]) texts of the same width sort
    /// like their bytes. This is the layout of fixed-length Base62
    /// identifiers such as KSUID (20 bytes, 27 symbols).
    ///
    /// For the integer APIs the widths are those of the big-endian forms:
    /// 11 symbols for `u64`, 22 for `u128`.
    FixedWidth,
}

/// What the decoder does with characters that are not alphabet symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum InvalidSymbols {
    /// Fail with [`ErrorKind::InvalidSymbol`] and the character's byte
    /// offset (the default).
    #[default]
    Reject,
    /// Ignore them, so spaces, line breaks and punctuation are dropped. Not
    /// part of positional notation: a convenience for pasted or wrapped
    /// text. The input must still be valid UTF-8 ([`ErrorKind::InvalidUtf8`])
    /// and within the input limit.
    Skip,
}

/// Default for [`Options::max_input_len`]: 64 KiB.
pub const DEFAULT_MAX_INPUT_LEN: usize = 64 * 1024;

/// Encoder and decoder settings: alphabet, leading-zero policy, treatment
/// of foreign characters when decoding, and the input limit.
///
/// `Options::new()` (= [`Options::DEFAULT`] = `Options::default()`) is
/// strict and lossless: [`Alphabet::GMP`], [`LeadingZeros::Preserve`],
/// [`InvalidSymbols::Reject`], [`DEFAULT_MAX_INPUT_LEN`]. All setters are
/// `const fn`, so configured options can be constants.
///
/// ```
/// use utilify_base62::{Alphabet, LeadingZeros, Options};
///
/// const OPTS: Options = Options::new()
///     .with_alphabet(Alphabet::INVERTED)
///     .with_leading_zeros(LeadingZeros::FixedWidth);
/// assert_eq!(OPTS.encode_u64(36), "0000000000A");
/// assert_eq!(OPTS.decode_u64("0000000000A")?, 36);
/// # #[cfg(feature = "alloc")]
/// assert_eq!(OPTS.encode(b"\0Hello"), "005tp3p3V");
/// # Ok::<(), utilify_base62::Error>(())
/// ```
///
/// # Cost and limits
///
/// Byte strings are converted as one big integer, which takes time
/// quadratic in their length. [`max_input_len`](Options::max_input_len) is
/// the longest Base62 text, in bytes, these options deal in:
///
/// - decoding (every `decode*` method, the serde helpers and the reader
///   helpers) refuses longer input before doing any work, with
///   [`ErrorKind::InputTooLong`];
/// - the fallible encoders (`encode_to_slice`, `encode_to_writer`,
///   `encode_from_reader`) refuse to produce longer text, with
///   [`ErrorKind::OutputTooLong`], before touching the destination, so the
///   decoder with the same options accepts everything they produce;
/// - the reader helpers never buffer more than the limit plus one byte.
///
/// The infallible encoders (`encode`, `encode_into`, `encode_to_fmt`,
/// `display`, serde serialisation) are not limited: the caller already
/// holds the bytes. To cap raw input, enforce that cap on the source (for
/// example `reader.take(raw_limit)`) and set the text limit to
/// [`max_encoded_len(raw_limit)`](Options::max_encoded_len) for both
/// encoding and decoding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Options {
    alphabet: Alphabet,
    leading_zeros: LeadingZeros,
    invalid_symbols: InvalidSymbols,
    max_input_len: usize,
}

impl Default for Options {
    /// [`Options::DEFAULT`].
    fn default() -> Options {
        Options::DEFAULT
    }
}

impl Options {
    /// The strict default: [`Alphabet::GMP`], [`LeadingZeros::Preserve`],
    /// [`InvalidSymbols::Reject`], [`DEFAULT_MAX_INPUT_LEN`].
    pub const DEFAULT: Options = Options {
        alphabet: Alphabet::GMP,
        leading_zeros: LeadingZeros::Preserve,
        invalid_symbols: InvalidSymbols::Reject,
        max_input_len: DEFAULT_MAX_INPUT_LEN,
    };

    /// Plain radix conversion with the GMP digits: [`LeadingZeros::Integer`],
    /// otherwise as [`Options::DEFAULT`]. Encodes the same strings as GMP's
    /// `mpz_get_str(…, 62, …)` for non-empty input.
    pub const INTEGER: Options = Options::DEFAULT.with_leading_zeros(LeadingZeros::Integer);

    /// Fixed-width, sortable text with the GMP digits:
    /// [`LeadingZeros::FixedWidth`], otherwise as [`Options::DEFAULT`].
    pub const FIXED_WIDTH: Options = Options::DEFAULT.with_leading_zeros(LeadingZeros::FixedWidth);

    /// The strict default settings ([`Options::DEFAULT`]).
    #[must_use]
    pub const fn new() -> Options {
        Options::DEFAULT
    }

    /// Sets the alphabet.
    #[must_use]
    pub const fn with_alphabet(mut self, alphabet: Alphabet) -> Options {
        self.alphabet = alphabet;
        self
    }

    /// Sets the leading-zero policy.
    #[must_use]
    pub const fn with_leading_zeros(mut self, policy: LeadingZeros) -> Options {
        self.leading_zeros = policy;
        self
    }

    /// Sets how the decoder treats characters outside the alphabet.
    #[must_use]
    pub const fn with_invalid_symbols(mut self, policy: InvalidSymbols) -> Options {
        self.invalid_symbols = policy;
        self
    }

    /// Sets the longest Base62 text, in bytes, that decoding accepts and the
    /// fallible encoders produce (see [Cost and limits](Options#cost-and-limits)).
    /// `usize::MAX` removes the limit.
    #[must_use]
    pub const fn with_max_input_len(mut self, bytes: usize) -> Options {
        self.max_input_len = bytes;
        self
    }

    /// The alphabet in use.
    #[must_use]
    pub const fn alphabet(&self) -> &Alphabet {
        &self.alphabet
    }

    /// The leading-zero policy in use.
    #[must_use]
    pub const fn leading_zeros(&self) -> LeadingZeros {
        self.leading_zeros
    }

    /// The foreign-character policy in use.
    #[must_use]
    pub const fn invalid_symbols(&self) -> InvalidSymbols {
        self.invalid_symbols
    }

    /// The text limit in bytes.
    #[must_use]
    pub const fn max_input_len(&self) -> usize {
        self.max_input_len
    }

    /// An upper bound on the encoded length, in bytes, of `input_len` input
    /// bytes, or `None` if it does not fit in `usize`. Exact for
    /// [`LeadingZeros::FixedWidth`] with an ASCII alphabet.
    ///
    /// ```
    /// use utilify_base62::Options;
    /// assert_eq!(Options::new().max_encoded_len(20), Some(27));
    /// ```
    #[must_use]
    pub fn max_encoded_len(&self, input_len: usize) -> Option<usize> {
        // Under every policy the symbol count is at most w(n): leading zero
        // symbols plus the digits of the rest never exceed it, since each
        // byte needs more than one symbol on average (log_62 256 > 1).
        width::width(input_len)?.checked_mul(self.alphabet.max_symbol_len())
    }

    /// An upper bound on the decoded length of `input_len` bytes of text:
    /// decoding never produces more bytes than it reads.
    #[must_use]
    pub const fn max_decoded_len(&self, input_len: usize) -> usize {
        input_len
    }

    /// Checks the limit and UTF-8, and passes the digit value of every
    /// alphabet symbol to `push`. Returns the number of digits.
    ///
    /// Errors in input order: the limit, then the first invalid symbol or
    /// malformed UTF-8 sequence.
    pub(crate) fn scan(&self, input: &[u8], mut push: impl FnMut(u8)) -> Result<usize> {
        let limit = self.max_input_len;
        if input.len() > limit {
            return Err(Error::at(ErrorKind::InputTooLong { limit }, limit));
        }
        let (text, utf8_error) = match core::str::from_utf8(input) {
            Ok(text) => (text, None),
            Err(e) => {
                let valid = input.get(..e.valid_up_to()).unwrap_or_default();
                // The prefix up to `valid_up_to` is valid UTF-8 by definition.
                (
                    core::str::from_utf8(valid).unwrap_or_default(),
                    Some(e.valid_up_to()),
                )
            }
        };
        let skip = self.invalid_symbols == InvalidSymbols::Skip;
        let mut count = 0;
        if self.alphabet.is_ascii() {
            for (position, &b) in text.as_bytes().iter().enumerate() {
                match self.alphabet.ascii_digit(b) {
                    Some(d) => {
                        push(d);
                        count += 1;
                    }
                    None if skip => {}
                    // Every earlier byte was ASCII, so `position` starts a
                    // character.
                    None => return Err(invalid_symbol(text, position)),
                }
            }
        } else {
            for (position, symbol) in text.char_indices() {
                match self.alphabet.digit(symbol) {
                    Some(d) => {
                        push(d);
                        count += 1;
                    }
                    None if skip => {}
                    None => return Err(Error::at(ErrorKind::InvalidSymbol(symbol), position)),
                }
            }
        }
        match utf8_error {
            Some(position) => Err(Error::at(ErrorKind::InvalidUtf8, position)),
            None => Ok(count),
        }
    }

    /// Encodes an integer in base 62, without allocating.
    ///
    /// Minimal digits (`0` is one zero symbol) unless the policy is
    /// [`LeadingZeros::FixedWidth`], which pads to 11 symbols.
    ///
    /// ```
    /// use utilify_base62::Options;
    /// assert_eq!(Options::new().encode_u64(3843).as_str(), "zz");
    /// assert_eq!(Options::FIXED_WIDTH.encode_u64(3843), "000000000zz");
    /// ```
    #[must_use]
    pub fn encode_u64(&self, value: u64) -> EncodedInt {
        self.encode_uint(u128::from(value), 11)
    }

    /// Encodes an integer in base 62, without allocating.
    ///
    /// Minimal digits (`0` is one zero symbol) unless the policy is
    /// [`LeadingZeros::FixedWidth`], which pads to 22 symbols.
    #[must_use]
    pub fn encode_u128(&self, value: u128) -> EncodedInt {
        self.encode_uint(value, 22)
    }

    fn encode_uint(&self, value: u128, fixed: usize) -> EncodedInt {
        let pad = match self.leading_zeros {
            LeadingZeros::FixedWidth => fixed,
            _ => 1,
        };
        EncodedInt::new(&self.alphabet, value, pad)
    }

    /// Decodes base-62 text into a `u64`.
    ///
    /// Leading zero symbols are accepted (positional notation gives them no
    /// weight); with [`LeadingZeros::FixedWidth`] exactly 11 symbols are
    /// required.
    ///
    /// # Errors
    ///
    /// In this order: [`ErrorKind::InputTooLong`]; [`ErrorKind::InvalidSymbol`]
    /// or [`ErrorKind::InvalidUtf8`] for the first bad input;
    /// [`ErrorKind::InvalidLength`] for no digits (or the wrong width);
    /// [`ErrorKind::Overflow`] if the value exceeds `u64::MAX`.
    ///
    /// ```
    /// use utilify_base62::{ErrorKind, Options};
    /// let opts = Options::new();
    /// assert_eq!(opts.decode_u64("LygHa16AHYF")?, u64::MAX);
    /// assert_eq!(opts.decode_u64("LygHa16AHYG").unwrap_err().kind(), ErrorKind::Overflow);
    /// # Ok::<(), utilify_base62::Error>(())
    /// ```
    pub fn decode_u64(&self, input: impl AsRef<[u8]>) -> Result<u64> {
        let value = self.decode_uint(input.as_ref(), 11)?;
        u64::try_from(value).map_err(|_| Error::new(ErrorKind::Overflow, None))
    }

    /// Decodes base-62 text into a `u128`; as [`decode_u64`](Options::decode_u64)
    /// with a fixed width of 22 symbols.
    ///
    /// # Errors
    ///
    /// As [`decode_u64`](Options::decode_u64), with the range of `u128`.
    pub fn decode_u128(&self, input: impl AsRef<[u8]>) -> Result<u128> {
        self.decode_uint(input.as_ref(), 22)
    }

    fn decode_uint(&self, input: &[u8], fixed: usize) -> Result<u128> {
        let mut value: u128 = 0;
        let mut overflow = false;
        let count = self.scan(input, |d| {
            match value
                .checked_mul(62)
                .and_then(|v| v.checked_add(u128::from(d)))
            {
                Some(v) => value = v,
                None => overflow = true,
            }
        })?;
        let width_ok = match self.leading_zeros {
            LeadingZeros::FixedWidth => count == fixed,
            _ => count > 0,
        };
        if !width_ok {
            return Err(Error::new(ErrorKind::InvalidLength { len: count }, None));
        }
        if overflow {
            return Err(Error::new(ErrorKind::Overflow, None));
        }
        Ok(value)
    }
}

fn invalid_symbol(text: &str, position: usize) -> Error {
    let symbol = text
        .get(position..)
        .and_then(|rest| rest.chars().next())
        .unwrap_or(char::REPLACEMENT_CHARACTER);
    Error::at(ErrorKind::InvalidSymbol(symbol), position)
}
