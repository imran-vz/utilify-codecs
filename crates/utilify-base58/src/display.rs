//! `Display` wrapper.

use core::fmt;

use crate::Alphabet;

/// Formats bytes as Base58 with [`Display`](fmt::Display), writing straight
/// into the formatter. Made by [`Alphabet::display`] or [`crate::display`].
///
/// Width, fill and precision flags are ignored: the output is always the
/// exact encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[must_use]
pub struct Base58Display<'a> {
    alphabet: &'a Alphabet,
    bytes: &'a [u8],
}

impl<'a> Base58Display<'a> {
    pub(crate) const fn new(alphabet: &'a Alphabet, bytes: &'a [u8]) -> Self {
        Self { alphabet, bytes }
    }

    /// The bytes being formatted.
    #[must_use]
    pub const fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The alphabet used.
    #[must_use]
    pub const fn alphabet(&self) -> &'a Alphabet {
        self.alphabet
    }
}

impl fmt::Display for Base58Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.alphabet.encode_to_fmt(self.bytes, f)
    }
}
