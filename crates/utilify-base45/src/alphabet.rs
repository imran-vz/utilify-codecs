//! The 45-symbol alphabet (RFC 9285, Section 4.2, Table 1) and custom
//! alphabets.

use crate::error::AlphabetError;
use core::fmt;

/// Marker in the ASCII lookup table for "not in the alphabet".
const ABSENT: u8 = 0xFF;

/// A Base45 alphabet: 45 distinct Unicode scalar values, where the symbol at
/// index `i` encodes the base-45 digit `i`.
///
/// [`Alphabet::RFC9285`] is the alphabet of RFC 9285, Section 4.2 (Table 1):
/// `0`–`9`, `A`–`Z`, space, `$ % * + - . / :`. Custom alphabets may use any
/// Unicode characters; they are validated for length and uniqueness, and can
/// be built in a `const`:
///
/// ```
/// use utilify_base45::Alphabet;
///
/// const GREEK: Alphabet =
///     match Alphabet::new("αβγδεζηθικλμνξοπρστυφχψωABCDEFGHIJKLMNOPQRSTU") {
///         Ok(a) => a,
///         Err(_) => panic!("invalid alphabet"),
///     };
/// assert_eq!(GREEK.symbol(1), 'β');
/// assert_eq!(GREEK.value_of('A'), Some(24));
/// assert!(Alphabet::new("ABC").is_err());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Alphabet {
    symbols: [char; 45],
    /// Digit value for each ASCII character, or [`ABSENT`].
    ascii: [u8; 128],
    /// Non-ASCII symbols sorted by character, with their digit values; only
    /// the first `n_other` entries are meaningful.
    other: [(char, u8); 45],
    n_other: u8,
    /// Widest symbol in UTF-8 bytes (1 to 4).
    max_width: u8,
    /// Whether every symbol has the same UTF-8 width.
    uniform_width: bool,
}

/// Decodes the scalar value starting at byte `i` of a valid UTF-8 string,
/// returning it and its length.
const fn char_at(b: &[u8], i: usize) -> (char, usize) {
    let lead = b[i] as u32;
    let (mut cp, len) = if lead < 0x80 {
        (lead, 1)
    } else if lead < 0xE0 {
        (lead & 0x1F, 2)
    } else if lead < 0xF0 {
        (lead & 0x0F, 3)
    } else {
        (lead & 0x07, 4)
    };
    let mut k = 1;
    while k < len {
        cp = (cp << 6) | (b[i + k] as u32 & 0x3F);
        k += 1;
    }
    // `b` is valid UTF-8, so `cp` is a scalar value.
    match char::from_u32(cp) {
        Some(c) => (c, len),
        None => (char::REPLACEMENT_CHARACTER, len),
    }
}

impl Alphabet {
    /// The RFC 9285 alphabet (Section 4.2, Table 1).
    pub const RFC9285: Alphabet = Alphabet::build([
        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H',
        'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
        ' ', '$', '%', '*', '+', '-', '.', '/', ':',
    ]);

    /// Builds an alphabet from a string of exactly 45 distinct characters
    /// (Unicode scalar values, not bytes). Usable in `const` context.
    pub const fn new(symbols: &str) -> Result<Alphabet, AlphabetError> {
        let bytes = symbols.as_bytes();
        let mut arr = ['\0'; 45];
        let mut length = 0usize;
        let mut i = 0usize;
        while i < bytes.len() {
            let (c, len) = char_at(bytes, i);
            if length < 45 {
                arr[length] = c;
            }
            length += 1;
            i += len;
        }
        if length != 45 {
            return Err(AlphabetError::WrongLength { length });
        }
        Alphabet::from_symbols(arr)
    }

    /// Builds an alphabet from 45 characters, which must be distinct. Usable
    /// in `const` context.
    pub const fn from_symbols(symbols: [char; 45]) -> Result<Alphabet, AlphabetError> {
        let mut second = 1;
        while second < 45 {
            let mut first = 0;
            while first < second {
                if symbols[first] as u32 == symbols[second] as u32 {
                    return Err(AlphabetError::DuplicateSymbol {
                        symbol: symbols[second],
                        first,
                        second,
                    });
                }
                first += 1;
            }
            second += 1;
        }
        Ok(Alphabet::build(symbols))
    }

    /// Assumes `symbols` are distinct.
    const fn build(symbols: [char; 45]) -> Alphabet {
        let mut ascii = [ABSENT; 128];
        let mut other = [('\0', 0u8); 45];
        let mut n_other = 0usize;
        let mut max_width = 1usize;
        let mut uniform_width = true;
        let first_width = symbols[0].len_utf8();
        let mut i = 0;
        while i < 45 {
            let c = symbols[i];
            let w = c.len_utf8();
            if w > max_width {
                max_width = w;
            }
            if w != first_width {
                uniform_width = false;
            }
            if (c as u32) < 128 {
                ascii[c as usize] = i as u8;
            } else {
                // Insertion into the sorted prefix of `other`.
                let mut j = n_other;
                while j > 0 && other[j - 1].0 as u32 > c as u32 {
                    other[j] = other[j - 1];
                    j -= 1;
                }
                other[j] = (c, i as u8);
                n_other += 1;
            }
            i += 1;
        }
        Alphabet {
            symbols,
            ascii,
            other,
            n_other: n_other as u8,
            max_width: max_width as u8,
            uniform_width,
        }
    }

    /// The 45 symbols, indexed by digit value.
    #[must_use]
    pub const fn symbols(&self) -> &[char; 45] {
        &self.symbols
    }

    /// The symbol for digit `value`.
    ///
    /// # Panics
    ///
    /// If `value >= 45`.
    #[must_use]
    pub const fn symbol(&self, value: u8) -> char {
        self.symbols[value as usize]
    }

    /// The digit value of `c`, or `None` if `c` is not in the alphabet.
    #[inline]
    #[must_use]
    pub fn value_of(&self, c: char) -> Option<u8> {
        if c.is_ascii() {
            self.ascii_value(c as u8)
        } else {
            let other = &self.other[..usize::from(self.n_other)];
            other
                .binary_search_by_key(&c, |&(s, _)| s)
                .ok()
                .map(|i| other[i].1)
        }
    }

    /// The digit value of ASCII byte `b` (`b < 128`).
    #[inline]
    pub(crate) fn ascii_value(&self, b: u8) -> Option<u8> {
        match self.ascii.get(usize::from(b)) {
            Some(&ABSENT) | None => None,
            Some(&v) => Some(v),
        }
    }

    /// Whether every symbol is ASCII (one byte in UTF-8).
    #[must_use]
    pub const fn is_ascii(&self) -> bool {
        self.n_other == 0
    }

    /// The widest symbol's length in UTF-8 bytes.
    #[cfg(feature = "alloc")]
    pub(crate) const fn max_width(&self) -> usize {
        self.max_width as usize
    }

    /// The common UTF-8 width of the symbols, if they all have the same.
    pub(crate) const fn uniform_width(&self) -> Option<usize> {
        if self.uniform_width {
            Some(self.symbols[0].len_utf8())
        } else {
            None
        }
    }
}

impl Default for Alphabet {
    fn default() -> Self {
        Alphabet::RFC9285
    }
}

impl fmt::Debug for Alphabet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Alphabet(\"")?;
        for c in &self.symbols {
            fmt::Display::fmt(&c.escape_debug(), f)?;
        }
        f.write_str("\")")
    }
}

impl fmt::Display for Alphabet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.symbols
            .iter()
            .try_for_each(|c| fmt::Write::write_char(f, *c))
    }
}

impl core::str::FromStr for Alphabet {
    type Err = AlphabetError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Alphabet::new(s)
    }
}

impl TryFrom<&str> for Alphabet {
    type Error = AlphabetError;
    fn try_from(s: &str) -> Result<Self, Self::Error> {
        Alphabet::new(s)
    }
}

impl TryFrom<[char; 45]> for Alphabet {
    type Error = AlphabetError;
    fn try_from(symbols: [char; 45]) -> Result<Self, Self::Error> {
        Alphabet::from_symbols(symbols)
    }
}
