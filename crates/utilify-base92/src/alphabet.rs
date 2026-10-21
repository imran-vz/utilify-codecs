//! The base92 alphabet (README, DESIGN DECISIONS ¶1 and ¶3).

/// The 91 encoding characters, in value order.
///
/// README, DESIGN DECISIONS ¶1: "leave out some printable ASCII characters
/// from the general encoding scheme: ~, \`, \"", and ¶3: "There are 94
/// printable ascii characters, so we end up with 91 characters". Character
/// values follow ASCII order: `!` is 0, `#` is 1, ..., `}` is 90.
pub const ALPHABET: &[u8; 91] =
    b"!#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_abcdefghijklmnopqrstuvwxyz{|}";

/// The character that stands for an empty byte string.
///
/// README, DESIGN DECISIONS ¶3: "we'll use ~ for a special denotation (an
/// empty string)".
pub const EMPTY_MARKER: u8 = b'~';

pub(crate) const INVALID: u8 = 0xff;

/// Character value by byte, [`INVALID`] for bytes outside the alphabet.
pub(crate) const DECODE_TABLE: [u8; 256] = {
    let mut table = [INVALID; 256];
    let mut i = 0;
    while i < ALPHABET.len() {
        table[ALPHABET[i] as usize] = i as u8;
        i += 1;
    }
    table
};

/// The character for value `v`, `v < 91`.
#[inline]
pub(crate) const fn char_for(v: u32) -> u8 {
    ALPHABET[(v % 91) as usize]
}
