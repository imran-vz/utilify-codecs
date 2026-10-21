//! ISCII, IS 13194:1991 (code pages 57002-57011).
//!
//! * 0x00-0x7F are ASCII; 0xA1-0xFA are the ISCII characters of the current
//!   script (see `extra::iscii_data` for the Unicode correspondence).
//! * Nukta (0xE9) and halant (0xE8) sequences of §6.3 and §6.5 (e.g.
//!   `0xA1 0xE9` OM, `0xE8 0xE8` explicit halant = virama + ZWNJ, `0xE8 0xE9`
//!   soft halant = virama + ZWJ) are two-byte codes. These are special
//!   codes, not canonical equivalents of the characters of their bytes: the
//!   encoder writes `U+0901 U+093C` as `0xA1 ATR DEF 0xE9`, reselecting the
//!   current script between the two bytes so that the decoder does not read
//!   them as OM (likewise for every other two-byte code).
//! * ATR (0xEF) followed by 0x40 (DEF) or 0x42-0x4B (DEV ... PNJ) selects
//!   the script (Annex E-2); display attributes (ATR 0x21-0x3F, Annex E-1)
//!   are skipped. The script returns to the page's default at the end of a
//!   row (CR or LF), as Annex E specifies.
//! * EXT (0xF0) + 0xA1-0xEE are Vedic extensions (Annex G), which have no
//!   Unicode mapping here: undecodable.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use super::{DecodeSink, EncodeSink};
use crate::Error;
use crate::extra::iscii_data::{Script, scripts};
use crate::lazy::Lazy;
use crate::table::UNMAPPED;

const ATR: u8 = 0xEF;
const EXT: u8 = 0xF0;

fn push_cps(sink: &mut DecodeSink<'_>, cps: &[u16]) {
    for &c in cps {
        sink.push_unit(c);
    }
}

#[derive(Clone, Debug)]
pub(super) struct IsciiDec {
    default: usize,
    cur: usize,
}

impl IsciiDec {
    pub(super) fn new(default: u8) -> Self {
        IsciiDec {
            default: usize::from(default),
            cur: usize::from(default),
        }
    }

    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        let all = scripts();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b < 0x80 {
                if b == b'\n' || b == b'\r' {
                    self.cur = self.default;
                }
                sink.push(char::from(b));
                i += 1;
                continue;
            }
            let next = bytes.get(i + 1).copied();
            if next.is_none() && !last && (b == ATR || b == EXT || (0xA1..=0xFA).contains(&b)) {
                return Ok(i);
            }
            if b == ATR {
                match next {
                    None => {
                        sink.error(i, 1)?;
                        i += 1;
                    }
                    Some(0x40) => {
                        self.cur = self.default;
                        i += 2;
                    }
                    Some(s @ 0x42..=0x4B) if usize::from(s - 0x42) < all.len() => {
                        self.cur = usize::from(s - 0x42);
                        i += 2;
                    }
                    Some(0x21..=0x3F) => i += 2,
                    Some(0x41..=0x7E) => {
                        // RMN and Perso-Arabic fonts: no script table.
                        sink.error(i, 2)?;
                        i += 2;
                    }
                    Some(_) => {
                        sink.error(i, 1)?;
                        i += 1;
                    }
                }
                continue;
            }
            if b == EXT {
                let len = if matches!(next, Some(0xA1..=0xEE)) {
                    2
                } else {
                    1
                };
                sink.error(i, len)?;
                i += len;
                continue;
            }
            if !(0xA1..=0xFA).contains(&b) {
                sink.error(i, 1)?;
                i += 1;
                continue;
            }
            let Some(script) = all.get(self.cur) else {
                sink.error(i, 1)?;
                i += 1;
                continue;
            };
            let script: &Script = script;
            if let Some(next) = next {
                if let Some((_, _, cps)) =
                    script.pairs.iter().find(|(x, y, _)| *x == b && *y == next)
                {
                    push_cps(sink, cps);
                    i += 2;
                    continue;
                }
            }
            let v = script.single[usize::from(b - 0xA1)];
            if v == UNMAPPED {
                sink.error(i, 1)?;
            } else {
                sink.push_unit(v);
            }
            i += 1;
        }
        Ok(i)
    }
}

/// Per script: code point -> bytes (single bytes, then one-code-point
/// pairs, then loose mappings), and the two-code-point pairs.
struct Reverse {
    map: BTreeMap<u32, Vec<u8>>,
    seqs: Vec<([u32; 2], [u8; 2])>,
}

fn reverse() -> &'static [Reverse] {
    static R: Lazy<Vec<Reverse>> = Lazy::new();
    R.get_or_init(|| {
        scripts()
            .iter()
            .map(|s| {
                let mut map: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
                for (k, &v) in s.single.iter().enumerate() {
                    if v != UNMAPPED {
                        map.entry(u32::from(v))
                            .or_insert_with(|| vec![0xA1 + k as u8]);
                    }
                }
                let mut seqs = Vec::new();
                for (a, b, cps) in &s.pairs {
                    match cps.as_slice() {
                        [c] => {
                            map.entry(u32::from(*c)).or_insert_with(|| vec![*a, *b]);
                        }
                        [c1, c2] => seqs.push(([u32::from(*c1), u32::from(*c2)], [*a, *b])),
                        _ => {}
                    }
                }
                for &(cp, a, b) in &s.loose {
                    map.entry(u32::from(cp)).or_insert_with(|| vec![a, b]);
                }
                Reverse { map, seqs }
            })
            .collect()
    })
}

/// The encoder. A character is written once the next one is known (it may
/// form a two-character code with it), so one character is held back
/// between chunks.
#[derive(Clone, Debug)]
pub(super) struct IsciiEnc {
    default: usize,
    cur: usize,
    /// The byte the decoder would start reading at if another followed:
    /// before writing bytes that would complete one of the script's
    /// two-byte codes (OM, explicit halant, ...) with it, the encoder
    /// reselects the current script (ATR + script code, Annex E-2), which
    /// the decoder skips, so every character keeps its own code.
    last_byte: Option<u8>,
    /// The held-back character and its stream offset.
    pending: Option<(usize, char)>,
}

impl IsciiEnc {
    pub(super) fn new(default: u8) -> Self {
        IsciiEnc {
            default: usize::from(default),
            cur: usize::from(default),
            last_byte: None,
            pending: None,
        }
    }

    pub(super) fn encode(
        &mut self,
        text: &str,
        last: bool,
        sink: &mut EncodeSink<'_>,
    ) -> Result<(), Error> {
        let base = sink.base;
        for (pos, c) in text.char_indices() {
            match self.pending.take() {
                None => self.pending = Some((base.saturating_add(pos), c)),
                Some((ppos, p)) => {
                    if !self.flush(sink, ppos, p, Some(c))? {
                        self.pending = Some((base.saturating_add(pos), c));
                    }
                }
            }
        }
        if last {
            if let Some((ppos, p)) = self.pending.take() {
                self.flush(sink, ppos, p, None)?;
            }
        }
        Ok(())
    }

    /// Writes the held-back character (`Encoder::flush`).
    pub(super) fn flush_pending(&mut self, sink: &mut EncodeSink<'_>) -> Result<(), Error> {
        if let Some((pos, c)) = self.pending.take() {
            self.flush(sink, pos, c, None)?;
        }
        Ok(())
    }

    /// Writes `c` (at stream offset `pos`), possibly together with `next`;
    /// returns whether `next` was used.
    fn flush(
        &mut self,
        sink: &mut EncodeSink<'_>,
        pos: usize,
        c: char,
        next: Option<char>,
    ) -> Result<bool, Error> {
        if let Some(used) = self.encode_one(sink.out, c, next.map(u32::from)) {
            return Ok(used == 2);
        }
        // The replacement goes through the same state machine, so a
        // replacement newline resets the script like a real one.
        sink.replace_at(c, pos, |out, r| self.encode_one(out, r, None).is_some())?;
        Ok(false)
    }

    /// Writes `c` (possibly together with `next`), switching script as
    /// needed and applying the end-of-row reset of Annex E; returns the
    /// number of characters consumed, or `None` if `c` is in no script.
    fn encode_one(&mut self, out: &mut Vec<u8>, c: char, next: Option<u32>) -> Option<usize> {
        let rev = reverse();
        let all = scripts();
        if c.is_ascii() {
            out.push(c as u8);
            if c == '\n' || c == '\r' {
                self.cur = self.default;
            }
            self.last_byte = None;
            return Some(1);
        }
        let cp = u32::from(c);
        let find = |s: usize| -> Option<(Vec<u8>, usize)> {
            let r = rev.get(s)?;
            if let Some(n) = next {
                if let Some((_, bytes)) = r.seqs.iter().find(|(cps, _)| cps[0] == cp && cps[1] == n)
                {
                    return Some((bytes.to_vec(), 2));
                }
            }
            r.map.get(&cp).map(|b| (b.clone(), 1))
        };
        let (s, (bytes, used)) = find(self.cur).map(|h| (self.cur, h)).or_else(|| {
            core::iter::once(self.default)
                .chain(0..rev.len())
                .find_map(|s| find(s).map(|h| (s, h)))
        })?;
        let pairs = &all.get(s)?.pairs;
        let is_pair = |a: u8, b: u8| pairs.iter().any(|(x, y, _)| *x == a && *y == b);
        let first = *bytes.first()?;
        let joins = s == self.cur && self.last_byte.is_some_and(|p| is_pair(p, first));
        if s != self.cur || joins {
            out.extend_from_slice(&[
                ATR,
                if s == self.default {
                    0x40
                } else {
                    0x42 + s as u8
                },
            ]);
            self.cur = s;
        }
        out.extend_from_slice(&bytes);
        // A true two-byte code is read as a unit; a single byte, or an
        // encode-only (loose) pair that the decoder reads as two codes,
        // leaves its last byte open to joining with what follows.
        self.last_byte = match bytes.as_slice() {
            &[a, b] if is_pair(a, b) => None,
            &[.., b] => Some(b),
            [] => None,
        };
        Some(used)
    }
}
