//! Stateful 7-bit CJK encodings: ISO-2022-JP (50220, 50221, 50222),
//! ISO-2022-KR (50225, RFC 1557), ISO-2022-CN (50227, RFC 1922, GB 2312
//! only) and HZ (52936, RFC 1843).

use alloc::vec::Vec;

use super::{DecodeSink, EncodeSink};
use crate::Error;
use crate::extra::{jis0208, jis0208_encoder, whatwg};
use crate::page::{JpVariant, find};
use crate::table::{Code, Encoder, SpecTable, UNMAPPED, encoder, spec_table};

const ESC: u8 = 0x1B;
const SO: u8 = 0x0E;
const SI: u8 = 0x0F;

/// A 94×94 set stored in EUC layout (0xA1-0xFE pairs) in a page table.
struct Set94 {
    table: &'static SpecTable,
    encoder: &'static Encoder,
}

impl Set94 {
    fn of_page(number: u16) -> Option<Set94> {
        let page = find(number)?;
        Some(Set94 {
            table: spec_table(page)?,
            encoder: encoder(page)?,
        })
    }

    fn jis0208() -> Set94 {
        Set94 {
            table: jis0208(),
            encoder: jis0208_encoder(),
        }
    }

    /// 7-bit pair (0x21-0x7E each) -> character.
    fn decode(&self, a: u8, b: u8) -> Option<char> {
        if !(0x21..=0x7E).contains(&a) || !(0x21..=0x7E).contains(&b) {
            return None;
        }
        let v = self.table.pair(a | 0x80, b | 0x80);
        if v == UNMAPPED {
            return None;
        }
        char::from_u32(u32::from(v))
    }

    /// Character -> 7-bit pair, when the character is in the 94×94 area.
    fn encode(&self, c: char) -> Option<[u8; 2]> {
        match self.encoder.get(c)? {
            Code::Two(a @ 0xA1..=0xFE, b @ 0xA1..=0xFE) => Some([a & 0x7F, b & 0x7F]),
            _ => None,
        }
    }
}

fn decode_pair(set: Option<&Set94>, a: u8, b: u8) -> Option<char> {
    set.and_then(|s| s.decode(a, b))
}

/// Whether `rest` (fewer bytes than `seq`) could still become `seq`.
fn may_become(rest: &[u8], seq: &[u8]) -> bool {
    rest.len() < seq.len() && seq.starts_with(rest)
}

// ------------------------------------------------------------ ISO-2022-JP

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JpState {
    Ascii,
    Roman,
    Katakana,
    LeadByte,
    TrailByte,
    EscapeStart,
    Escape,
}

enum Step {
    /// The byte was consumed.
    Consumed,
    /// The byte is processed again (in the new state).
    Again,
    /// End of input reached in a state that needs nothing more.
    Done,
    /// An escape sequence was rejected: process this byte (the one after
    /// ESC, at this stream offset) again, then the current byte.
    Restore(u8, usize),
}

/// The ISO-2022-JP decoder of the WHATWG Encoding Standard, §12.2.1, a
/// byte-at-a-time state machine. Code page 50222 additionally accepts SO
/// ... SI around JIS X 0201 katakana (bytes 0x21-0x5F), as Microsoft's
/// encoder writes it.
#[derive(Clone, Debug)]
pub(super) struct JpDec {
    shift_out: bool,
    /// Accept text that ends outside ASCII (`Options::accept_unterminated`).
    accept_unterminated: bool,
    /// Stream offset of the escape sequence or SO that last left ASCII, while
    /// the text is not in ASCII.
    left_ascii: Option<usize>,
    state: JpState,
    output_state: JpState,
    so_saved: Option<JpState>,
    leading: u8,
    lead_pos: usize,
    esc_pos: usize,
    output: bool,
}

impl JpDec {
    pub(super) fn new(variant: JpVariant, accept_unterminated: bool) -> Self {
        JpDec {
            shift_out: variant == JpVariant::Cp50222,
            accept_unterminated,
            left_ascii: None,
            state: JpState::Ascii,
            output_state: JpState::Ascii,
            so_saved: None,
            leading: 0,
            lead_pos: 0,
            esc_pos: 0,
            output: false,
        }
    }

    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        let set = Set94::jis0208();
        let mut i = 0;
        loop {
            let byte = bytes.get(i).copied();
            if byte.is_none() && !last {
                return Ok(i);
            }
            let pos = sink.abs(i);
            let was_ascii = self.in_ascii();
            let start = if byte == Some(SO) { pos } else { self.esc_pos };
            let step = self.step(&set, byte, pos, sink)?;
            match (was_ascii, self.in_ascii()) {
                (true, false) => self.left_ascii = Some(start),
                (_, true) => self.left_ascii = None,
                _ => {}
            }
            match step {
                Step::Consumed => i += 1,
                Step::Again => {}
                Step::Done => {
                    // RFC 1468: the text must end in ASCII. Every character
                    // has been decoded, so only a strict decoder reports it;
                    // the replacement policies have nothing to replace.
                    let check = sink.fails() && !self.accept_unterminated;
                    if let (Some(p), true) = (self.left_ascii, check) {
                        let end = sink.abs(bytes.len());
                        sink.error_at(p, end.saturating_sub(p).max(1))?;
                    }
                    return Ok(bytes.len());
                }
                Step::Restore(b, p) => {
                    // `b` is 0x24 or 0x28: in the output state it is
                    // always consumed.
                    let _ = self.step(&set, Some(b), p, sink)?;
                }
            }
        }
    }

    /// Whether G0 is ASCII and no SO is in effect (the designation, not a
    /// pending escape sequence).
    fn in_ascii(&self) -> bool {
        self.output_state == JpState::Ascii && self.so_saved.is_none()
    }

    fn step(
        &mut self,
        set: &Set94,
        byte: Option<u8>,
        pos: usize,
        sink: &mut DecodeSink<'_>,
    ) -> Result<Step, Error> {
        if self.shift_out
            && matches!(
                self.state,
                JpState::Ascii | JpState::Roman | JpState::Katakana | JpState::LeadByte
            )
        {
            if byte == Some(SO) && self.so_saved.is_none() {
                self.so_saved = Some(self.state);
                self.state = JpState::Katakana;
                return Ok(Step::Consumed);
            }
            if byte == Some(SI) {
                if let Some(s) = self.so_saved.take() {
                    self.state = s;
                    return Ok(Step::Consumed);
                }
            }
        }
        match self.state {
            JpState::Ascii | JpState::Roman => match byte {
                None => Ok(Step::Done),
                Some(ESC) => {
                    self.esc_pos = pos;
                    self.state = JpState::EscapeStart;
                    Ok(Step::Consumed)
                }
                Some(b @ 0x00..=0x7F) if b != SO && b != SI => {
                    self.output = false;
                    let c = match (self.state, b) {
                        (JpState::Roman, 0x5C) => '\u{A5}',
                        (JpState::Roman, 0x7E) => '\u{203E}',
                        _ => char::from(b),
                    };
                    sink.push(c);
                    Ok(Step::Consumed)
                }
                Some(_) => {
                    self.output = false;
                    sink.error_at(pos, 1)?;
                    Ok(Step::Consumed)
                }
            },
            JpState::Katakana => match byte {
                None => Ok(Step::Done),
                Some(ESC) => {
                    self.esc_pos = pos;
                    self.state = JpState::EscapeStart;
                    Ok(Step::Consumed)
                }
                Some(b @ 0x21..=0x5F) => {
                    self.output = false;
                    sink.push(
                        char::from_u32(0xFF61 - 0x21 + u32::from(b))
                            .unwrap_or(char::REPLACEMENT_CHARACTER),
                    );
                    Ok(Step::Consumed)
                }
                Some(_) => {
                    self.output = false;
                    sink.error_at(pos, 1)?;
                    Ok(Step::Consumed)
                }
            },
            JpState::LeadByte => match byte {
                None => Ok(Step::Done),
                Some(ESC) => {
                    self.esc_pos = pos;
                    self.state = JpState::EscapeStart;
                    Ok(Step::Consumed)
                }
                Some(b @ 0x21..=0x7E) => {
                    self.output = false;
                    self.leading = b;
                    self.lead_pos = pos;
                    self.state = JpState::TrailByte;
                    Ok(Step::Consumed)
                }
                Some(_) => {
                    self.output = false;
                    sink.error_at(pos, 1)?;
                    Ok(Step::Consumed)
                }
            },
            JpState::TrailByte => match byte {
                Some(ESC) => {
                    self.esc_pos = pos;
                    self.state = JpState::EscapeStart;
                    sink.error_at(self.lead_pos, 1)?;
                    Ok(Step::Consumed)
                }
                Some(b @ 0x21..=0x7E) => {
                    self.state = JpState::LeadByte;
                    match set.decode(self.leading, b) {
                        Some(c) => sink.push(c),
                        None => sink.error_at(self.lead_pos, 2)?,
                    }
                    Ok(Step::Consumed)
                }
                None => {
                    self.state = JpState::LeadByte;
                    sink.error_at(self.lead_pos, 1)?;
                    Ok(Step::Again)
                }
                Some(_) => {
                    self.state = JpState::LeadByte;
                    sink.error_at(self.lead_pos, 2)?;
                    Ok(Step::Consumed)
                }
            },
            JpState::EscapeStart => match byte {
                Some(b @ (0x24 | 0x28)) => {
                    self.leading = b;
                    self.state = JpState::Escape;
                    Ok(Step::Consumed)
                }
                _ => {
                    // The byte (if any) is restored to the queue.
                    self.output = false;
                    self.state = self.output_state;
                    sink.error_at(self.esc_pos, 1)?;
                    Ok(Step::Again)
                }
            },
            JpState::Escape => {
                let lead = self.leading;
                self.leading = 0;
                let next = match (lead, byte) {
                    (0x28, Some(0x42)) => Some(JpState::Ascii),
                    (0x28, Some(0x4A)) => Some(JpState::Roman),
                    (0x28, Some(0x49)) => Some(JpState::Katakana),
                    (0x24, Some(0x40 | 0x42)) => Some(JpState::LeadByte),
                    _ => None,
                };
                if let Some(s) = next {
                    self.so_saved = None;
                    self.state = s;
                    self.output_state = s;
                    let had_output = self.output;
                    self.output = true;
                    if had_output {
                        sink.error_at(self.esc_pos, 3)?;
                    }
                    Ok(Step::Consumed)
                } else {
                    // Restore « lead, byte »: continue after the ESC.
                    self.output = false;
                    self.state = self.output_state;
                    sink.error_at(self.esc_pos, 1)?;
                    Ok(Step::Restore(lead, self.esc_pos.saturating_add(1)))
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JpOut {
    Ascii,
    Roman,
    Jis0208,
    Katakana,
}

/// The ISO-2022-JP encoder of the WHATWG Encoding Standard, §12.2.2 (code
/// page 50220), except that U+2212 MINUS SIGN is unencodable: the Standard
/// writes it as U+FF0D FULLWIDTH HYPHEN-MINUS, which then decodes as
/// U+FF0D, whereas the published table (JIS X 0208 as CP932 maps it) has no
/// code for U+2212. 50221 writes halfwidth katakana with `ESC ( I` instead
/// of converting them to fullwidth, 50222 with SO ... SI.
#[derive(Clone, Debug)]
pub(super) struct JpEnc {
    variant: JpVariant,
    state: JpOut,
    so: bool,
}

impl JpEnc {
    pub(super) fn new(variant: JpVariant) -> Self {
        JpEnc {
            variant,
            state: JpOut::Ascii,
            so: false,
        }
    }

    pub(super) fn encode(
        &mut self,
        text: &str,
        last: bool,
        sink: &mut EncodeSink<'_>,
    ) -> Result<(), Error> {
        let set = Set94::jis0208();
        for (pos, c) in text.char_indices() {
            if !self.encode_one(&set, sink.out, c) {
                sink.replace(c, pos, |out, r| self.encode_one(&set, out, r))?;
            }
        }
        if last {
            if self.so {
                sink.out.push(SI);
            }
            if self.state != JpOut::Ascii {
                sink.out.extend_from_slice(&[ESC, b'(', b'B']);
            }
        }
        Ok(())
    }

    /// Returns false when `c` is unencodable. Nothing is written for an
    /// unencodable character, so the replacement character makes its own
    /// state change (two escape sequences in a row are an error for the
    /// decoder, §12.2.1).
    fn encode_one(&mut self, set: &Set94, out: &mut Vec<u8>, mut c: char) -> bool {
        let cp = u32::from(c);
        // SO, SI and ESC are errors in the ASCII and Roman states (step 2),
        // and every other state switches to ASCII for them first (step 5,
        // the code point is processed again): they are never encodable.
        if matches!(cp, 0x0E | 0x0F | 0x1B) {
            return false;
        }
        // The standard restores the code point to the queue after a state
        // change and processes it again: loop until it is written.
        loop {
            let half_kana = ('\u{FF61}'..='\u{FF9F}').contains(&c);
            if self.so && !(half_kana && self.variant == JpVariant::Cp50222) {
                out.push(SI);
                self.so = false;
            }
            if self.state == JpOut::Ascii && c.is_ascii() {
                out.push(cp as u8);
                return true;
            }
            if self.state == JpOut::Roman {
                if c.is_ascii() && c != '\\' && c != '~' {
                    out.push(cp as u8);
                    return true;
                }
                if c == '\u{A5}' {
                    out.push(0x5C);
                    return true;
                }
                if c == '\u{203E}' {
                    out.push(0x7E);
                    return true;
                }
            }
            if c.is_ascii() {
                out.extend_from_slice(&[ESC, b'(', b'B']);
                self.state = JpOut::Ascii;
                continue;
            }
            if c == '\u{A5}' || c == '\u{203E}' {
                out.extend_from_slice(&[ESC, b'(', b'J']);
                self.state = JpOut::Roman;
                continue;
            }
            if half_kana {
                let b = (u32::from(c) - 0xFF61 + 0x21) as u8;
                match self.variant {
                    JpVariant::Cp50221 => {
                        if self.state != JpOut::Katakana {
                            out.extend_from_slice(&[ESC, b'(', b'I']);
                            self.state = JpOut::Katakana;
                        }
                        out.push(b);
                        return true;
                    }
                    JpVariant::Cp50222 => {
                        if !self.so {
                            out.push(SO);
                            self.so = true;
                        }
                        out.push(b);
                        return true;
                    }
                    JpVariant::Cp50220 => {
                        let v = whatwg()
                            .katakana
                            .get((u32::from(c) - 0xFF61) as usize)
                            .copied()
                            .unwrap_or(UNMAPPED);
                        c = char::from_u32(u32::from(v)).unwrap_or(c);
                    }
                }
            }
            match set.encode(c) {
                Some(pair) => {
                    if self.state != JpOut::Jis0208 {
                        out.extend_from_slice(&[ESC, b'$', b'B']);
                        self.state = JpOut::Jis0208;
                    }
                    out.extend_from_slice(&pair);
                    return true;
                }
                // Step 9 would switch back to ASCII before reporting the
                // error; the next character written makes any switch needed.
                None => return false,
            }
        }
    }
}

// ----------------------------------------------------------- ISO-2022-KR

const KR_DESIGNATOR: &[u8] = &[ESC, b'$', b')', b'C'];

/// RFC 1557 decoder: `ESC $ ) C` designates KS X 1001 (KS C 5601) as G1,
/// SO / SI switch between it and ASCII; inside SO only pairs of 0x21-0x7E.
#[derive(Clone, Debug, Default)]
pub(super) struct KrDec {
    designated: bool,
    shifted: bool,
}

impl KrDec {
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        let set = Set94::of_page(949);
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == ESC {
                let rest = &bytes[i..];
                if rest.starts_with(KR_DESIGNATOR) {
                    self.designated = true;
                    i += 4;
                } else if !last && may_become(rest, KR_DESIGNATOR) {
                    return Ok(i);
                } else {
                    sink.error(i, 1)?;
                    i += 1;
                }
                continue;
            }
            if b == SO {
                if self.designated {
                    self.shifted = true;
                } else {
                    sink.error(i, 1)?;
                }
                i += 1;
                continue;
            }
            if b == SI {
                self.shifted = false;
                i += 1;
                continue;
            }
            if b >= 0x80 {
                sink.error(i, 1)?;
                i += 1;
                continue;
            }
            if !self.shifted {
                sink.push(char::from(b));
                i += 1;
                continue;
            }
            let next = bytes.get(i + 1).copied();
            if next.is_none() && !last {
                return Ok(i);
            }
            let pair = next.filter(|t| (0x21..=0x7E).contains(t));
            match pair {
                Some(t) if set.is_some() && (0x21..=0x7E).contains(&b) => {
                    match decode_pair(set.as_ref(), b, t) {
                        Some(c) => sink.push(c),
                        None => sink.error(i, 2)?,
                    }
                    i += 2;
                }
                _ => {
                    sink.error(i, 1)?;
                    i += 1;
                }
            }
        }
        Ok(i)
    }
}

/// Before the designator, the encoder holds back at most this many bytes
/// of the current line (then it designates at the start of that line).
const KR_HOLD: usize = 1024;

/// RFC 1557 encoder: the designator once, "in the beginning of a line
/// before any appearance of SO", at the start of the line that first needs
/// it (also for replacement characters); SO before and SI after each run of
/// KS X 1001 characters.
#[derive(Clone, Debug, Default)]
pub(super) struct KrEnc {
    designated: bool,
    shifted: bool,
    /// The current line's output while not designated.
    held: Vec<u8>,
}

impl KrEnc {
    pub(super) fn encode(
        &mut self,
        text: &str,
        last: bool,
        sink: &mut EncodeSink<'_>,
    ) -> Result<(), Error> {
        let set = Set94::of_page(949);
        for (pos, c) in text.char_indices() {
            if !self.encode_one(set.as_ref(), sink.out, c) {
                sink.replace(c, pos, |out, r| self.encode_one(set.as_ref(), out, r))?;
            }
        }
        if last {
            if self.shifted {
                sink.out.push(SI);
                self.shifted = false;
            }
            sink.out.append(&mut self.held);
        }
        Ok(())
    }

    /// Writes the held-back line, designating at its start (a designator
    /// at the beginning of a line is valid whether or not SO follows).
    pub(super) fn flush(&mut self, out: &mut Vec<u8>) {
        if !self.designated && !self.held.is_empty() {
            self.designate(out);
        }
    }

    fn designate(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(KR_DESIGNATOR);
        out.append(&mut self.held);
        self.designated = true;
    }

    fn write_ascii(&mut self, out: &mut Vec<u8>, b: u8) {
        if self.designated {
            out.push(b);
            return;
        }
        self.held.push(b);
        if b == b'\n' {
            out.append(&mut self.held);
        } else if self.held.len() >= KR_HOLD {
            self.designate(out);
        }
    }

    fn encode_one(&mut self, set: Option<&Set94>, out: &mut Vec<u8>, c: char) -> bool {
        if c.is_ascii() {
            if matches!(c, '\u{0E}' | '\u{0F}' | '\u{1B}') {
                return false;
            }
            if self.shifted {
                out.push(SI);
                self.shifted = false;
            }
            self.write_ascii(out, c as u8);
            return true;
        }
        match set.and_then(|s| s.encode(c)) {
            Some(pair) => {
                if !self.designated {
                    self.designate(out);
                }
                if !self.shifted {
                    out.push(SO);
                    self.shifted = true;
                }
                out.extend_from_slice(&pair);
                true
            }
            None => false,
        }
    }
}

// ----------------------------------------------------------- ISO-2022-CN

const CN_GB2312: &[u8] = b"\x1b$)A";
const CN_CNS1: &[u8] = b"\x1b$)G";
const CN_CNS2: &[u8] = b"\x1b$*H";
const CN_SS2: &[u8] = b"\x1bN";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum G1 {
    #[default]
    None,
    Gb2312,
    Cns,
}

/// RFC 1922 decoder for the GB 2312 part of ISO-2022-CN. The CNS 11643
/// designations (`ESC $ ) G`, `ESC $ * H`) and SS2 are recognised, but CNS
/// characters are rejected (no CNS 11643 table is included). Each line
/// starts in ASCII without a designation.
#[derive(Clone, Debug, Default)]
pub(super) struct CnDec {
    g1: G1,
    shifted: bool,
}

impl CnDec {
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        let set = Set94::of_page(20936);
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == ESC {
                let rest = &bytes[i..];
                if !last
                    && rest.len() < 4
                    && (rest.starts_with(CN_SS2)
                        || [CN_GB2312, CN_CNS1, CN_CNS2]
                            .iter()
                            .any(|s| may_become(rest, s)))
                {
                    return Ok(i);
                }
                if rest.starts_with(CN_GB2312) {
                    self.g1 = G1::Gb2312;
                    i += 4;
                } else if rest.starts_with(CN_CNS1) {
                    self.g1 = G1::Cns;
                    i += 4;
                } else if rest.starts_with(CN_CNS2) {
                    i += 4;
                } else if rest.starts_with(CN_SS2) {
                    // SS2 + two bytes of CNS 11643 plane 2: unsupported.
                    let len = rest.len().min(4);
                    sink.error(i, len)?;
                    i += len;
                } else {
                    sink.error(i, 1)?;
                    i += 1;
                }
                continue;
            }
            if b == SO {
                if self.g1 == G1::None {
                    sink.error(i, 1)?;
                } else {
                    self.shifted = true;
                }
                i += 1;
                continue;
            }
            if b == SI {
                self.shifted = false;
                i += 1;
                continue;
            }
            if b >= 0x80 {
                sink.error(i, 1)?;
                i += 1;
                continue;
            }
            if !self.shifted {
                if b == b'\n' {
                    self.g1 = G1::None;
                }
                sink.push(char::from(b));
                i += 1;
                continue;
            }
            let next = bytes.get(i + 1).copied();
            if next.is_none() && !last {
                return Ok(i);
            }
            match next.filter(|t| (0x21..=0x7E).contains(t)) {
                Some(t) if (0x21..=0x7E).contains(&b) => {
                    let c = match self.g1 {
                        G1::Gb2312 => decode_pair(set.as_ref(), b, t),
                        _ => None,
                    };
                    match c {
                        Some(c) => sink.push(c),
                        None => sink.error(i, 2)?,
                    }
                    i += 2;
                }
                _ => {
                    sink.error(i, 1)?;
                    i += 1;
                }
            }
        }
        Ok(i)
    }
}

/// RFC 1922 encoder (GB 2312 only): per line, `ESC $ ) A` before the first
/// SO; SI before every ASCII character, so each line ends in ASCII.
#[derive(Clone, Debug, Default)]
pub(super) struct CnEnc {
    shifted: bool,
    designated: bool,
}

impl CnEnc {
    pub(super) fn encode(
        &mut self,
        text: &str,
        last: bool,
        sink: &mut EncodeSink<'_>,
    ) -> Result<(), Error> {
        let set = Set94::of_page(20936);
        for (pos, c) in text.char_indices() {
            if !self.encode_one(set.as_ref(), sink.out, c) {
                sink.replace(c, pos, |out, r| self.encode_one(set.as_ref(), out, r))?;
            }
        }
        if last && self.shifted {
            sink.out.push(SI);
            self.shifted = false;
        }
        Ok(())
    }

    fn encode_one(&mut self, set: Option<&Set94>, out: &mut Vec<u8>, c: char) -> bool {
        if c.is_ascii() {
            if matches!(c, '\u{0E}' | '\u{0F}' | '\u{1B}') {
                return false;
            }
            if self.shifted {
                out.push(SI);
                self.shifted = false;
            }
            if c == '\n' {
                self.designated = false;
            }
            out.push(c as u8);
            return true;
        }
        match set.and_then(|s| s.encode(c)) {
            Some(pair) => {
                if !self.designated {
                    out.extend_from_slice(CN_GB2312);
                    self.designated = true;
                }
                if !self.shifted {
                    out.push(SO);
                    self.shifted = true;
                }
                out.extend_from_slice(&pair);
                true
            }
            None => false,
        }
    }
}

// --------------------------------------------------------------------- HZ

/// RFC 1843 decoder. ASCII mode: `~~` is `~`, `~{` enters GB mode, `~` LF
/// is a line continuation; GB mode: pairs with a first byte 0x21-0x77 and a
/// second byte 0x21-0x7E, until `~}`.
#[derive(Clone, Debug, Default)]
pub(super) struct HzDec {
    gb: bool,
}

impl HzDec {
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        let set = Set94::of_page(20936);
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b >= 0x80 {
                sink.error(i, 1)?;
                i += 1;
                continue;
            }
            let next = bytes.get(i + 1).copied();
            if !self.gb {
                if b == b'~' {
                    match next {
                        None if !last => return Ok(i),
                        Some(b'~') => sink.push('~'),
                        Some(b'{') => self.gb = true,
                        Some(b'\n') => {}
                        _ => {
                            sink.error(i, 1)?;
                            i += 1;
                            continue;
                        }
                    }
                    i += 2;
                } else {
                    sink.push(char::from(b));
                    i += 1;
                }
                continue;
            }
            if next.is_none() && !last {
                return Ok(i);
            }
            if b == b'~' {
                if next == Some(b'}') {
                    self.gb = false;
                    i += 2;
                } else {
                    sink.error(i, 1)?;
                    i += 1;
                }
                continue;
            }
            match next {
                Some(t @ 0x21..=0x7E) if set.is_some() && (0x21..=0x77).contains(&b) => {
                    match decode_pair(set.as_ref(), b, t) {
                        Some(c) => sink.push(c),
                        None => sink.error(i, 2)?,
                    }
                    i += 2;
                }
                _ => {
                    sink.error(i, 1)?;
                    i += 1;
                }
            }
        }
        Ok(i)
    }
}

/// RFC 1843 encoder: `~` as `~~`, runs of GB 2312 characters inside
/// `~{` ... `~}`.
#[derive(Clone, Debug, Default)]
pub(super) struct HzEnc {
    gb: bool,
}

impl HzEnc {
    pub(super) fn encode(
        &mut self,
        text: &str,
        last: bool,
        sink: &mut EncodeSink<'_>,
    ) -> Result<(), Error> {
        let set = Set94::of_page(20936);
        for (pos, c) in text.char_indices() {
            if !self.encode_one(set.as_ref(), sink.out, c) {
                sink.replace(c, pos, |out, r| self.encode_one(set.as_ref(), out, r))?;
            }
        }
        if last && self.gb {
            sink.out.extend_from_slice(b"~}");
            self.gb = false;
        }
        Ok(())
    }

    fn encode_one(&mut self, set: Option<&Set94>, out: &mut Vec<u8>, c: char) -> bool {
        if c.is_ascii() {
            if self.gb {
                out.extend_from_slice(b"~}");
                self.gb = false;
            }
            if c == '~' {
                out.extend_from_slice(b"~~");
            } else {
                out.push(c as u8);
            }
            return true;
        }
        match set.and_then(|s| s.encode(c)).filter(|p| p[0] <= 0x77) {
            Some(pair) => {
                if !self.gb {
                    out.extend_from_slice(b"~{");
                    self.gb = true;
                }
                out.extend_from_slice(&pair);
                true
            }
            None => false,
        }
    }
}
