//! 85-symbol alphabets.

use core::fmt;
use core::str::FromStr;

use crate::{Error, ErrorKind};

const NONE: u8 = 0xFF;

/// An ordered set of 85 distinct ASCII symbols; symbol `i` encodes digit `i`.
///
/// ```
/// use utilify_base85::Alphabet;
/// assert_eq!(Alphabet::Z85.value(b'#'), Some(84));
/// let custom: Alphabet = Alphabet::ASCII85.as_str().chars().rev().collect::<String>().parse()?;
/// assert_eq!(custom.symbols()[0], b'u');
/// # Ok::<(), utilify_base85::Error>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Alphabet {
    symbols: [u8; 85],
    values: [u8; 128],
}

const fn ascii85_symbols() -> [u8; 85] {
    let mut s = [0u8; 85];
    let mut i = 0;
    while i < 85 {
        s[i] = b'!' + i as u8;
        i += 1;
    }
    s
}

impl Alphabet {
    /// Adobe Ascii85: `!` (0x21) through `u` (0x75), in order
    /// (PLRM 3rd ed. §3.13.3, ISO 32000-1 §7.4.3).
    pub const ASCII85: Alphabet = Alphabet::build(ascii85_symbols());

    /// ZeroMQ Z85 (ZMQ RFC 32/Z85, "Formal Specification").
    pub const Z85: Alphabet = Alphabet::build(
        *b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#",
    );

    /// RFC 1924 §4.2: `0`-`9`, `A`-`Z`, `a`-`z`, then
    /// ``!#$%&()*+-;<=>?@^_`{|}~``.
    pub const RFC1924: Alphabet = Alphabet::build(
        *b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~",
    );

    /// Builds the reverse table. Callers guarantee 85 distinct ASCII symbols.
    const fn build(symbols: [u8; 85]) -> Alphabet {
        let mut values = [NONE; 128];
        let mut i = 0;
        while i < 85 {
            values[(symbols[i] & 0x7F) as usize] = i as u8;
            i += 1;
        }
        Alphabet { symbols, values }
    }

    /// A custom alphabet from exactly 85 distinct ASCII bytes, digit 0
    /// first. Usable in constants.
    ///
    /// ```
    /// use utilify_base85::{Alphabet, ErrorKind};
    /// let reversed: Vec<u8> = Alphabet::ASCII85.symbols().iter().rev().copied().collect();
    /// assert!(Alphabet::new(&reversed).is_ok());
    /// assert_eq!(Alphabet::new(b"abc").unwrap_err().kind(), ErrorKind::AlphabetLength { len: 3 });
    /// ```
    pub const fn new(symbols: &[u8]) -> Result<Alphabet, Error> {
        if symbols.len() != 85 {
            return Err(Error::bare(ErrorKind::AlphabetLength {
                len: symbols.len(),
            }));
        }
        let mut array = [0u8; 85];
        let mut seen = [false; 128];
        let mut i = 0;
        while i < 85 {
            let b = symbols[i];
            if !b.is_ascii() {
                return Err(Error::bare(ErrorKind::NonAscii { byte: b }));
            }
            if seen[b as usize] {
                return Err(Error::bare(ErrorKind::DuplicateSymbol { byte: b }));
            }
            seen[b as usize] = true;
            array[i] = b;
            i += 1;
        }
        Ok(Alphabet::build(array))
    }

    /// The 85 symbols, digit 0 first.
    #[must_use]
    pub const fn symbols(&self) -> &[u8; 85] {
        &self.symbols
    }

    /// The 85 symbols as a string, digit 0 first.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Every symbol is ASCII (checked on construction).
        core::str::from_utf8(&self.symbols).unwrap_or_default()
    }

    /// The digit value of `byte`, if it is a symbol of this alphabet.
    #[inline]
    #[must_use]
    pub const fn value(&self, byte: u8) -> Option<u8> {
        if byte >= 128 {
            return None;
        }
        match self.values[byte as usize] {
            NONE => None,
            v => Some(v),
        }
    }

    /// Whether `byte` is a symbol of this alphabet.
    #[inline]
    #[must_use]
    pub const fn contains(&self, byte: u8) -> bool {
        self.value(byte).is_some()
    }

    #[inline]
    pub(crate) fn symbol(&self, digit: u32) -> u8 {
        self.symbols[digit as usize % 85]
    }
}

impl fmt::Debug for Alphabet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Alphabet").field(&self.as_str()).finish()
    }
}

impl fmt::Display for Alphabet {
    /// The 85 symbols, digit 0 first.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Default for Alphabet {
    /// [`Alphabet::ASCII85`].
    fn default() -> Self {
        Alphabet::ASCII85
    }
}

impl FromStr for Alphabet {
    type Err = Error;

    /// Same as [`Alphabet::new`] on the string's bytes.
    fn from_str(s: &str) -> Result<Alphabet, Error> {
        Alphabet::new(s.as_bytes())
    }
}

impl TryFrom<&[u8]> for Alphabet {
    type Error = Error;

    /// Same as [`Alphabet::new`].
    fn try_from(symbols: &[u8]) -> Result<Alphabet, Error> {
        Alphabet::new(symbols)
    }
}

impl AsRef<[u8]> for Alphabet {
    fn as_ref(&self) -> &[u8] {
        &self.symbols
    }
}
