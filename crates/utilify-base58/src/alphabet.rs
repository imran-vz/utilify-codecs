//! The spec-correct Base58 codec over an alphabet of 58 Unicode characters.

use core::fmt::{self, Write as _};
use core::str::FromStr;

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

use crate::error::{
    AlphabetError, AlphabetErrorKind, DecodeError, DecodeErrorKind, EncodeError, EncodeErrorKind,
};
use crate::inplace;
use crate::lookup::Lookup;

const BITCOIN_SYMBOLS: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const RIPPLE_SYMBOLS: &[u8; 58] = b"rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz";
const FLICKR_SYMBOLS: &[u8; 58] = b"123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ";

/// Inputs up to this many bytes or symbols are converted in place without
/// allocating; longer ones use the sub-quadratic `convert` path when `alloc`
/// is enabled.
#[cfg(feature = "alloc")]
pub(crate) const IN_PLACE_MAX: usize = 256;

const fn ascii_chars(symbols: &[u8; 58]) -> [char; 58] {
    let mut out = ['\0'; 58];
    let mut i = 0;
    while i < 58 {
        out[i] = symbols[i] as char;
        i += 1;
    }
    out
}

/// A Base58 alphabet: 58 distinct Unicode scalar values, where the symbol at
/// index `i` stands for digit value `i`.
///
/// The first symbol (digit 0) also encodes each leading zero byte, as in
/// draft-msporny-base58-03 §3. Every encoding and decoding API is a method
/// here; the crate-root functions are shortcuts for [`Alphabet::BITCOIN`].
///
/// ```
/// # #[cfg(feature = "alloc")] {
/// use utilify_base58::Alphabet;
///
/// assert_eq!(Alphabet::BITCOIN.encode(b"Hello World!"), "2NEpo7TZRRrLZSi2U");
///
/// let emoji: String = (0x1F600..0x1F600 + 58).filter_map(char::from_u32).collect();
/// let custom = Alphabet::new(&emoji)?;
/// let text = custom.encode(b"\0hi");
/// assert_eq!(custom.decode(&text)?, b"\0hi");
/// # }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Alphabet {
    symbols: [char; 58],
    lookup: Lookup,
    /// Longest symbol in UTF-8 bytes (1 to 4).
    max_symbol_len: u8,
}

impl Alphabet {
    /// The Bitcoin alphabet, the only one defined by draft-msporny-base58-03
    /// §2: `123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz`.
    pub const BITCOIN: Alphabet = Alphabet::preset(BITCOIN_SYMBOLS);
    /// The Ripple (XRP Ledger) alphabet:
    /// `rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz`.
    pub const RIPPLE: Alphabet = Alphabet::preset(RIPPLE_SYMBOLS);
    /// The Flickr short-URL alphabet (lowercase before uppercase):
    /// `123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ`.
    pub const FLICKR: Alphabet = Alphabet::preset(FLICKR_SYMBOLS);

    const fn preset(symbols: &'static [u8; 58]) -> Self {
        Self {
            symbols: ascii_chars(symbols),
            lookup: Lookup::from_ascii(symbols),
            max_symbol_len: 1,
        }
    }

    /// Builds an alphabet from a string of exactly 58 distinct characters
    /// (Unicode scalar values; combining marks and other characters count
    /// individually). The symbols are taken literally: no escapes or ranges.
    pub fn new(symbols: &str) -> Result<Self, AlphabetError> {
        let mut chars = ['\0'; 58];
        let mut length = 0;
        for c in symbols.chars() {
            if let Some(slot) = chars.get_mut(length) {
                *slot = c;
            }
            length += 1;
        }
        if length != 58 {
            return Err(AlphabetError::new(AlphabetErrorKind::WrongLength {
                length,
            }));
        }
        Self::from_chars(&chars)
    }

    /// Builds an alphabet from exactly 58 distinct characters.
    pub fn from_chars(symbols: &[char]) -> Result<Self, AlphabetError> {
        let symbols: [char; 58] = symbols.try_into().map_err(|_| {
            AlphabetError::new(AlphabetErrorKind::WrongLength {
                length: symbols.len(),
            })
        })?;
        let codes = symbols.map(u32::from);
        let lookup = Lookup::new(&codes).map_err(|(_, first, second)| {
            AlphabetError::new(AlphabetErrorKind::DuplicateSymbol {
                symbol: symbols[first],
                first,
                second,
            })
        })?;
        let max_symbol_len = symbols.iter().map(|c| c.len_utf8()).max().unwrap_or(1) as u8;
        Ok(Self {
            symbols,
            lookup,
            max_symbol_len,
        })
    }

    /// The 58 symbols in digit order.
    #[must_use]
    pub const fn symbols(&self) -> &[char; 58] {
        &self.symbols
    }

    /// The digit value of `symbol`, or `None` if it is not in the alphabet.
    #[must_use]
    pub fn digit(&self, symbol: char) -> Option<u8> {
        self.lookup.digit(u32::from(symbol))
    }

    pub(crate) fn digit_of(&self, code: u32) -> Option<u8> {
        self.lookup.digit(code)
    }

    /// Whether every symbol is ASCII.
    #[must_use]
    pub const fn is_ascii(&self) -> bool {
        self.max_symbol_len == 1
    }

    /// The longest symbol in UTF-8 bytes (1 for ASCII alphabets, at most 4).
    #[must_use]
    pub const fn max_symbol_len(&self) -> usize {
        self.max_symbol_len as usize
    }

    /// An upper bound on the UTF-8 length of the encoding of `len` bytes, for
    /// sizing [`encode_to_slice`](Self::encode_to_slice) buffers. Saturates
    /// at `usize::MAX`.
    ///
    /// Each byte needs at most log(256) / log(58) ≈ 1.3657 symbols; the bound
    /// uses 1.38 plus one symbol.
    #[must_use]
    pub const fn max_encoded_len(&self, len: usize) -> usize {
        let symbols = (len / 100)
            .saturating_mul(138)
            .saturating_add((len % 100) * 138 / 100)
            .saturating_add(1);
        symbols.saturating_mul(self.max_symbol_len())
    }

    /// An upper bound on the decoded length of `len` bytes of Base58 text,
    /// for sizing [`decode_to_slice`](Self::decode_to_slice) buffers: `len`
    /// itself, since each symbol carries less than one byte.
    #[must_use]
    pub const fn max_decoded_len(&self, len: usize) -> usize {
        len
    }

    /// Encodes `bytes` into the caller's buffer `out` as UTF-8 text, and
    /// returns the number of bytes written. `out` is sized with
    /// [`max_encoded_len`](Self::max_encoded_len); a smaller buffer works when
    /// the result fits.
    ///
    /// Allocation: inputs up to 256 bytes are converted in place in `out`
    /// (schoolbook, quadratic) and never allocate; without the `alloc`
    /// feature every input is converted that way. With `alloc` (the
    /// default), longer inputs use the sub-quadratic conversion, which
    /// allocates temporaries.
    ///
    /// ```
    /// let mut buf = [0u8; 32];
    /// let n = utilify_base58::Alphabet::BITCOIN.encode_to_slice(b"Hello World!", &mut buf)?;
    /// assert_eq!(&buf[..n], b"2NEpo7TZRRrLZSi2U");
    /// # Ok::<(), utilify_base58::EncodeError>(())
    /// ```
    pub fn encode_to_slice(&self, bytes: &[u8], out: &mut [u8]) -> Result<usize, EncodeError> {
        self.encode_parts_to_slice(&[bytes], out)
    }

    pub(crate) fn encode_parts_to_slice(
        &self,
        parts: &[&[u8]],
        out: &mut [u8],
    ) -> Result<usize, EncodeError> {
        let too_small = || EncodeError::new(EncodeErrorKind::BufferTooSmall);
        #[cfg(feature = "alloc")]
        {
            let total: usize = parts.iter().map(|p| p.len()).sum();
            if total > IN_PLACE_MAX {
                let (zeros, digits) = self.significant_digits(parts);
                return self
                    .write_symbols(zeros, &digits, out)
                    .ok_or_else(too_small);
            }
        }
        inplace::encode_in_place(self, parts, out).ok_or_else(too_small)
    }

    /// Decodes Base58 text into the caller's buffer `out`, and returns the
    /// number of bytes written. `out` is sized with
    /// [`max_decoded_len`](Self::max_decoded_len) (the input length); a
    /// smaller buffer works when the result fits.
    ///
    /// Validation is the same as for `decode` (draft-msporny-base58-03 §4,
    /// strict), and invalid input is reported before
    /// [`DecodeErrorKind::BufferTooSmall`]. On error the contents of `out`
    /// are unspecified.
    ///
    /// Allocation: inputs up to 256 bytes of text never allocate, nor does
    /// any input without the `alloc` feature; with `alloc`, longer inputs
    /// use the sub-quadratic conversion, which allocates temporaries.
    ///
    /// ```
    /// let mut buf = [0u8; 16];
    /// let n = utilify_base58::Alphabet::BITCOIN.decode_to_slice("11233QC4", &mut buf)?;
    /// assert_eq!(&buf[..n], [0, 0, 0x28, 0x7f, 0xb4, 0xcd]);
    /// # Ok::<(), utilify_base58::DecodeError>(())
    /// ```
    pub fn decode_to_slice(
        &self,
        input: impl AsRef<[u8]>,
        out: &mut [u8],
    ) -> Result<usize, DecodeError> {
        let text = inplace::validate(self, input.as_ref())?;
        let too_small = || DecodeError::unpositioned(DecodeErrorKind::BufferTooSmall);
        #[cfg(feature = "alloc")]
        {
            if text.len() > IN_PLACE_MAX {
                let bytes = self.convert_validated(text);
                let dest = out.get_mut(..bytes.len()).ok_or_else(too_small)?;
                dest.copy_from_slice(&bytes);
                return Ok(bytes.len());
            }
        }
        inplace::decode_in_place(inplace::digits(self, text), out).ok_or_else(too_small)
    }
}

#[cfg(feature = "alloc")]
impl Alphabet {
    /// Encodes `bytes` (draft-msporny-base58-03 §3): each leading zero byte
    /// becomes the first symbol, the rest is the big-endian integer written in
    /// base 58. The empty input encodes to the empty string.
    #[must_use]
    pub fn encode(&self, bytes: &[u8]) -> String {
        let mut out = String::new();
        self.encode_into(bytes, &mut out);
        out
    }

    /// Appends the encoding of `bytes` to `out` and returns the number of
    /// bytes appended.
    ///
    /// ```
    /// let mut s = String::from("id:");
    /// utilify_base58::Alphabet::BITCOIN.encode_into(&[0, 0, 1], &mut s);
    /// assert_eq!(s, "id:112");
    /// ```
    pub fn encode_into(&self, bytes: &[u8], out: &mut String) -> usize {
        self.encode_parts_into(&[bytes], out)
    }

    pub(crate) fn encode_parts_into(&self, parts: &[&[u8]], out: &mut String) -> usize {
        let start = out.len();
        let total: usize = parts.iter().map(|p| p.len()).sum();
        if total <= IN_PLACE_MAX {
            let mut buf = [0u8; 4 * (IN_PLACE_MAX * 138 / 100 + 1)];
            // The buffer holds max_encoded_len(IN_PLACE_MAX) for any alphabet.
            if let Some(n) = inplace::encode_in_place(self, parts, &mut buf) {
                out.push_str(core::str::from_utf8(&buf[..n]).unwrap_or_default());
                return out.len() - start;
            }
        }
        let (zeros, digits) = self.significant_digits(parts);
        // A capacity hint only: one byte per symbol for ASCII alphabets.
        out.reserve(zeros.saturating_add(digits.len()));
        out.extend(core::iter::repeat_n(self.symbols[0], zeros));
        out.extend(digits.iter().map(|&d| self.symbol(d)));
        out.len() - start
    }

    /// Writes the encoding of `bytes` to a [`core::fmt::Write`] sink.
    pub fn encode_to_fmt<W: fmt::Write + ?Sized>(&self, bytes: &[u8], out: &mut W) -> fmt::Result {
        let (zeros, digits) = self.significant_digits(&[bytes]);
        let symbols = core::iter::repeat_n(self.symbols[0], zeros)
            .chain(digits.iter().map(|&d| self.symbol(d)));
        // Batch symbols into a small stack buffer to call `write_str` rarely.
        let mut buf = [0u8; 256];
        let mut len = 0;
        for c in symbols {
            if len + 4 > buf.len() {
                out.write_str(core::str::from_utf8(&buf[..len]).map_err(|_| fmt::Error)?)?;
                len = 0;
            }
            len += c.encode_utf8(&mut buf[len..]).len();
        }
        out.write_str(core::str::from_utf8(&buf[..len]).map_err(|_| fmt::Error)?)
    }

    /// A [`Display`](fmt::Display) wrapper that writes the encoding of
    /// `bytes` without building a `String` first.
    ///
    /// ```
    /// let shown = format!("<{}>", utilify_base58::Alphabet::BITCOIN.display(b"Hello World!"));
    /// assert_eq!(shown, "<2NEpo7TZRRrLZSi2U>");
    /// ```
    pub const fn display<'a>(&'a self, bytes: &'a [u8]) -> crate::Base58Display<'a> {
        crate::Base58Display::new(self, bytes)
    }

    /// Decodes Base58 text (draft-msporny-base58-03 §4), strictly: every
    /// character must be in the alphabet (no whitespace skipping), and each
    /// leading first-symbol becomes a zero byte.
    ///
    /// Accepts `&str`, `String`, `&[u8]` or anything else that is bytes;
    /// non-UTF-8 input is rejected with [`DecodeErrorKind::InvalidUtf8`]
    /// unless an invalid character comes earlier.
    pub fn decode(&self, input: impl AsRef<[u8]>) -> Result<Vec<u8>, DecodeError> {
        let mut out = Vec::new();
        self.decode_into(input, &mut out)?;
        Ok(out)
    }

    /// Appends the decoding of `input` to `out` and returns the number of
    /// bytes appended. On error `out` is left unchanged.
    ///
    /// ```
    /// let mut buf = vec![0xff];
    /// utilify_base58::Alphabet::BITCOIN.decode_into("5R", &mut buf)?;
    /// assert_eq!(buf, [0xff, 1, 0]);
    /// # Ok::<(), utilify_base58::DecodeError>(())
    /// ```
    pub fn decode_into(
        &self,
        input: impl AsRef<[u8]>,
        out: &mut Vec<u8>,
    ) -> Result<usize, DecodeError> {
        let text = inplace::validate(self, input.as_ref())?;
        if text.len() <= IN_PLACE_MAX {
            let mut buf = [0u8; IN_PLACE_MAX];
            if let Some(n) = inplace::decode_in_place(inplace::digits(self, text), &mut buf) {
                out.extend_from_slice(&buf[..n]);
                return Ok(n);
            }
        }
        let bytes = self.convert_validated(text);
        out.extend_from_slice(&bytes);
        Ok(bytes.len())
    }

    /// Sub-quadratic decoding of validated text.
    fn convert_validated(&self, text: &str) -> Vec<u8> {
        let digits: Vec<u8> = inplace::digits(self, text).collect();
        let zeros = digits.iter().take_while(|&&d| d == 0).count();
        let mut bytes = alloc::vec![0u8; zeros];
        bytes.extend(crate::convert::digits_to_bytes(&digits[zeros..]));
        bytes
    }

    /// Leading zero count and base-58 digits of the rest (sub-quadratic).
    fn significant_digits(&self, parts: &[&[u8]]) -> (usize, Vec<u8>) {
        let joined;
        let bytes: &[u8] = match parts {
            [one] => one,
            _ => {
                joined = parts.concat();
                &joined
            }
        };
        let zeros = bytes.iter().take_while(|&&b| b == 0).count();
        (zeros, crate::convert::bytes_to_digits(&bytes[zeros..]))
    }

    /// Writes `zeros` first symbols and then `digits` into `out`.
    fn write_symbols(&self, zeros: usize, digits: &[u8], out: &mut [u8]) -> Option<usize> {
        let zero = self.symbols[0];
        let total = digits
            .iter()
            .try_fold(zeros.checked_mul(zero.len_utf8())?, |acc: usize, &d| {
                acc.checked_add(self.symbol(d).len_utf8())
            })?;
        if total > out.len() {
            return None;
        }
        let mut pos = 0;
        for c in core::iter::repeat_n(zero, zeros).chain(digits.iter().map(|&d| self.symbol(d))) {
            pos += c.encode_utf8(&mut out[pos..]).len();
        }
        Some(pos)
    }

    fn symbol(&self, digit: u8) -> char {
        self.symbols[usize::from(digit % 58)]
    }
}

impl Default for Alphabet {
    /// The Bitcoin alphabet.
    fn default() -> Self {
        Self::BITCOIN
    }
}

impl fmt::Debug for Alphabet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Symbols<'a>(&'a Alphabet);
        impl fmt::Debug for Symbols<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_char('"')?;
                for c in self.0.symbols {
                    write!(f, "{}", c.escape_debug())?;
                }
                f.write_char('"')
            }
        }
        f.debug_tuple("Alphabet").field(&Symbols(self)).finish()
    }
}

impl fmt::Display for Alphabet {
    /// Writes the 58 symbols in digit order.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.symbols.iter().try_for_each(|&c| f.write_char(c))
    }
}

impl FromStr for Alphabet {
    type Err = AlphabetError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<&str> for Alphabet {
    type Error = AlphabetError;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        Self::new(s)
    }
}

impl TryFrom<&[char]> for Alphabet {
    type Error = AlphabetError;

    fn try_from(symbols: &[char]) -> Result<Self, Self::Error> {
        Self::from_chars(symbols)
    }
}
