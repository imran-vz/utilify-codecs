//! Base-85 over alphabets of arbitrary Unicode characters.
//!
//! [`Alphabet`] and [`Options`](crate::Options) work on ASCII bytes, which
//! covers every specified base-85 variant. This module is the extension for
//! alphabets of any 85 distinct Unicode scalar values: it encodes to
//! `String` / [`fmt::Write`] and decodes from `&str`, with the same group
//! arithmetic (PLRM 3rd ed. §3.13.3: 4 bytes ↔ 5 base-85 digits,
//! big-endian; a final group of n bytes ↔ n + 1 digits) and an optional
//! all-zero-group shorthand like Ascii85's `z`.

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};
use core::fmt;
use core::str::FromStr;

#[cfg(feature = "alloc")]
use crate::engine::StagedVec;
use crate::engine::{CountSink, Sink, SliceSink, is_ps_whitespace};
use crate::{Alphabet, Error, ErrorKind, Result};

const NONE: u8 = 0xFF;

/// An ordered set of 85 distinct Unicode scalar values (`char`s); symbol
/// `i` encodes digit `i`.
///
/// Each symbol is exactly one `char`: a character that displays as one
/// glyph but is several scalar values (an emoji with a variation selector
/// or skin-tone modifier, a letter with a combining accent) cannot be a
/// symbol. Lookup is a table for ASCII symbols and a binary search
/// otherwise, so decoding stays linear.
///
/// ```
/// use utilify_base85::UnicodeAlphabet;
/// // 85 consecutive CJK ideographs.
/// let cjk: UnicodeAlphabet = ('\u{4E00}'..'\u{4E55}').collect::<String>().parse()?;
/// assert_eq!(cjk.value('\u{4E01}'), Some(1));
/// assert_eq!(cjk.symbols()[84], '\u{4E54}');
/// # Ok::<(), utilify_base85::Error>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnicodeAlphabet {
    symbols: [char; 85],
    /// Digit of each ASCII symbol, or `NONE`.
    ascii: [u8; 128],
    /// All symbols sorted by code point, with their digits.
    sorted: [char; 85],
    sorted_digits: [u8; 85],
    /// The longest UTF-8 encoding of a symbol, in bytes.
    max_len: u8,
}

impl UnicodeAlphabet {
    /// [`Alphabet::ASCII85`] (PLRM 3rd ed. §3.13.3).
    pub const ASCII85: UnicodeAlphabet = UnicodeAlphabet::from_ascii(&Alphabet::ASCII85);
    /// [`Alphabet::Z85`] (ZMQ RFC 32/Z85).
    pub const Z85: UnicodeAlphabet = UnicodeAlphabet::from_ascii(&Alphabet::Z85);
    /// [`Alphabet::RFC1924`] (RFC 1924 §4.2).
    pub const RFC1924: UnicodeAlphabet = UnicodeAlphabet::from_ascii(&Alphabet::RFC1924);

    /// An alphabet from exactly 85 distinct characters, digit 0 first.
    /// Usable in constants.
    ///
    /// Fails with [`ErrorKind::AlphabetLength`] or, naming the first
    /// character that repeats an earlier one, [`ErrorKind::DuplicateChar`].
    ///
    /// ```
    /// use utilify_base85::{ErrorKind, UnicodeAlphabet};
    /// let mut symbols: Vec<char> = ('\u{1F600}'..'\u{1F655}').collect();
    /// assert!(UnicodeAlphabet::new(&symbols).is_ok());
    /// symbols[9] = '\u{1F600}';
    /// assert_eq!(
    ///     UnicodeAlphabet::new(&symbols).unwrap_err().kind(),
    ///     ErrorKind::DuplicateChar { ch: '\u{1F600}' }
    /// );
    /// assert_eq!(
    ///     UnicodeAlphabet::new(&['a', 'b']).unwrap_err().kind(),
    ///     ErrorKind::AlphabetLength { len: 2 }
    /// );
    /// ```
    pub const fn new(symbols: &[char]) -> Result<UnicodeAlphabet, Error> {
        if symbols.len() != 85 {
            return Err(Error::bare(ErrorKind::AlphabetLength {
                len: symbols.len(),
            }));
        }
        let mut array = ['\0'; 85];
        let mut i = 0;
        while i < 85 {
            let c = symbols[i];
            let mut j = 0;
            while j < i {
                if array[j] as u32 == c as u32 {
                    return Err(Error::bare(ErrorKind::DuplicateChar { ch: c }));
                }
                j += 1;
            }
            array[i] = c;
            i += 1;
        }
        Ok(UnicodeAlphabet::build(array))
    }

    /// The same symbols as an ASCII [`Alphabet`].
    #[must_use]
    pub const fn from_ascii(alphabet: &Alphabet) -> UnicodeAlphabet {
        let mut array = ['\0'; 85];
        let mut i = 0;
        while i < 85 {
            array[i] = alphabet.symbols()[i] as char;
            i += 1;
        }
        UnicodeAlphabet::build(array)
    }

    /// Builds the lookup tables. Callers guarantee 85 distinct symbols.
    const fn build(symbols: [char; 85]) -> UnicodeAlphabet {
        let mut ascii = [NONE; 128];
        let mut sorted = symbols;
        let mut sorted_digits = [0u8; 85];
        let mut max_len = 1u8;
        let mut i = 0;
        while i < 85 {
            let c = symbols[i];
            if (c as u32) < 128 {
                ascii[c as usize] = i as u8;
            }
            if c.len_utf8() as u8 > max_len {
                max_len = c.len_utf8() as u8;
            }
            sorted_digits[i] = i as u8;
            i += 1;
        }
        // Insertion sort by code point (85 elements, const context).
        let mut i = 1;
        while i < 85 {
            let c = sorted[i];
            let d = sorted_digits[i];
            let mut j = i;
            while j > 0 && sorted[j - 1] as u32 > c as u32 {
                sorted[j] = sorted[j - 1];
                sorted_digits[j] = sorted_digits[j - 1];
                j -= 1;
            }
            sorted[j] = c;
            sorted_digits[j] = d;
            i += 1;
        }
        UnicodeAlphabet {
            symbols,
            ascii,
            sorted,
            sorted_digits,
            max_len,
        }
    }

    /// The 85 symbols, digit 0 first.
    #[must_use]
    pub const fn symbols(&self) -> &[char; 85] {
        &self.symbols
    }

    /// The digit value of `ch`, if it is a symbol of this alphabet.
    #[inline]
    #[must_use]
    pub const fn value(&self, ch: char) -> Option<u8> {
        let c = ch as u32;
        if c < 128 {
            return match self.ascii[c as usize] {
                NONE => None,
                v => Some(v),
            };
        }
        let (mut lo, mut hi) = (0usize, 85usize);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let m = self.sorted[mid] as u32;
            if m == c {
                return Some(self.sorted_digits[mid]);
            } else if m < c {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        None
    }

    /// Whether `ch` is a symbol of this alphabet.
    #[inline]
    #[must_use]
    pub const fn contains(&self, ch: char) -> bool {
        self.value(ch).is_some()
    }

    /// Whether every symbol is ASCII.
    #[must_use]
    pub const fn is_ascii(&self) -> bool {
        self.max_len == 1
    }

    /// The equivalent ASCII [`Alphabet`] (for the byte-oriented
    /// [`Options`](crate::Options), streams and serde helpers), if every
    /// symbol is ASCII.
    ///
    /// ```
    /// use utilify_base85::{Alphabet, UnicodeAlphabet};
    /// assert_eq!(UnicodeAlphabet::Z85.to_ascii(), Some(Alphabet::Z85));
    /// ```
    #[must_use]
    pub const fn to_ascii(&self) -> Option<Alphabet> {
        if !self.is_ascii() {
            return None;
        }
        let mut bytes = [0u8; 85];
        let mut i = 0;
        while i < 85 {
            bytes[i] = self.symbols[i] as u8;
            i += 1;
        }
        match Alphabet::new(&bytes) {
            Ok(a) => Some(a),
            Err(_) => None,
        }
    }

    #[inline]
    fn symbol(&self, digit: u32) -> char {
        self.symbols[digit as usize % 85]
    }

    /// Same as [`UnicodeAlphabet::new`] on the characters of an iterator,
    /// without allocating.
    fn from_chars(chars: impl Iterator<Item = char>) -> Result<UnicodeAlphabet, Error> {
        let mut array = ['\0'; 85];
        let mut len = 0usize;
        for c in chars {
            if let Some(slot) = array.get_mut(len) {
                *slot = c;
            }
            len = len.saturating_add(1);
        }
        if len != 85 {
            return Err(Error::bare(ErrorKind::AlphabetLength { len }));
        }
        UnicodeAlphabet::new(&array)
    }
}

impl fmt::Debug for UnicodeAlphabet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnicodeAlphabet(\"")?;
        for c in self.symbols {
            write!(f, "{}", c.escape_debug())?;
        }
        f.write_str("\")")
    }
}

impl fmt::Display for UnicodeAlphabet {
    /// The 85 symbols, digit 0 first.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.symbols {
            fmt::Write::write_char(f, c)?;
        }
        Ok(())
    }
}

impl Default for UnicodeAlphabet {
    /// [`UnicodeAlphabet::ASCII85`].
    fn default() -> Self {
        UnicodeAlphabet::ASCII85
    }
}

impl FromStr for UnicodeAlphabet {
    type Err = Error;

    /// Same as [`UnicodeAlphabet::new`] on the string's characters
    /// ([`ErrorKind::AlphabetLength`] counts characters, not bytes).
    fn from_str(s: &str) -> Result<UnicodeAlphabet, Error> {
        UnicodeAlphabet::from_chars(s.chars())
    }
}

impl TryFrom<&str> for UnicodeAlphabet {
    type Error = Error;

    /// Same as [`FromStr`].
    fn try_from(s: &str) -> Result<UnicodeAlphabet, Error> {
        s.parse()
    }
}

impl TryFrom<&[char]> for UnicodeAlphabet {
    type Error = Error;

    /// Same as [`UnicodeAlphabet::new`].
    fn try_from(symbols: &[char]) -> Result<UnicodeAlphabet, Error> {
        UnicodeAlphabet::new(symbols)
    }
}

impl From<Alphabet> for UnicodeAlphabet {
    /// Same as [`UnicodeAlphabet::from_ascii`].
    fn from(alphabet: Alphabet) -> UnicodeAlphabet {
        UnicodeAlphabet::from_ascii(&alphabet)
    }
}

impl AsRef<[char]> for UnicodeAlphabet {
    fn as_ref(&self) -> &[char] {
        &self.symbols
    }
}

/// Encoding and decoding options for a [`UnicodeAlphabet`]: text is a
/// `String` / `&str` of alphabet characters.
///
/// The group arithmetic is that of PLRM 3rd ed. §3.13.3 (4 bytes ↔ 5
/// digits, big-endian, groups above 2^32 − 1 rejected). Options:
///
/// - [`zero_group`](Self::zero_group): one character for an all-zero full
///   group, like Ascii85's `z` (written only for full groups, accepted only
///   between groups); default none.
/// - [`partial`](Self::partial): a final group of n bytes ↔ n + 1 symbols
///   (Ascii85); off means strict Z85-style lengths. Default on.
/// - [`ignore_whitespace`](Self::ignore_whitespace): the decoder skips
///   PostScript white space (NUL, TAB, LF, FF, CR, SP). Default off.
/// - [`skip_invalid`](Self::skip_invalid): the decoder drops every other
///   character. Default off.
///
/// There are no delimiters, no space shorthand and no line breaking; use
/// [`Options`](crate::Options) for those with an ASCII alphabet.
///
/// ```
/// use utilify_base85::{UnicodeAlphabet, UnicodeOptions};
/// let symbols: String = ('\u{1F600}'..'\u{1F655}').collect(); // 85 emoji
/// let opts = UnicodeOptions::new(symbols.parse()?).zero_group(Some('\u{2205}')); // '∅'
/// let text = opts.encode([0, 0, 0, 0, 0xFF])?;
/// assert_eq!(text, "\u{2205}\u{1F651}\u{1F651}");
/// assert_eq!(opts.decode(&text)?, [0, 0, 0, 0, 0xFF]);
/// # Ok::<(), utilify_base85::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnicodeOptions {
    alphabet: UnicodeAlphabet,
    zero_group: Option<char>,
    partial: bool,
    whitespace: bool,
    skip_invalid: bool,
}

impl Default for UnicodeOptions {
    /// `UnicodeOptions::new(UnicodeAlphabet::ASCII85)`.
    fn default() -> Self {
        UnicodeOptions::new(UnicodeAlphabet::ASCII85)
    }
}

/// Counts the UTF-8 length of formatted text.
struct LenCounter(usize);

impl fmt::Write for LenCounter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0 = self.0.saturating_add(s.len());
        Ok(())
    }
}

impl UnicodeOptions {
    /// Options for `alphabet`: no shorthand, partial final groups allowed,
    /// strict decoding (no white space, no skipping).
    #[must_use]
    pub const fn new(alphabet: UnicodeAlphabet) -> Self {
        UnicodeOptions {
            alphabet,
            zero_group: None,
            partial: true,
            whitespace: false,
            skip_invalid: false,
        }
    }

    /// Use a different alphabet.
    #[must_use]
    pub const fn alphabet(mut self, alphabet: UnicodeAlphabet) -> Self {
        self.alphabet = alphabet;
        self
    }

    /// The character standing for an all-zero full group (like Ascii85's
    /// `z`), or `None`. Any character that is not an alphabet symbol (nor
    /// ignored white space) is allowed.
    #[must_use]
    pub const fn zero_group(mut self, ch: Option<char>) -> Self {
        self.zero_group = ch;
        self
    }

    /// Allow a partial final group (n bytes ↔ n + 1 symbols, n = 1..=3).
    /// When off, data must be a multiple of 4 bytes and text a multiple of
    /// 5 symbols (as in ZMQ RFC 32).
    #[must_use]
    pub const fn partial(mut self, allow: bool) -> Self {
        self.partial = allow;
        self
    }

    /// Whether the decoder ignores PostScript white space (PLRM 3rd ed.
    /// Table 3.1: NUL, TAB, LF, FF, CR, SP). Other Unicode white space is
    /// not ignored.
    #[must_use]
    pub const fn ignore_whitespace(mut self, ignore: bool) -> Self {
        self.whitespace = ignore;
        self
    }

    /// Whether the decoder silently drops characters that are neither
    /// symbols nor the shorthand. A lenient extension.
    #[must_use]
    pub const fn skip_invalid(mut self, skip: bool) -> Self {
        self.skip_invalid = skip;
        self
    }

    /// The configured alphabet.
    #[must_use]
    pub const fn get_alphabet(&self) -> &UnicodeAlphabet {
        &self.alphabet
    }

    /// The all-zero group shorthand.
    #[must_use]
    pub const fn get_zero_group(&self) -> Option<char> {
        self.zero_group
    }

    /// Whether partial final groups are allowed.
    #[must_use]
    pub const fn get_partial(&self) -> bool {
        self.partial
    }

    /// Whether the decoder ignores white space.
    #[must_use]
    pub const fn get_ignore_whitespace(&self) -> bool {
        self.whitespace
    }

    /// Whether the decoder skips invalid characters.
    #[must_use]
    pub const fn get_skip_invalid(&self) -> bool {
        self.skip_invalid
    }

    /// Checks the options: the shorthand must not be an alphabet symbol
    /// ([`ErrorKind::ShorthandCharInAlphabet`]), and with
    /// `ignore_whitespace` neither a symbol
    /// ([`ErrorKind::WhitespaceInAlphabet`]) nor the shorthand
    /// ([`ErrorKind::InvalidShorthand`]) may be white space. Every encoder
    /// and decoder calls it.
    ///
    /// ```
    /// use utilify_base85::{ErrorKind, UnicodeAlphabet, UnicodeOptions};
    /// let opts = UnicodeOptions::new(UnicodeAlphabet::ASCII85).zero_group(Some('!'));
    /// assert_eq!(opts.validate().unwrap_err().kind(), ErrorKind::ShorthandCharInAlphabet { ch: '!' });
    /// ```
    pub fn validate(&self) -> Result<()> {
        if self.whitespace {
            for &c in self.alphabet.symbols() {
                if let Some(byte) = ps_whitespace(c) {
                    return Err(Error::bare(ErrorKind::WhitespaceInAlphabet { byte }));
                }
            }
        }
        if let Some(z) = self.zero_group {
            if self.alphabet.contains(z) {
                return Err(Error::bare(ErrorKind::ShorthandCharInAlphabet { ch: z }));
            }
            if let (true, Some(byte)) = (self.whitespace, ps_whitespace(z)) {
                return Err(Error::bare(ErrorKind::InvalidShorthand { byte }));
            }
        }
        Ok(())
    }

    fn check_encode(&self, data: &[u8]) -> Result<()> {
        self.validate()?;
        if !self.partial && data.len() % 4 != 0 {
            return Err(Error::bare(ErrorKind::InvalidInputLength {
                len: data.len() as u64,
            }));
        }
        Ok(())
    }

    #[inline]
    fn digits(&self, mut v: u32) -> [char; 5] {
        let mut d = ['\0'; 5];
        for x in d.iter_mut().rev() {
            *x = self.alphabet.symbol(v % 85);
            v /= 85;
        }
        d
    }

    /// Encodes `data` (already checked) into `out`.
    fn write_to<W: fmt::Write + ?Sized>(&self, data: &[u8], out: &mut W) -> fmt::Result {
        let mut chunks = data.chunks_exact(4);
        for c in &mut chunks {
            let v = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
            match self.zero_group {
                Some(z) if v == 0 => out.write_char(z)?,
                _ => {
                    for ch in self.digits(v) {
                        out.write_char(ch)?;
                    }
                }
            }
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut g = [0u8; 4];
            g[..rest.len()].copy_from_slice(rest);
            // PLRM §3.13.3: the shorthand never stands for a partial group.
            for &ch in &self.digits(u32::from_be_bytes(g))[..=rest.len()] {
                out.write_char(ch)?;
            }
        }
        Ok(())
    }

    /// Encodes `data` to a `String`.
    ///
    /// Fails only on invalid options or, when partial groups are disabled,
    /// on a length that is not a multiple of 4.
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn encode(&self, data: impl AsRef<[u8]>) -> Result<String> {
        let mut s = String::new();
        self.encode_into(data, &mut s)?;
        Ok(s)
    }

    /// Encodes `data`, appending to `out`. Returns the number of bytes
    /// (not characters) appended; on error `out` is unchanged.
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn encode_into(&self, data: impl AsRef<[u8]>, out: &mut String) -> Result<usize> {
        let data = data.as_ref();
        let len = self.encoded_len(data)?;
        out.reserve(len);
        let start = out.len();
        // Writing to a `String` cannot fail.
        let _ = self.write_to(data, out);
        Ok(out.len() - start)
    }

    /// A [`Display`](core::fmt::Display) wrapper that encodes `data` while
    /// formatting, without allocating (works with `no_std`). Fails on the
    /// same errors as [`encode`](Self::encode).
    ///
    /// ```
    /// use utilify_base85::{UnicodeAlphabet, UnicodeOptions};
    /// let opts = UnicodeOptions::new(UnicodeAlphabet::Z85).partial(false);
    /// let frame = [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B];
    /// assert_eq!(format!("{}", opts.display(&frame)?), "HelloWorld");
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    pub fn display<'a>(&'a self, data: &'a [u8]) -> Result<UnicodeDisplay<'a>> {
        self.check_encode(data)?;
        Ok(UnicodeDisplay { opts: self, data })
    }

    /// The exact length in bytes (UTF-8) of the encoding of `data`.
    /// Saturates at `usize::MAX`.
    pub fn encoded_len(&self, data: impl AsRef<[u8]>) -> Result<usize> {
        let data = data.as_ref();
        self.check_encode(data)?;
        let mut n = LenCounter(0);
        let _ = self.write_to(data, &mut n);
        Ok(n.0)
    }

    /// An upper bound on the encoded length in bytes (UTF-8) of `len`
    /// bytes of data; `None` if it overflows `usize`. Does not check the
    /// options.
    #[must_use]
    pub const fn max_encoded_len(&self, len: usize) -> Option<usize> {
        let groups = match (len / 4).checked_mul(5) {
            Some(g) => g,
            None => return None,
        };
        let rem = len % 4;
        let symbols = groups + if rem > 0 { rem + 1 } else { 0 };
        // A shorthand (at most 4 bytes) replaces 5 symbols, so it never
        // makes the text longer.
        symbols.checked_mul(self.alphabet.max_len as usize)
    }

    /// Decodes `text` into `s`.
    fn decode_sink<S: Sink>(&self, text: &str, s: &mut S) -> Result<()> {
        self.validate()?;
        let mut acc = 0u64;
        let mut n = 0usize;
        let (mut group_byte, mut group_char) = (0u64, 0u64);
        for (ci, (bi, ch)) in text.char_indices().enumerate() {
            let (bi, ci) = (bi as u64, ci as u64);
            if let Some(v) = self.alphabet.value(ch) {
                if n == 0 {
                    (group_byte, group_char) = (bi, ci);
                }
                acc = acc * 85 + u64::from(v);
                n += 1;
                if n == 5 {
                    let g = group_bytes(acc, group_byte, group_char)?;
                    acc = 0;
                    n = 0;
                    s.put(&g)?;
                }
                continue;
            }
            if Some(ch) == self.zero_group {
                if n != 0 {
                    return Err(Error::at_char(
                        ErrorKind::MisplacedShorthandChar { ch },
                        bi,
                        ci,
                    ));
                }
                s.put(&[0; 4])?;
                continue;
            }
            if self.skip_invalid || (self.whitespace && ps_whitespace(ch).is_some()) {
                continue;
            }
            return Err(Error::at_char(ErrorKind::InvalidChar { ch }, bi, ci));
        }
        if n == 0 {
            return Ok(());
        }
        if !self.partial {
            return Err(Error::at_char(
                ErrorKind::IncompleteGroup,
                group_byte,
                group_char,
            ));
        }
        if n == 1 {
            return Err(Error::at_char(
                ErrorKind::TruncatedGroup,
                group_byte,
                group_char,
            ));
        }
        // PLRM §3.13.3: pad with the highest digit, keep n - 1 bytes.
        for _ in n..5 {
            acc = acc * 85 + 84;
        }
        let g = group_bytes(acc, group_byte, group_char)?;
        s.put(&g[..n - 1])
    }

    /// Decodes `text`. Error positions are the byte offset in `text`
    /// ([`Error::position`]) and the character index
    /// ([`Error::char_index`]).
    ///
    /// ```
    /// use utilify_base85::{ErrorKind, UnicodeAlphabet, UnicodeOptions};
    /// let alphabet: UnicodeAlphabet = ('α'..='ω').chain('Α'..='Ω').chain('a'..='z').chain('1'..='9')
    ///     .collect::<String>().parse()?;
    /// let opts = UnicodeOptions::new(alphabet).zero_group(Some('·'));
    /// let text = opts.encode(b"\0\0\0\0Hi")?;
    /// assert_eq!(opts.decode(&text)?, b"\0\0\0\0Hi");
    /// let err = opts.decode("αβ·").unwrap_err();
    /// assert_eq!(err.kind(), ErrorKind::MisplacedShorthandChar { ch: '·' });
    /// assert_eq!((err.position(), err.char_index()), (Some(4), Some(2)));
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn decode(&self, text: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.decode_into(text, &mut out)?;
        Ok(out)
    }

    /// Decodes `text`, appending to `out`. Returns the number of bytes
    /// appended; on error `out` is restored to its original length (it
    /// grows only with validated output, staged in 4 KiB chunks).
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn decode_into(&self, text: &str, out: &mut Vec<u8>) -> Result<usize> {
        let start = out.len();
        let mut sink = StagedVec::new(out);
        match self.decode_sink(text, &mut sink) {
            Ok(()) => {
                sink.flush();
                Ok(out.len() - start)
            }
            Err(e) => {
                out.truncate(start);
                Err(e)
            }
        }
    }

    /// Decodes `text` into `out`, returning the number of bytes written.
    /// Fails with [`ErrorKind::OutputTooSmall`] when `out` is too short
    /// ([`max_decoded_len`](Self::max_decoded_len) of `text.len()` is
    /// always enough). On error the contents of `out` are unspecified.
    pub fn decode_to_slice(&self, text: &str, out: &mut [u8]) -> Result<usize> {
        let mut sink = SliceSink { buf: out, len: 0 };
        self.decode_sink(text, &mut sink)?;
        Ok(sink.len)
    }

    /// The exact decoded length of `text`, validating it fully (the same
    /// errors as [`decode`](Self::decode)) without writing output.
    pub fn decoded_len(&self, text: &str) -> Result<usize> {
        let mut sink = CountSink(0);
        self.decode_sink(text, &mut sink)?;
        Ok(sink.0)
    }

    /// An upper bound on the decoded length of `len` bytes of text (every
    /// symbol is at least one byte; 4 × `len` with a shorthand). Saturates
    /// at `usize::MAX`.
    #[must_use]
    pub const fn max_decoded_len(&self, len: usize) -> usize {
        if self.zero_group.is_some() {
            len.saturating_mul(4)
        } else {
            len / 5 * 4 + (len % 5).saturating_sub(1)
        }
    }
}

/// The PostScript white-space byte `c` is, if any.
#[inline]
fn ps_whitespace(c: char) -> Option<u8> {
    u8::try_from(c).ok().filter(|&b| is_ps_whitespace(b))
}

/// The four bytes of a group value; values above 2^32 - 1 are an error.
#[inline]
fn group_bytes(acc: u64, byte: u64, ch: u64) -> Result<[u8; 4]> {
    u32::try_from(acc)
        .map(u32::to_be_bytes)
        .map_err(|_| Error::at_char(ErrorKind::Overflow, byte, ch))
}

/// Formats bytes as base-85 text in a [`UnicodeAlphabet`] without
/// allocating; made by [`UnicodeOptions::display`], which has already
/// checked the options and length.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnicodeDisplay<'a> {
    opts: &'a UnicodeOptions,
    data: &'a [u8],
}

impl<'a> UnicodeDisplay<'a> {
    /// The bytes being displayed.
    #[must_use]
    pub const fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The options used.
    #[must_use]
    pub const fn options(&self) -> &'a UnicodeOptions {
        self.opts
    }
}

impl fmt::Display for UnicodeDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.opts.write_to(self.data, f)
    }
}
