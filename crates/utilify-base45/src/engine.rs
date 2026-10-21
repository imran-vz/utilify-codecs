//! The encoding and decoding engines shared by every entry point.
//!
//! Encoding (RFC 9285, Section 4): two bytes `[a, b]` become
//! `n = 256 a + b`, written as digits `c, d, e` with `n = c + 45 d + 2025 e`,
//! least significant first; a trailing byte `a` becomes `c, d` with
//! `a = c + 45 d`.
//!
//! Decoding is an incremental state machine so that slice, streaming and
//! async decoders accept the same inputs and report the same errors and
//! positions whatever the chunking.

use crate::alphabet::Alphabet;
use crate::error::{Error, ErrorKind};
use crate::options::{NonAlphabet, Options};

/// The digits of a group: three for a pair of bytes, two for a single byte.
#[inline]
fn digits(n: u32) -> [u8; 3] {
    // Each digit is `< 45`.
    [(n % 45) as u8, (n / 45 % 45) as u8, (n / 2025) as u8]
}

/// Writes the symbols for `digits` into `out`, returning the number of bytes
/// written, or `None` (writing nothing) if they do not fit.
#[inline]
fn put_symbols(alphabet: &Alphabet, digits: &[u8], out: &mut [u8]) -> Option<usize> {
    if alphabet.is_ascii() {
        let dst = out.get_mut(..digits.len())?;
        for (d, &v) in dst.iter_mut().zip(digits) {
            *d = alphabet.symbol(v) as u8;
        }
        return Some(digits.len());
    }
    let need: usize = digits.iter().map(|&v| alphabet.symbol(v).len_utf8()).sum();
    let dst = out.get_mut(..need)?;
    let mut at = 0;
    for &v in digits {
        let c = alphabet.symbol(v);
        let w = c.len_utf8();
        c.encode_utf8(&mut dst[at..at + w]);
        at += w;
    }
    Some(at)
}

/// Encodes as many whole groups of `input` as fit in `out`. A trailing
/// single byte is encoded only if `last`. Returns `(consumed, written)`.
pub(crate) fn encode_some(
    alphabet: &Alphabet,
    input: &[u8],
    out: &mut [u8],
    last: bool,
) -> (usize, usize) {
    let mut consumed = 0;
    let mut written = 0;
    let mut pairs = input.chunks_exact(2);
    for pair in &mut pairs {
        let n = u32::from(pair[0]) << 8 | u32::from(pair[1]);
        match put_symbols(alphabet, &digits(n), &mut out[written..]) {
            Some(w) => written += w,
            None => return (consumed, written),
        }
        consumed += 2;
    }
    if let [b] = pairs.remainder() {
        if last {
            if let Some(w) = put_symbols(alphabet, &digits(u32::from(*b))[..2], &mut out[written..])
            {
                written += w;
                consumed += 1;
            }
        }
    }
    (consumed, written)
}

/// Encodes all of `input`, passing the UTF-8 output to `sink` in pieces.
pub(crate) fn encode_chunked<E>(
    alphabet: &Alphabet,
    mut input: &[u8],
    mut sink: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    let mut buf = [0u8; 512];
    while !input.is_empty() {
        let (consumed, written) = encode_some(alphabet, input, &mut buf, true);
        input = &input[consumed..];
        // The engine writes whole UTF-8 encoded symbols only.
        if let Ok(s) = core::str::from_utf8(&buf[..written]) {
            sink(s)?;
        }
        if consumed == 0 {
            // Unreachable: a group (at most 12 bytes) always fits.
            break;
        }
    }
    Ok(())
}

/// Destination for decoded bytes.
pub(crate) trait Output {
    /// Appends `bytes`, or returns `false` (appending nothing) if there is
    /// no room.
    fn put(&mut self, bytes: &[u8]) -> bool;
}

/// Output into a fixed slice.
pub(crate) struct SliceOutput<'a> {
    pub(crate) buf: &'a mut [u8],
    pub(crate) len: usize,
}

impl Output for SliceOutput<'_> {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> bool {
        match self.buf.get_mut(self.len..self.len + bytes.len()) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.len += bytes.len();
                true
            }
            None => false,
        }
    }
}

/// Output that only counts bytes (validation pass).
#[cfg(feature = "alloc")]
pub(crate) struct CountOutput(pub(crate) usize);

#[cfg(feature = "alloc")]
impl Output for CountOutput {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> bool {
        self.0 = self.0.saturating_add(bytes.len());
        true
    }
}

#[cfg(feature = "alloc")]
impl Output for alloc::vec::Vec<u8> {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> bool {
        self.extend_from_slice(bytes);
        true
    }
}

/// One step of UTF-8 decoding at the start of a byte slice.
enum Utf8 {
    /// A scalar value and its length.
    Char(char, usize),
    /// An ill-formed sequence: the length of its maximal subpart (at least
    /// one byte), as defined by the Unicode Standard (Section 3.9, "U+FFFD
    /// Substitution of Maximal Subparts"); this matches
    /// `core::str::Utf8Chunks`.
    Invalid(usize),
    /// A well-formed prefix cut off by the end of the slice.
    Incomplete,
}

/// Decodes the UTF-8 sequence at the start of `b` (`b` is non-empty).
fn utf8_step(b: &[u8]) -> Utf8 {
    let lead = b[0];
    let (len, lo, hi) = match lead {
        0x00..=0x7F => return Utf8::Char(char::from(lead), 1),
        0xC2..=0xDF => (2, 0x80, 0xBF),
        0xE0 => (3, 0xA0, 0xBF),
        0xE1..=0xEC | 0xEE..=0xEF => (3, 0x80, 0xBF),
        0xED => (3, 0x80, 0x9F),
        0xF0 => (4, 0x90, 0xBF),
        0xF1..=0xF3 => (4, 0x80, 0xBF),
        0xF4 => (4, 0x80, 0x8F),
        _ => return Utf8::Invalid(1),
    };
    let mut cp = u32::from(lead) & (0x7F >> len);
    for k in 1..len {
        let Some(&c) = b.get(k) else {
            return Utf8::Incomplete;
        };
        let (lo, hi) = if k == 1 { (lo, hi) } else { (0x80, 0xBF) };
        if c < lo || c > hi {
            return Utf8::Invalid(k);
        }
        cp = cp << 6 | (u32::from(c) & 0x3F);
    }
    match char::from_u32(cp) {
        Some(c) => Utf8::Char(c, len),
        // Unreachable: the ranges above admit only scalar values.
        None => Utf8::Invalid(len),
    }
}

/// Incremental Base45 decoder (RFC 9285, Sections 4 and 6).
#[derive(Debug, Clone, Copy)]
pub(crate) struct DecodeState {
    group: [u8; 3],
    filled: u8,
    /// Offset of the current group's first symbol.
    group_start: usize,
    /// Offset of the next input byte (after `pending`).
    offset: usize,
    /// A well-formed UTF-8 prefix cut off by the end of the last chunk.
    pending: [u8; 4],
    pending_len: u8,
}

impl DecodeState {
    pub(crate) const fn new() -> DecodeState {
        DecodeState {
            group: [0; 3],
            filled: 0,
            group_start: 0,
            offset: 0,
            pending: [0; 4],
            pending_len: 0,
        }
    }

    #[inline]
    fn symbol(&mut self, position: usize, value: u8, out: &mut impl Output) -> Result<(), Error> {
        if self.filled == 0 {
            self.group_start = position;
        }
        self.group[usize::from(self.filled)] = value;
        self.filled += 1;
        if self.filled == 3 {
            self.filled = 0;
            let [c, d, e] = self.group.map(u32::from);
            let n = c + d * 45 + e * 2025;
            if n > 0xFFFF {
                return Err(Error::new(
                    ErrorKind::TripletOutOfRange { value: n },
                    self.group_start,
                ));
            }
            if !out.put(&(n as u16).to_be_bytes()) {
                return Err(Error::new(ErrorKind::OutputTooSmall, self.group_start));
            }
        }
        Ok(())
    }

    #[inline]
    fn character(
        &mut self,
        options: &Options,
        position: usize,
        c: char,
        out: &mut impl Output,
    ) -> Result<(), Error> {
        match options.alphabet().value_of(c) {
            Some(v) => self.symbol(position, v, out),
            None => non_alphabet(options, position, Some(c)),
        }
    }

    /// Decodes the next chunk of input.
    pub(crate) fn feed(
        &mut self,
        options: &Options,
        input: &[u8],
        out: &mut impl Output,
    ) -> Result<(), Error> {
        let base = self.offset;
        self.offset = self.offset.saturating_add(input.len());
        let mut i = 0;
        if self.pending_len > 0 {
            let plen = usize::from(self.pending_len);
            let start = base.saturating_sub(plen);
            let take = input.len().min(4 - plen);
            let mut tmp = self.pending;
            tmp[plen..plen + take].copy_from_slice(&input[..take]);
            match utf8_step(&tmp[..plen + take]) {
                Utf8::Incomplete => {
                    self.pending = tmp;
                    self.pending_len = (plen + take) as u8;
                    return Ok(());
                }
                Utf8::Char(c, len) => {
                    self.pending_len = 0;
                    self.character(options, start, c, out)?;
                    i = len - plen;
                }
                Utf8::Invalid(len) => {
                    self.pending_len = 0;
                    non_alphabet(options, start, None)?;
                    i = len.saturating_sub(plen);
                }
            }
        }
        let alphabet = options.alphabet();
        let skip = options.non_alphabet() == NonAlphabet::Skip;
        let ascii_skip = skip && alphabet.is_ascii();
        while let Some(&b) = input.get(i) {
            let position = base.saturating_add(i);
            if b < 0x80 {
                match alphabet.ascii_value(b) {
                    Some(v) => self.symbol(position, v, out)?,
                    None if skip => {}
                    None => return Err(invalid(position, Some(char::from(b)))),
                }
                i += 1;
            } else if ascii_skip {
                // Never a symbol, whatever sequence it belongs to.
                i += 1;
            } else {
                match utf8_step(&input[i..]) {
                    Utf8::Char(c, len) => {
                        self.character(options, position, c, out)?;
                        i += len;
                    }
                    Utf8::Invalid(len) => {
                        non_alphabet(options, position, None)?;
                        i += len;
                    }
                    Utf8::Incomplete => {
                        let rest = &input[i..];
                        self.pending[..rest.len()].copy_from_slice(rest);
                        self.pending_len = rest.len() as u8;
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    /// Ends the input: checks the final group (RFC 9285, Section 6) and
    /// writes its byte.
    pub(crate) fn finish(&mut self, options: &Options, out: &mut impl Output) -> Result<(), Error> {
        if self.pending_len > 0 {
            let start = self.offset.saturating_sub(usize::from(self.pending_len));
            self.pending_len = 0;
            non_alphabet(options, start, None)?;
        }
        let filled = self.filled;
        self.filled = 0;
        match filled {
            0 => Ok(()),
            1 => Err(Error::new(ErrorKind::DanglingSymbol, self.group_start)),
            _ => {
                let n = u32::from(self.group[0]) + u32::from(self.group[1]) * 45;
                if n > 0xFF {
                    return Err(Error::new(
                        ErrorKind::PairOutOfRange { value: n },
                        self.group_start,
                    ));
                }
                if !out.put(&[n as u8]) {
                    return Err(Error::new(ErrorKind::OutputTooSmall, self.group_start));
                }
                Ok(())
            }
        }
    }
}

fn invalid(position: usize, character: Option<char>) -> Error {
    Error::new(ErrorKind::InvalidCharacter { character }, position)
}

#[inline]
fn non_alphabet(options: &Options, position: usize, character: Option<char>) -> Result<(), Error> {
    match options.non_alphabet() {
        NonAlphabet::Skip => Ok(()),
        NonAlphabet::Reject => Err(invalid(position, character)),
    }
}

/// Decodes all of `input` into `out`.
pub(crate) fn decode_all(
    options: &Options,
    input: &[u8],
    out: &mut impl Output,
) -> Result<(), Error> {
    let mut state = DecodeState::new();
    state.feed(options, input, out)?;
    state.finish(options, out)
}
