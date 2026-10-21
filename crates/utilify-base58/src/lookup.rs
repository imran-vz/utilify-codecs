//! Symbol-to-digit lookup for an alphabet.

/// Marks a byte that is not in the alphabet.
const NONE: u8 = 0xFF;

/// Maps 58 distinct symbols (Unicode scalar values, stored as `u32`) to their
/// digit values.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Lookup {
    /// Digit for each ASCII symbol, or `NONE`.
    ascii: [u8; 128],
    /// All symbols sorted by value, with their digit.
    sorted: [(u32, u8); 58],
}

impl Lookup {
    /// Builds the table for an ASCII alphabet at compile time.
    ///
    /// Only used for the built-in presets; the asserts fire during constant
    /// evaluation, never at run time.
    pub(crate) const fn from_ascii(symbols: &[u8; 58]) -> Self {
        let mut ascii = [NONE; 128];
        let mut i = 0;
        while i < 58 {
            let b = symbols[i];
            assert!(b < 128, "preset alphabets are ASCII");
            assert!(
                ascii[b as usize] == NONE,
                "preset alphabets have no duplicates"
            );
            ascii[b as usize] = i as u8;
            i += 1;
        }
        let mut sorted = [(0u32, 0u8); 58];
        let mut k = 0;
        let mut c = 0;
        while c < 128 {
            if ascii[c] != NONE {
                sorted[k] = (c as u32, ascii[c]);
                k += 1;
            }
            c += 1;
        }
        Self { ascii, sorted }
    }

    /// Builds the table, or reports the first duplicate as
    /// `(symbol, first index, second index)`.
    pub(crate) fn new(symbols: &[u32; 58]) -> Result<Self, (u32, usize, usize)> {
        for second in 1..58 {
            let symbol = symbols[second];
            if let Some(first) = symbols[..second].iter().position(|&s| s == symbol) {
                return Err((symbol, first, second));
            }
        }
        let mut indexed = [(0u32, 0u8); 58];
        for (i, (slot, &s)) in indexed.iter_mut().zip(symbols).enumerate() {
            *slot = (s, i as u8);
        }
        indexed.sort_unstable();
        let mut ascii = [NONE; 128];
        let mut sorted = [(0u32, 0u8); 58];
        for (slot, &(s, digit)) in sorted.iter_mut().zip(&indexed) {
            *slot = (s, digit);
            if s < 128 {
                ascii[s as usize] = digit;
            }
        }
        Ok(Self { ascii, sorted })
    }

    /// Digit value of `symbol`, if it is in the alphabet.
    #[inline]
    pub(crate) fn digit(&self, symbol: u32) -> Option<u8> {
        if symbol < 128 {
            let d = self.ascii[symbol as usize];
            (d != NONE).then_some(d)
        } else {
            self.sorted
                .binary_search_by_key(&symbol, |&(s, _)| s)
                .ok()
                .map(|i| self.sorted[i].1)
        }
    }
}
