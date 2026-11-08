//! UTF-8 (65001), UTF-7 (65000, RFC 2152), UTF-16LE/BE (1200/1201),
//! UTF-32LE/BE (12000/12001) and US-ASCII (20127).

use alloc::vec::Vec;

use super::{DecodeSink, EncodeSink};
use crate::Error;

// ------------------------------------------------------------------ decode

/// Strict UTF-8 (RFC 3629): ill-formed sequences are rejected per maximal
/// subpart (Unicode §3.9, "U+FFFD substitution of maximal subparts").
pub(super) fn utf8_decode(
    bytes: &[u8],
    last: bool,
    sink: &mut DecodeSink<'_>,
) -> Result<usize, Error> {
    let mut offset = 0;
    loop {
        let rest = &bytes[offset..];
        match core::str::from_utf8(rest) {
            Ok(s) => {
                sink.push_str(s);
                return Ok(bytes.len());
            }
            Err(e) => {
                let good = e.valid_up_to();
                // valid_up_to bytes are valid UTF-8 by contract.
                sink.push_str(core::str::from_utf8(&rest[..good]).unwrap_or_default());
                match e.error_len() {
                    Some(bad) => {
                        sink.error(offset + good, bad)?;
                        offset += good + bad;
                    }
                    // An incomplete sequence at the end (at most 3 bytes).
                    None if !last => return Ok(offset + good),
                    None => {
                        sink.error(offset + good, rest.len() - good)?;
                        return Ok(bytes.len());
                    }
                }
            }
        }
    }
}

/// UTF-16 (RFC 2781): an unpaired surrogate code unit is rejected (2
/// bytes), a final odd byte too (1 byte).
pub(super) fn utf16_decode(
    bytes: &[u8],
    big_endian: bool,
    last: bool,
    sink: &mut DecodeSink<'_>,
) -> Result<usize, Error> {
    let unit = |i: usize| {
        let pair = [bytes[i], bytes[i + 1]];
        if big_endian {
            u16::from_be_bytes(pair)
        } else {
            u16::from_le_bytes(pair)
        }
    };
    let len = bytes.len();
    let mut i = 0;
    while i + 2 <= len {
        let u = unit(i);
        match u {
            0xD800..=0xDBFF => {
                if i + 4 <= len {
                    let lo = unit(i + 2);
                    if (0xDC00..=0xDFFF).contains(&lo) {
                        let cp =
                            0x10000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(lo) - 0xDC00);
                        sink.push(char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER));
                        i += 4;
                        continue;
                    }
                } else if !last {
                    return Ok(i);
                }
                sink.error(i, 2)?;
            }
            0xDC00..=0xDFFF => sink.error(i, 2)?,
            _ => sink.push_unit(u),
        }
        i += 2;
    }
    if i < len {
        if !last {
            return Ok(i);
        }
        sink.error(i, 1)?;
    }
    Ok(len)
}

/// UTF-32: values above U+10FFFF and surrogates are rejected (4 bytes), a
/// final incomplete unit too.
pub(super) fn utf32_decode(
    bytes: &[u8],
    big_endian: bool,
    last: bool,
    sink: &mut DecodeSink<'_>,
) -> Result<usize, Error> {
    let mut chunks = bytes.chunks_exact(4);
    for (k, c) in chunks.by_ref().enumerate() {
        let a = [c[0], c[1], c[2], c[3]];
        let v = if big_endian {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        };
        match char::from_u32(v) {
            Some(ch) => sink.push(ch),
            None => sink.error(k * 4, 4)?,
        }
    }
    let rest = chunks.remainder().len();
    if rest > 0 {
        if !last {
            return Ok(bytes.len() - rest);
        }
        sink.error(bytes.len() - rest, rest)?;
    }
    Ok(bytes.len())
}

pub(super) fn ascii_decode(bytes: &[u8], sink: &mut DecodeSink<'_>) -> Result<usize, Error> {
    for (i, &b) in bytes.iter().enumerate() {
        if b < 0x80 {
            sink.push(char::from(b));
        } else {
            sink.error(i, 1)?;
        }
    }
    Ok(bytes.len())
}

// ------------------------------------------------------------------ encode

pub(super) fn utf16_encode(text: &str, big_endian: bool, out: &mut Vec<u8>) {
    for u in text.encode_utf16() {
        out.extend_from_slice(&if big_endian {
            u.to_be_bytes()
        } else {
            u.to_le_bytes()
        });
    }
}

pub(super) fn utf32_encode(text: &str, big_endian: bool, out: &mut Vec<u8>) {
    for c in text.chars() {
        let v = u32::from(c);
        out.extend_from_slice(&if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        });
    }
}

pub(super) fn ascii_encode(text: &str, sink: &mut EncodeSink<'_>) -> Result<(), Error> {
    for (pos, c) in text.char_indices() {
        if c.is_ascii() {
            sink.out.push(c as u8);
        } else {
            sink.replace(c, pos, |out, r| {
                if r.is_ascii() {
                    out.push(r as u8);
                    true
                } else {
                    false
                }
            })?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------- UTF-7

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_value(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some(u32::from(b - b'A')),
        b'a'..=b'z' => Some(u32::from(b - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(b - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// RFC 2152 Set D ("directly encoded characters").
fn is_set_d(c: char) -> bool {
    c.is_ascii_alphanumeric() || "'(),-./:?".contains(c)
}

/// RFC 2152 Set O ("optional direct characters").
fn is_set_o(c: char) -> bool {
    "!\"#$%&*;<=>@[]^_`{|}".contains(c)
}

/// RFC 2152 Rules 1-3: the characters that may be represented directly
/// (Set D, Set O, SPACE, TAB, CR, LF). Everything else, including `\`, `~`,
/// NUL and the other controls, must be base64-encoded.
pub(super) fn is_direct(c: char) -> bool {
    is_set_d(c) || is_set_o(c) || matches!(c, ' ' | '\t' | '\r' | '\n')
}

/// A shifted (base64) sequence in progress.
#[derive(Clone, Debug)]
struct Run {
    /// Stream offset of the `+`.
    start: usize,
    /// Base64 characters consumed.
    chars: usize,
    bits: u32,
    nbits: u32,
    /// Code units completed.
    units: usize,
    /// A high surrogate waiting for its low half, with the stream span of
    /// the base64 characters that carry it.
    high: Option<(u16, usize, usize)>,
}

impl Run {
    /// Stream offset of base64 character `k` of the run.
    fn char_pos(&self, k: usize) -> usize {
        self.start.saturating_add(1 + k)
    }

    /// Stream span (offset, length) of the base64 characters that carry
    /// code unit `u` (bits 16u .. 16u + 15 of the run).
    fn unit_span(&self, u: usize) -> (usize, usize) {
        let first = 16 * u / 6;
        let last = (16 * u + 15) / 6;
        (self.char_pos(first), last - first + 1)
    }
}

/// Strict UTF-7 decoding (RFC 2152). Direct bytes must be characters the
/// RFC allows in direct form (`is_direct`) or `+`; each byte that is not is
/// rejected alone. In a shifted sequence, the rejection units are:
///
/// * an unpaired surrogate code unit: the base64 characters that carry its
///   16 bits (2 or 3 characters); the next code unit is decoded on its own;
/// * at the end of the sequence, padding that is not zero or is 6 bits or
///   more: the base64 characters that carry those bits;
/// * a `+` followed by no base64 character (other than `+-`): the `+`.
///
/// RFC 2152 Rule 2 converts "each half of the pair as a separate 16 bit
/// quantity (i.e., no special treatment)", so the decoded text is the
/// sequence of 16-bit units of all shifted sequences, and a surrogate pair
/// may be split between two of them when nothing comes between: a
/// well-formed sequence ending in a high surrogate, closed by the absorbed
/// `-`, and a sequence starting with the low surrogate right after it
/// (`+2D0-+3gA-` is U+1F600). Any other character in between (a direct
/// character, `+-`) leaves the high surrogate unpaired, and so does a
/// sequence with bad padding bits.
#[derive(Clone, Debug, Default)]
pub(super) struct Utf7Dec {
    run: Option<Run>,
    /// A high surrogate that ended a well-formed shifted sequence closed by
    /// `-`, with the stream span of its base64 characters: it pairs with a
    /// low surrogate starting a shifted sequence immediately after.
    pending: Option<(u16, usize, usize)>,
}

impl Utf7Dec {
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        let mut i = 0;
        loop {
            if let Some(run) = &mut self.run {
                while let Some(v) = bytes.get(i).copied().and_then(b64_value) {
                    run.bits = (run.bits << 6) | v;
                    run.nbits += 6;
                    run.chars += 1;
                    if run.nbits >= 16 {
                        run.nbits -= 16;
                        let unit = (run.bits >> run.nbits) as u16;
                        run.bits &= (1 << run.nbits) - 1;
                        let span = run.unit_span(run.units);
                        run.units += 1;
                        Self::unit(run, unit, span, sink)?;
                    }
                    i += 1;
                }
                if i == bytes.len() && !last {
                    return Ok(i);
                }
                // The run ends here (at a non-base64 byte or the end).
                let Some(mut run) = self.run.take() else {
                    continue;
                };
                let closed = bytes.get(i) == Some(&b'-');
                let padded = run.nbits >= 6 || run.bits != 0;
                if let Some(high) = run.high.take() {
                    if closed && !padded {
                        // May pair with a low surrogate in the next run.
                        self.pending = Some(high);
                    } else {
                        sink.error_at(high.1, high.2)?;
                    }
                }
                if run.units == 0 {
                    sink.error_at(run.start, 1 + run.chars)?;
                } else if padded {
                    // The characters holding bits past the last code unit.
                    let first = 16 * run.units / 6;
                    sink.error_at(run.char_pos(first), run.chars - first)?;
                }
                if closed {
                    i += 1;
                }
                continue;
            }
            let Some(&b) = bytes.get(i) else {
                if last {
                    self.unpaired(sink)?;
                }
                return Ok(i);
            };
            if b != b'+' {
                self.unpaired(sink)?;
                if is_direct(char::from(b)) {
                    sink.push(char::from(b));
                } else {
                    sink.error(i, 1)?;
                }
                i += 1;
                continue;
            }
            match bytes.get(i + 1) {
                None if !last => return Ok(i),
                Some(&b'-') => {
                    self.unpaired(sink)?;
                    sink.push('+');
                    i += 2;
                }
                _ => {
                    self.run = Some(Run {
                        start: sink.abs(i),
                        chars: 0,
                        bits: 0,
                        nbits: 0,
                        units: 0,
                        high: self.pending.take(),
                    });
                    i += 1;
                }
            }
        }
    }

    /// Rejects the pending high surrogate, if any: something other than a
    /// shifted sequence follows it.
    fn unpaired(&mut self, sink: &mut DecodeSink<'_>) -> Result<(), Error> {
        match self.pending.take() {
            Some((_, p, n)) => sink.error_at(p, n),
            None => Ok(()),
        }
    }

    /// One UTF-16 code unit of a run, carried by the characters at `span`.
    fn unit(
        run: &mut Run,
        u: u16,
        span: (usize, usize),
        sink: &mut DecodeSink<'_>,
    ) -> Result<(), Error> {
        if let Some((h, p, n)) = run.high.take() {
            if (0xDC00..=0xDFFF).contains(&u) {
                let cp = 0x10000 + ((u32::from(h) - 0xD800) << 10) + (u32::from(u) - 0xDC00);
                sink.push(char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER));
                return Ok(());
            }
            // The high surrogate is unpaired; `u` is decoded on its own.
            sink.error_at(p, n)?;
        }
        match u {
            0xD800..=0xDBFF => run.high = Some((u, span.0, span.1)),
            0xDC00..=0xDFFF => sink.error_at(span.0, span.1)?,
            _ => sink.push_unit(u),
        }
        Ok(())
    }
}

/// RFC 2152 encoder: Set D, Set O and SPACE, TAB, CR, LF (Rules 1-3) are
/// written directly (as in the RFC's examples), `+` as `+-`, everything else
/// (including `\` and `~`) as modified base64 of the UTF-16 code units.
/// A shifted sequence is closed with `-` except before Set D punctuation
/// (`'(),.:?`; `/` is a base64 character), as in the RFC's examples.
#[derive(Clone, Debug, Default)]
pub(super) struct Utf7Enc {
    shifted: bool,
    bits: u32,
    nbits: u32,
}

impl Utf7Enc {
    pub(super) fn encode(&mut self, text: &str, last: bool, out: &mut Vec<u8>) {
        let mut buf = [0u16; 2];
        for c in text.chars() {
            if is_direct(c) {
                self.close(out, Some(c as u8));
                out.push(c as u8);
            } else if c == '+' {
                self.close(out, Some(b'+'));
                out.extend_from_slice(b"+-");
            } else {
                if !self.shifted {
                    out.push(b'+');
                    self.shifted = true;
                }
                for &u in c.encode_utf16(&mut buf).iter() {
                    self.bits = (self.bits << 16) | u32::from(u);
                    self.nbits += 16;
                    while self.nbits >= 6 {
                        self.nbits -= 6;
                        out.push(B64[((self.bits >> self.nbits) & 63) as usize]);
                    }
                    self.bits &= (1 << self.nbits) - 1;
                }
            }
        }
        if last {
            self.close(out, None);
        }
    }

    /// Ends a shifted sequence now (`flush`): closed with `-`, so whatever
    /// follows is read correctly.
    pub(super) fn flush(&mut self, out: &mut Vec<u8>) {
        self.close(out, None);
    }

    /// Ends a shifted sequence; `next` is the byte written after it.
    fn close(&mut self, out: &mut Vec<u8>, next: Option<u8>) {
        if !self.shifted {
            return;
        }
        if self.nbits > 0 {
            out.push(B64[((self.bits << (6 - self.nbits)) & 63) as usize]);
        }
        // "-" is required before a base64 character or "-"; like the RFC's
        // examples it is omitted only before the Set D punctuation
        // ("A+ImIDkQ.", but "Hi Mom +Jjo-!" and "+ZeVnLIqe-").
        if !next.is_some_and(|b| b"'(),.:?".contains(&b)) {
            out.push(b'-');
        }
        *self = Utf7Enc::default();
    }
}
