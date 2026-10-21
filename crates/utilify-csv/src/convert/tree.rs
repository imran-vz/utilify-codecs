//! What the JSON conversions need from a JSON value type, so one walk, one
//! path trie and one CSV sink serve both `serde_json::Value` and
//! `utilify_js_json::Value`.

use alloc::vec::Vec;
use core::hash::Hash;

/// A string's code unit: `u16` for JavaScript strings (`utilify-js-json`),
/// `u8` for Rust strings (`serde_json`).
pub(crate) trait Unit: Copy + Eq + Hash + Default + core::fmt::Debug + 'static {
    /// The unit of an ASCII digit.
    fn digit(d: u8) -> Self;
    /// UTF-8 length added by appending `units` to a string whose last unit
    /// is `prev`.
    fn utf8_extend(prev: Option<Self>, units: &[Self]) -> usize;
    /// `s` as units.
    fn encode(s: &str) -> impl Iterator<Item = Self> + '_;
    /// Calls `f` with the text of `units` in pieces (whole characters),
    /// stopping when `f` returns false.
    fn emit(units: impl Iterator<Item = Self>, f: &mut dyn FnMut(&str) -> bool);
}

fn is_high(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}

fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

impl Unit for u16 {
    fn digit(d: u8) -> u16 {
        u16::from(b'0' + d)
    }

    /// Lone surrogates count as U+FFFD (3 bytes); a high surrogate followed
    /// by a low one becomes one 4-byte character.
    fn utf8_extend(mut prev: Option<u16>, units: &[u16]) -> usize {
        let mut n = 0usize;
        for &u in units {
            n += if is_low(u) && prev.is_some_and(is_high) {
                1 // 3 bytes of U+FFFD for the high become 4 for the pair
            } else if is_high(u) || is_low(u) || u >= 0x800 {
                3
            } else if u >= 0x80 {
                2
            } else {
                1
            };
            prev = Some(u);
        }
        n
    }

    fn encode(s: &str) -> impl Iterator<Item = u16> + '_ {
        s.encode_utf16()
    }

    fn emit(units: impl Iterator<Item = u16>, f: &mut dyn FnMut(&str) -> bool) {
        let mut buf = [0u8; 4];
        for c in char::decode_utf16(units) {
            let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
            if !f(c.encode_utf8(&mut buf)) {
                return;
            }
        }
    }
}

impl Unit for u8 {
    fn digit(d: u8) -> u8 {
        b'0' + d
    }

    fn utf8_extend(_: Option<u8>, units: &[u8]) -> usize {
        units.len()
    }

    fn encode(s: &str) -> impl Iterator<Item = u8> + '_ {
        s.bytes()
    }

    /// The units are the UTF-8 of a valid string, possibly split inside a
    /// character between trie edges: they are gathered in a small buffer
    /// and passed on up to the last whole character.
    fn emit(units: impl Iterator<Item = u8>, f: &mut dyn FnMut(&str) -> bool) {
        let mut buf = [0u8; 64];
        let mut len = 0;
        let mut flush = |buf: &mut [u8; 64], len: &mut usize, all: bool| -> bool {
            let (valid, rest) = match core::str::from_utf8(&buf[..*len]) {
                Ok(s) => (s.len(), 0),
                Err(e) if e.error_len().is_none() && !all => {
                    (e.valid_up_to(), *len - e.valid_up_to())
                }
                // Not reachable for keys of valid strings.
                Err(e) => (e.valid_up_to(), 0),
            };
            let go = match core::str::from_utf8(&buf[..valid]) {
                Ok(s) if !s.is_empty() => f(s),
                _ => true,
            };
            buf.copy_within(valid..valid + rest, 0);
            *len = rest;
            go
        };
        for u in units {
            buf[len] = u;
            len += 1;
            if len == buf.len() && !flush(&mut buf, &mut len, false) {
                return;
            }
        }
        flush(&mut buf, &mut len, true);
    }
}

/// The decimal digits of `i` as units, in a fixed buffer.
pub(crate) fn index_digits<U: Unit>(i: usize, buf: &mut [U; 20]) -> &[U] {
    let mut n = i;
    let mut at = buf.len();
    loop {
        at -= 1;
        // `n % 10` is a digit, so the cast is exact.
        buf[at] = U::digit((n % 10) as u8);
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &buf[at..]
}

/// The shape of a JSON value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// An object with this many entries.
    Object(usize),
    /// An array with this many elements.
    Array(usize),
    /// Anything else.
    Scalar,
}

/// A borrowed JSON value.
pub(crate) trait Tree<'a>: Copy + 'a {
    type Unit: Unit;
    fn kind(self) -> Kind;
    /// An object's entries in the order the conversion uses (ECMAScript
    /// property order for `utilify-js-json`, the map's order for
    /// `serde_json`); empty for anything else. Time O(1) per entry plus
    /// documented ordering scratch.
    fn entries(self) -> impl Iterator<Item = (&'a [Self::Unit], Self)> + 'a;
    /// An array's elements; empty for anything else.
    fn items(self) -> impl Iterator<Item = Self> + 'a;
    /// The exact length in bytes of the value's CSV cell text, or `None` if
    /// more than `cap`. Time O(min(length, cap)), memory O(depth).
    fn cell_len(self, cap: usize) -> Option<usize>;
    /// Calls `f` with the cell text in pieces, stopping when it returns
    /// false. Memory O(depth) plus ordering scratch.
    fn emit_cell(self, f: &mut dyn FnMut(&str) -> bool);
}

/// The leaves of a flattened value, as (key units, value).
pub(crate) type Flat<'a, T> = Vec<(Vec<<T as Tree<'a>>::Unit>, T)>;

/// An iterator that may be absent (one copy of it, unlike
/// `Option::into_iter().flatten()`, which keeps two), so walk frames stay
/// small.
pub(crate) struct Maybe<I>(pub(crate) Option<I>);

impl<I: Iterator> Iterator for Maybe<I> {
    type Item = I::Item;
    fn next(&mut self) -> Option<I::Item> {
        self.0.as_mut()?.next()
    }
}
