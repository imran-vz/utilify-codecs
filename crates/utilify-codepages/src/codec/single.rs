//! Table-driven pages: single-byte and double-byte tables.

use super::{DecodeSink, EncodeSink};
use crate::Error;
use crate::page::PageDef;
use crate::table::{LEAD, UNMAPPED, encoder, spec_table};

/// Strict decoding with a page's table. A lead byte followed by a byte that
/// does not complete a mapped pair is rejected alone when that byte is
/// ASCII (so it is decoded next), and together with it otherwise; a lead
/// byte at the end is rejected alone.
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
        let v = t.single[usize::from(b)];
        if v == LEAD {
            let Some(&trail) = bytes.get(i + 1) else {
                if !last {
                    return Ok(i);
                }
                sink.error(i, 1)?;
                i += 1;
                continue;
            };
            let p = t.pair(b, trail);
            if p != UNMAPPED {
                sink.push_unit(p);
                i += 2;
            } else {
                let len = if trail < 0x80 { 1 } else { 2 };
                sink.error(i, len)?;
                i += len;
            }
        } else if v == UNMAPPED {
            sink.error(i, 1)?;
            i += 1;
        } else {
            sink.push_unit(v);
            i += 1;
        }
    }
    Ok(i)
}

pub(super) fn encode(
    page: &'static PageDef,
    text: &str,
    sink: &mut EncodeSink<'_>,
) -> Result<(), Error> {
    let Some(enc) = encoder(page) else {
        return Ok(());
    };
    for (pos, c) in text.char_indices() {
        match enc.get(c) {
            Some(code) => code.push(sink.out),
            None => sink.replace(c, pos, |out, r| match enc.get(r) {
                Some(code) => {
                    code.push(out);
                    true
                }
                None => false,
            })?,
        }
    }
    Ok(())
}
