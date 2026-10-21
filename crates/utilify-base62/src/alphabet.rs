//! The 62-symbol alphabet and its reverse lookup.

use core::fmt;
use core::str::FromStr;

use crate::error::{Error, ErrorKind};

/// Marks an ASCII byte that is not a symbol of the alphabet.
const NONE: u8 = 0xFF;

/// An ordered set of 62 distinct symbols; the symbol at index `d` stands for
/// the digit value `d` (0 to 61).
///
/// Two presets are provided as constants:
///
/// | Constant | Digits 0..=61 | Used by |
/// |---|---|---|
/// | [`Alphabet::GMP`] (default) | `0-9`, `A-Z`, `a-z` | GMP `mpz_get_str` for bases 37 to 62 |
/// | [`Alphabet::INVERTED`] | `0-9`, `a-z`, `A-Z` | many Base62 libraries and URL shorteners |
///
/// Custom alphabets may use any 62 distinct Unicode characters, built at
/// run time with [`Alphabet::new`] (or `parse`) or at compile time from
/// ASCII with [`Alphabet::from_ascii`]:
///
/// ```
/// use utilify_base62::Alphabet;
///
/// const SHUFFLED: Alphabet = match Alphabet::from_ascii(
///     b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
/// ) {
///     Ok(a) => a,
///     Err(_) => panic!("not a Base62 alphabet"),
/// };
/// assert_eq!(SHUFFLED.symbol(0), Some('a'));
/// let parsed: Alphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".parse()?;
/// assert_eq!(parsed, SHUFFLED);
/// # Ok::<(), utilify_base62::Error>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Alphabet {
    symbols: [char; 62],
    /// Digit value of each ASCII character, or [`NONE`].
    ascii: [u8; 128],
    /// Longest UTF-8 encoding of a symbol, in bytes (1 to 4).
    max_len: u8,
}

impl Alphabet {
    /// `0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz`: the
    /// digit order of GMP's `mpz_get_str` for bases 37 to 62 (GMP manual,
    /// section 5.4 "Conversion Functions",
    /// <https://gmplib.org/manual/Converting-Integers>). Its symbols are in
    /// code-point order, so with [`LeadingZeros::FixedWidth`](crate::LeadingZeros::FixedWidth)
    /// encoded text sorts like the bytes.
    pub const GMP: Alphabet =
        Alphabet::preset(b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz");

    /// `0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ`:
    /// lowercase before uppercase.
    pub const INVERTED: Alphabet =
        Alphabet::preset(b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ");

    /// Builds a preset whose validity the unit tests check.
    const fn preset(bytes: &[u8; 62]) -> Alphabet {
        match Alphabet::from_ascii(bytes) {
            Ok(alphabet) => alphabet,
            // Unreachable for the presets (see the tests); an invalid preset
            // would still give a usable table rather than a panic.
            Err(_) => Alphabet {
                symbols: ['\0'; 62],
                ascii: [NONE; 128],
                max_len: 1,
            },
        }
    }

    /// Builds an alphabet from 62 distinct ASCII bytes, in digit order. A
    /// `const fn`, so custom alphabets can be constants.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidSymbol`] at the offset of the first byte that is
    /// not ASCII (the byte shown as the character with that code point),
    /// [`ErrorKind::DuplicateSymbol`] if a byte repeats.
    pub const fn from_ascii(bytes: &[u8; 62]) -> Result<Alphabet, Error> {
        let mut symbols = ['\0'; 62];
        let mut ascii = [NONE; 128];
        let mut i = 0;
        while i < 62 {
            let b = bytes[i];
            if !b.is_ascii() {
                return Err(Error::at(ErrorKind::InvalidSymbol(b as char), i));
            }
            if ascii[b as usize] != NONE {
                return Err(Error::at(ErrorKind::DuplicateSymbol(b as char), i));
            }
            symbols[i] = b as char;
            ascii[b as usize] = i as u8;
            i += 1;
        }
        Ok(Alphabet {
            symbols,
            ascii,
            max_len: 1,
        })
    }

    /// Builds an alphabet from exactly 62 distinct characters, in digit order.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlphabetLength`] unless `symbols` has exactly 62
    /// characters, [`ErrorKind::DuplicateSymbol`] if one repeats.
    ///
    /// ```
    /// use utilify_base62::{Alphabet, ErrorKind};
    /// let a = Alphabet::new("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz")?;
    /// assert_eq!(a, Alphabet::GMP);
    /// assert_eq!(
    ///     Alphabet::new("0123").unwrap_err().kind(),
    ///     ErrorKind::AlphabetLength { len: 4 }
    /// );
    /// # Ok::<(), utilify_base62::Error>(())
    /// ```
    pub fn new(symbols: &str) -> Result<Alphabet, Error> {
        let len = symbols.chars().count();
        if len != 62 {
            return Err(Error::new(ErrorKind::AlphabetLength { len }, None));
        }
        let mut table = ['\0'; 62];
        let mut ascii = [NONE; 128];
        let mut max_len = 1;
        for (digit, (position, symbol)) in symbols.char_indices().enumerate() {
            if table[..digit].contains(&symbol) {
                return Err(Error::at(ErrorKind::DuplicateSymbol(symbol), position));
            }
            table[digit] = symbol;
            if symbol.is_ascii() {
                ascii[symbol as usize] = digit as u8;
            }
            max_len = max_len.max(symbol.len_utf8() as u8);
        }
        Ok(Alphabet {
            symbols: table,
            ascii,
            max_len,
        })
    }

    /// The 62 symbols in digit order.
    #[must_use]
    pub const fn symbols(&self) -> &[char; 62] {
        &self.symbols
    }

    /// The symbol for `digit`, or `None` if `digit > 61`.
    #[must_use]
    pub const fn symbol(&self, digit: u8) -> Option<char> {
        if digit < 62 {
            Some(self.symbols[digit as usize])
        } else {
            None
        }
    }

    /// The digit value of `symbol`, or `None` if it is not in the alphabet.
    #[must_use]
    pub fn digit(&self, symbol: char) -> Option<u8> {
        if symbol.is_ascii() {
            match self.ascii[symbol as usize] {
                NONE => None,
                d => Some(d),
            }
        } else if self.max_len > 1 {
            self.symbols
                .iter()
                .position(|&s| s == symbol)
                .map(|d| d as u8)
        } else {
            None
        }
    }

    /// Whether every symbol is ASCII (each encodes as one byte).
    #[must_use]
    pub const fn is_ascii(&self) -> bool {
        self.max_len == 1
    }

    /// The longest UTF-8 encoding of a symbol, in bytes (1 for ASCII
    /// alphabets, at most 4).
    #[must_use]
    pub const fn max_symbol_len(&self) -> usize {
        self.max_len as usize
    }

    /// Digit value of an ASCII byte (`b < 128`).
    pub(crate) fn ascii_digit(&self, b: u8) -> Option<u8> {
        match self.ascii.get(usize::from(b)) {
            Some(&NONE) | None => None,
            Some(&d) => Some(d),
        }
    }

    /// The symbol for a digit known to be below 62.
    pub(crate) fn sym(&self, digit: u8) -> char {
        self.symbols[usize::from(digit) % 62]
    }
}

impl Default for Alphabet {
    /// [`Alphabet::GMP`].
    fn default() -> Self {
        Alphabet::GMP
    }
}

impl fmt::Debug for Alphabet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Alphabet(\"")?;
        for c in self.symbols {
            fmt::Write::write_char(f, c)?;
        }
        f.write_str("\")")
    }
}

impl fmt::Display for Alphabet {
    /// Writes the 62 symbols in digit order (the string [`Alphabet::new`]
    /// accepts).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.symbols {
            fmt::Write::write_char(f, c)?;
        }
        Ok(())
    }
}

impl FromStr for Alphabet {
    type Err = Error;

    /// Same as [`Alphabet::new`].
    fn from_str(s: &str) -> Result<Alphabet, Error> {
        Alphabet::new(s)
    }
}

impl TryFrom<&str> for Alphabet {
    type Error = Error;

    /// Same as [`Alphabet::new`].
    fn try_from(s: &str) -> Result<Alphabet, Error> {
        Alphabet::new(s)
    }
}

impl AsRef<[char]> for Alphabet {
    fn as_ref(&self) -> &[char] {
        &self.symbols
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid() {
        for (preset, text) in [
            (
                Alphabet::GMP,
                b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
            ),
            (
                Alphabet::INVERTED,
                b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
            ),
        ] {
            assert_eq!(Alphabet::from_ascii(text), Ok(preset.clone()));
            assert_eq!(preset.symbols()[61], text[61] as char);
            for (d, &c) in preset.symbols().iter().enumerate() {
                assert_eq!(preset.digit(c), Some(d as u8));
            }
        }
    }

    #[test]
    fn from_ascii_rejects() {
        let mut bytes = *b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        bytes[5] = b'0';
        assert_eq!(
            Alphabet::from_ascii(&bytes),
            Err(Error::at(ErrorKind::DuplicateSymbol('0'), 5))
        );
        bytes[5] = 0xC3;
        assert_eq!(
            Alphabet::from_ascii(&bytes),
            Err(Error::at(ErrorKind::InvalidSymbol('\u{C3}'), 5))
        );
    }
}
