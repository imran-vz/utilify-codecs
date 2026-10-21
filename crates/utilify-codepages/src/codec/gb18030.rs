//! GB18030 (code page 54936) per the WHATWG Encoding Standard, §10.2
//! ("gb18030 decoder" / "gb18030 encoder"), with index gb18030 and index
//! gb18030 ranges.

use alloc::vec::Vec;

use super::{DecodeSink, EncodeSink};
use crate::Error;
use crate::extra::whatwg;
use crate::page::PageDef;
use crate::table::{SpecTable, UNMAPPED, encoder, spec_table};

/// The encoder's side table for code points that GB18030-2022 moved
/// (Encoding Standard §10.2.2, step "If there is a row in the table below").
const SIDE_TABLE: [(u32, [u8; 2]); 18] = [
    (0xE78D, [0xA6, 0xD9]),
    (0xE78E, [0xA6, 0xDA]),
    (0xE78F, [0xA6, 0xDB]),
    (0xE790, [0xA6, 0xDC]),
    (0xE791, [0xA6, 0xDD]),
    (0xE792, [0xA6, 0xDE]),
    (0xE793, [0xA6, 0xDF]),
    (0xE794, [0xA6, 0xEC]),
    (0xE795, [0xA6, 0xED]),
    (0xE796, [0xA6, 0xF3]),
    (0xE81E, [0xFE, 0x59]),
    (0xE826, [0xFE, 0x61]),
    (0xE82B, [0xFE, 0x66]),
    (0xE82C, [0xFE, 0x67]),
    (0xE832, [0xFE, 0x6D]),
    (0xE843, [0xFE, 0x7E]),
    (0xE854, [0xFE, 0x90]),
    (0xE864, [0xFE, 0xA0]),
];

/// index gb18030 ranges code point (Encoding Standard §5).
fn ranges_code_point(pointer: u32) -> Option<u32> {
    if (pointer > 39419 && pointer < 189000) || pointer > 1237575 {
        return None;
    }
    if pointer == 7457 {
        return Some(0xE7C7);
    }
    let r = &whatwg().ranges;
    let i = r.partition_point(|&(p, _)| p <= pointer).checked_sub(1)?;
    let (offset, cp) = r[i];
    Some(cp + pointer - offset)
}

/// index gb18030 ranges pointer (Encoding Standard §5).
fn ranges_pointer(cp: u32) -> u32 {
    if cp == 0xE7C7 {
        return 7457;
    }
    let r = &whatwg().ranges;
    let i = r.partition_point(|&(_, c)| c <= cp).saturating_sub(1);
    let (pointer, offset) = r[i];
    pointer + cp - offset
}

fn two_byte(t: &SpecTable, lead: u8, byte: u8) -> Option<char> {
    let v = t.pair(lead, byte);
    if v == UNMAPPED {
        return None;
    }
    char::from_u32(u32::from(v))
}

pub(super) fn decode(
    page: &'static PageDef,
    bytes: &[u8],
    last: bool,
    sink: &mut DecodeSink<'_>,
) -> Result<usize, Error> {
    let Some(t) = spec_table(page) else {
        return Ok(bytes.len());
    };
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            sink.push(char::from(b));
            i += 1;
            continue;
        }
        if b == 0x80 {
            sink.push('\u{20AC}');
            i += 1;
            continue;
        }
        if b == 0xFF {
            sink.error(i, 1)?;
            i += 1;
            continue;
        }
        // b is 0x81..=0xFE: first byte.
        let Some(&b2) = bytes.get(i + 1) else {
            if !last {
                return Ok(i);
            }
            sink.error(i, 1)?;
            break;
        };
        if (0x30..=0x39).contains(&b2) {
            // four-byte sequence
            let b3 = bytes.get(i + 2).copied();
            match b3 {
                Some(b3 @ 0x81..=0xFE) => match bytes.get(i + 3).copied() {
                    Some(b4 @ 0x30..=0x39) => {
                        let pointer = (u32::from(b) - 0x81) * 12600
                            + (u32::from(b2) - 0x30) * 1260
                            + (u32::from(b3) - 0x81) * 10
                            + u32::from(b4)
                            - 0x30;
                        match ranges_code_point(pointer).and_then(char::from_u32) {
                            Some(c) => sink.push(c),
                            None => sink.error(i, 4)?,
                        }
                        i += 4;
                    }
                    // "Restore « second, third, byte »": only the first byte is consumed.
                    Some(_) => {
                        sink.error(i, 1)?;
                        i += 1;
                    }
                    None => {
                        if !last {
                            return Ok(i);
                        }
                        sink.error(i, bytes.len() - i)?;
                        break;
                    }
                },
                Some(_) => {
                    sink.error(i, 1)?;
                    i += 1;
                }
                None => {
                    if !last {
                        return Ok(i);
                    }
                    sink.error(i, 2)?;
                    break;
                }
            }
            continue;
        }
        match two_byte(t, b, b2) {
            Some(c) => {
                sink.push(c);
                i += 2;
            }
            None => {
                // An ASCII byte is restored to the queue.
                let len = if b2 < 0x80 { 1 } else { 2 };
                sink.error(i, len)?;
                i += len;
            }
        }
    }
    Ok(bytes.len())
}

pub(super) fn encode(
    page: &'static PageDef,
    text: &str,
    sink: &mut EncodeSink<'_>,
) -> Result<(), Error> {
    let Some(enc) = encoder(page) else {
        return Ok(());
    };
    let encode_one = |out: &mut Vec<u8>, c: char| -> bool {
        let cp = u32::from(c);
        if cp < 0x80 {
            out.push(cp as u8);
            return true;
        }
        if cp == 0xE5E5 {
            return false;
        }
        if let Some((_, bytes)) = SIDE_TABLE.iter().find(|(c2, _)| *c2 == cp) {
            out.extend_from_slice(bytes);
            return true;
        }
        if let Some(code @ crate::table::Code::Two(..)) = enc.get(c) {
            code.push(out);
            return true;
        }
        let mut pointer = ranges_pointer(cp);
        let b1 = pointer / 12600;
        pointer %= 12600;
        let b2 = pointer / 1260;
        pointer %= 1260;
        let b3 = pointer / 10;
        let b4 = pointer % 10;
        out.extend_from_slice(&[
            (b1 + 0x81) as u8,
            (b2 + 0x30) as u8,
            (b3 + 0x81) as u8,
            (b4 + 0x30) as u8,
        ]);
        true
    };
    for (pos, c) in text.char_indices() {
        if !encode_one(sink.out, c) {
            sink.replace(c, pos, encode_one)?;
        }
    }
    Ok(())
}
