//! Registered CJK charsets exactly as their standards define them, and
//! UCS-2.
//!
//! Strict decoding and all encoding use the registered charset: its byte
//! structure, its repertoire and (for the JIS charsets) the JIS mapping.
//! Lenient decoding instead uses the Windows code page for the charset
//! (936, 949, 950, 932, 51932, 50220), see
//! [`crate::Charset::decode_lenient`].
//!
//! | Charset | Strict repertoire | Mapping |
//! |---|---|---|
//! | GB2312 | GB 2312 in EUC-CN form (RFC 1922 §2): A1-FE A1-FE cells assigned in code page 20936 (7445) | code page 936 (GB 18030's mapping of these cells) |
//! | EUC-KR, KS_C_5601-1987 | KS X 1001 in EUC form (RFC 1557 §1): A1-FE A1-FE cells assigned in 20949 (8226) | code page 949 (identical to unicode.org KSX1001.TXT on all 8224 of its cells) |
//! | Big5 | Big5-1984: A140-A3BF symbols, A440-C67E and C940-F9D5 hanzi (13461) | code page 950 |
//! | Shift_JIS | JIS X 0201 (Roman: ASCII but 0x5C U+00A5, 0x7E U+203E; katakana A1-DF), JIS X 0208 (6879) | unicode.org SHIFTJIS.TXT / JIS0208.TXT |
//! | EUC-JP | ASCII, JIS X 0208, JIS X 0201 katakana after SS2, JIS X 0212 after SS3 (6067) | JIS0208.TXT, JIS0212.TXT |
//! | ISO-2022-JP | RFC 1468: ESC ( B ASCII, ESC ( J JIS X 0201 Roman, ESC $ @ / ESC $ B JIS X 0208 | JIS0208.TXT; Roman 0x5C is U+00A5, 0x7E U+203E |
//!
//! Rejected sequences (strict decoding with replacement): a byte that cannot start a
//! character is rejected alone; a lead byte whose trail byte does not
//! complete a character is rejected with that trail byte, unless the trail
//! byte is ASCII (then it is decoded next).

use alloc::string::String;
use alloc::vec::Vec;
use std::sync::OnceLock;

use utilify_codepages::{Error, OnError, Options};

use crate::charset::Kind;
use crate::jis_generated::{JIS0208, JIS0212};

type JisTable = [u8; 94 * 94 * 2];

/// The character of a JIS X 0208 / 0212 cell (row and cell 1-94).
fn jis(table: &JisTable, row: u8, cell: u8) -> Option<char> {
    if !(1..=94).contains(&row) || !(1..=94).contains(&cell) {
        return None;
    }
    let k = (usize::from(row - 1) * 94 + usize::from(cell - 1)) * 2;
    let v = u16::from_be_bytes([table[k], table[k + 1]]);
    if v == 0 {
        None
    } else {
        char::from_u32(v.into())
    }
}

/// A JIS cell: plane (0 = JIS X 0208, 1 = JIS X 0212), row, cell.
type JisCode = (u8, u8, u8);

/// The JIS cell of a character; JIS X 0208 is preferred.
fn jis_code(c: char) -> Option<JisCode> {
    static REVERSE: OnceLock<Vec<(char, JisCode)>> = OnceLock::new();
    let reverse = REVERSE.get_or_init(|| {
        let mut v = Vec::with_capacity(6879 + 6067);
        for (plane, table) in [(0, JIS0208), (1, JIS0212)] {
            for row in 1..=94 {
                for cell in 1..=94 {
                    if let Some(ch) = jis(table, row, cell) {
                        v.push((ch, (plane, row, cell)));
                    }
                }
            }
        }
        // Stable: for a character in both sets, JIS X 0208 comes first.
        v.sort_by_key(|&(ch, (plane, _, _))| (ch, plane));
        v.dedup_by_key(|&mut (ch, _)| ch);
        v
    });
    reverse
        .binary_search_by_key(&c, |&(ch, _)| ch)
        .ok()
        .map(|k| reverse[k].1)
}

/// The registered two-byte cells of GB2312, EUC-KR / KS_C_5601-1987 and
/// Big5 by character, built from the accepted cells only: where the
/// Windows page encodes a character as an extension duplicate (Big5
/// A2A4-A2A7 box drawings, which 950 writes as F9F9, F9E9-F9EB), the
/// original cell is used; of two original cells (Big5 A461/C94A,
/// DCD1/DDFC), the first.
fn cells(kind: Kind, page: u32) -> &'static [(char, [u8; 2])] {
    static GB2312: OnceLock<Vec<(char, [u8; 2])>> = OnceLock::new();
    static KS_X_1001: OnceLock<Vec<(char, [u8; 2])>> = OnceLock::new();
    static BIG5: OnceLock<Vec<(char, [u8; 2])>> = OnceLock::new();
    let cache = match kind {
        Kind::Gb2312 => &GB2312,
        Kind::Big5 => &BIG5,
        _ => &KS_X_1001,
    };
    cache.get_or_init(|| {
        let mut v = Vec::new();
        for lead in 0xA1..=0xFE_u8 {
            for trail in 0x40..=0xFE_u8 {
                if let Seq::Char(c, 2) = classify(kind, page, &[lead, trail]) {
                    v.push((c, [lead, trail]));
                }
            }
        }
        v.sort_by_key(|&(c, _)| c); // stable: the first cell first
        v.dedup_by_key(|&mut (c, _)| c);
        v
    })
}

fn superset_char(page: u32, bytes: &[u8]) -> Option<char> {
    let s = utilify_codepages::decode(page, bytes, &Options::STRICT).ok()?;
    let mut chars = s.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

fn euc(b: u8) -> bool {
    matches!(b, 0xA1..=0xFE)
}

/// Big5-1984 (CNS 11643 site, "BIG-5 Code"): symbols A140-A3BF, frequently
/// used hanzi A440-C67E, less frequently used C940-F9D5.
fn big5_1984(lead: u8, trail: u8) -> bool {
    let trail_ok = matches!(trail, 0x40..=0x7E | 0xA1..=0xFE);
    let code = u16::from_be_bytes([lead, trail]);
    trail_ok && matches!(code, 0xA140..=0xA3BF | 0xA440..=0xC67E | 0xC940..=0xF9D5)
}

/// What starts a non-ASCII sequence of the registered charset.
enum Seq {
    /// A character of the given byte length.
    Char(char, usize),
    /// A rejected sequence of the given byte length.
    Bad(usize),
}

/// The rejected length for a lead byte that could start a character but
/// whose trail byte does not complete one.
fn bad_after_lead(trail: Option<u8>) -> Seq {
    Seq::Bad(if trail.is_some_and(|t| t >= 0x80) {
        2
    } else {
        1
    })
}

/// Classifies the sequence at the start of `b` (`b[0] >= 0x80`).
fn classify(kind: Kind, page: u32, b: &[u8]) -> Seq {
    let lead = b[0];
    let trail = b.get(1).copied();
    match kind {
        Kind::Gb2312 | Kind::EucKr => {
            if !euc(lead) {
                return Seq::Bad(1);
            }
            let check = if kind == Kind::Gb2312 { 20936 } else { 20949 };
            match trail {
                Some(t) if euc(t) && superset_char(check, &[lead, t]).is_some() => {
                    match superset_char(page, &[lead, t]) {
                        Some(c) => Seq::Char(c, 2),
                        None => Seq::Bad(2),
                    }
                }
                _ => bad_after_lead(trail),
            }
        }
        Kind::Big5 => {
            if !matches!(lead, 0xA1..=0xF9) {
                return Seq::Bad(1);
            }
            match trail {
                Some(t) if big5_1984(lead, t) => match superset_char(page, &[lead, t]) {
                    Some(c) => Seq::Char(c, 2),
                    None => Seq::Bad(2),
                },
                _ => bad_after_lead(trail),
            }
        }
        Kind::ShiftJis => match lead {
            0xA1..=0xDF => Seq::Char(
                char::from_u32(0xFF61 + u32::from(lead - 0xA1)).unwrap_or('\u{FFFD}'),
                1,
            ),
            0x81..=0x9F | 0xE0..=0xEF => {
                let Some(t) = trail.filter(|t| matches!(t, 0x40..=0x7E | 0x80..=0xFC)) else {
                    return bad_after_lead(trail);
                };
                // JIS X 0208:1997 Annex 1: two rows per lead byte.
                let mut row = (if lead <= 0x9F {
                    lead - 0x81
                } else {
                    lead - 0xC1
                }) * 2
                    + 1;
                let cell = match t {
                    0x9F.. => {
                        row += 1;
                        t - 0x9E
                    }
                    0x80.. => t - 0x40,
                    _ => t - 0x3F,
                };
                match jis(JIS0208, row, cell) {
                    Some(c) => Seq::Char(c, 2),
                    None => bad_after_lead(trail),
                }
            }
            _ => Seq::Bad(1),
        },
        Kind::EucJp => match lead {
            0x8E => match trail {
                Some(t @ 0xA1..=0xDF) => Seq::Char(
                    char::from_u32(0xFF61 + u32::from(t - 0xA1)).unwrap_or('\u{FFFD}'),
                    2,
                ),
                _ => bad_after_lead(trail),
            },
            0x8F => match (trail, b.get(2).copied()) {
                (Some(t1), Some(t2)) if euc(t1) && euc(t2) => {
                    match jis(JIS0212, t1 - 0xA0, t2 - 0xA0) {
                        Some(c) => Seq::Char(c, 3),
                        None => Seq::Bad(3),
                    }
                }
                _ => bad_after_lead(trail),
            },
            0xA1..=0xFE => match trail {
                Some(t) if euc(t) => match jis(JIS0208, lead - 0xA0, t - 0xA0) {
                    Some(c) => Seq::Char(c, 2),
                    None => Seq::Bad(2),
                },
                _ => bad_after_lead(trail),
            },
            _ => Seq::Bad(1),
        },
        _ => Seq::Bad(1),
    }
}

fn reject(
    out: &mut String,
    on_error: OnError,
    page: u32,
    position: usize,
    length: usize,
) -> Result<(), Error> {
    match on_error {
        OnError::Fail => Err(Error::Undecodable {
            code_page: page as u16,
            position,
            length,
        }),
        OnError::ReplaceWith(c) => {
            out.push(c);
            Ok(())
        }
        _ => {
            out.push('\u{FFFD}');
            Ok(())
        }
    }
}

/// Decodes the registered charset strictly (`on_error` chooses what
/// happens to rejected sequences).
pub(crate) fn decode(
    kind: Kind,
    page: u32,
    bytes: &[u8],
    on_error: OnError,
) -> Result<String, Error> {
    if kind == Kind::Iso2022Jp {
        return decode_iso_2022_jp(page, bytes, on_error);
    }
    let mut out = String::with_capacity((bytes.len()).min(16 * 1024));
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest[0] < 0x80 {
            out.push(match (kind, rest[0]) {
                // Shift_JIS's single bytes are JIS X 0201 Roman (IANA
                // registration; unicode.org SHIFTJIS.TXT).
                (Kind::ShiftJis, 0x5C) => '\u{A5}',
                (Kind::ShiftJis, 0x7E) => '\u{203E}',
                (_, b) => char::from(b),
            });
            i += 1;
            continue;
        }
        match classify(kind, page, rest) {
            Seq::Char(c, n) => {
                out.push(c);
                i += n;
            }
            Seq::Bad(n) => {
                reject(&mut out, on_error, page, i, n)?;
                i += n;
            }
        }
    }
    Ok(out)
}

/// ISO-2022-JP (RFC 1468) designations of G0.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Jp {
    Ascii,
    Roman,
    Jis,
}

/// RFC 1468, "Formal Syntax": a line is `*single-byte-char *segment
/// single-byte-seq *single-byte-char`, where `segment = single-byte-seq
/// 1*single-byte-char / double-byte-seq 1*( one-of-94 one-of-94 )`,
/// `single-byte-seq = ESC "(" ( "B" / "J" )`, `double-byte-seq = ESC "$"
/// ( "@" / "B" )`, and `single-byte-char` is any 7-bit byte but ESC, SO
/// and SI. So every escape sequence must be followed by at least one
/// character, except a final `single-byte-seq` (the switch back at the
/// end); redundant designations are allowed. The line rules (CR and LF
/// only in single-byte segments) follow from `one-of-94` (0x21-0x7E). A
/// text without escape sequences is ASCII (the text "starts in ASCII");
/// the end must be ASCII (checked by `Charset::ends_in_ascii`, RFC 2047
/// §3).
fn decode_iso_2022_jp(page: u32, bytes: &[u8], on_error: OnError) -> Result<String, Error> {
    let mut out = String::with_capacity((bytes.len()).min(16 * 1024));
    let mut state = Jp::Ascii;
    // The escape sequence whose segment has no character yet.
    let mut empty_segment: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b != 0x1B {
            empty_segment = None;
        }
        if b == 0x1B {
            let next = match bytes.get(i + 1..i + 3) {
                Some(b"(B") => Some(Jp::Ascii),
                Some(b"(J") => Some(Jp::Roman),
                Some(b"$@" | b"$B") => Some(Jp::Jis),
                _ => None,
            };
            match next {
                Some(s) => {
                    if let Some(p) = empty_segment {
                        // An escape sequence directly after another: an
                        // empty segment.
                        reject(&mut out, on_error, page, p, 3)?;
                    }
                    empty_segment = Some(i);
                    state = s;
                    i += 3;
                }
                None => {
                    empty_segment = None;
                    reject(&mut out, on_error, page, i, 1)?;
                    i += 1;
                }
            }
            continue;
        }
        if b >= 0x80 || b == 0x0E || b == 0x0F {
            reject(&mut out, on_error, page, i, 1)?;
            i += 1;
            continue;
        }
        match state {
            Jp::Ascii => out.push(char::from(b)),
            Jp::Roman => out.push(match b {
                0x5C => '\u{A5}',
                0x7E => '\u{203E}',
                _ => char::from(b),
            }),
            Jp::Jis => {
                let t = bytes.get(i + 1).copied();
                let c = t
                    .filter(|t| matches!(t, 0x21..=0x7E))
                    .and_then(|t| jis(JIS0208, b.wrapping_sub(0x20), t - 0x20));
                match c {
                    Some(c) if matches!(b, 0x21..=0x7E) => {
                        out.push(c);
                        i += 2;
                    }
                    _ => {
                        let n = if matches!(b, 0x21..=0x7E)
                            && t.is_some_and(|t| matches!(t, 0x21..=0x7E))
                        {
                            2
                        } else {
                            1
                        };
                        reject(&mut out, on_error, page, i, n)?;
                        i += n;
                    }
                }
                continue;
            }
        }
        i += 1;
    }
    // A final double-byte-seq without characters (a final single-byte-seq
    // may be empty).
    if let (Some(p), Jp::Jis) = (empty_segment, state) {
        reject(&mut out, on_error, page, p, 3)?;
    }
    Ok(out)
}

/// Encodes in the registered charset (strictly).
pub(crate) fn encode(kind: Kind, page: u32, text: &str) -> Result<Vec<u8>, Error> {
    if kind == Kind::Iso2022Jp {
        return encode_iso_2022_jp(page, text);
    }
    let mut out = Vec::with_capacity((text.len()).min(16 * 1024));
    for (position, character) in text.char_indices() {
        match (kind, character) {
            // JIS X 0201 Roman: "\\" is JIS X 0208 1-32 (0x815F), "~" has no
            // mapping (unicode.org SHIFTJIS.TXT).
            (Kind::ShiftJis, '\\' | '~') => {}
            (Kind::ShiftJis, '\u{A5}') => {
                out.push(0x5C);
                continue;
            }
            (Kind::ShiftJis, '\u{203E}') => {
                out.push(0x7E);
                continue;
            }
            (_, c) if c.is_ascii() => {
                out.push(c as u8);
                continue;
            }
            _ => {}
        }
        let unencodable = Error::Unencodable {
            code_page: page as u16,
            character,
            position,
        };
        let c = u32::from(character);
        match kind {
            Kind::ShiftJis | Kind::EucJp => {
                if (0xFF61..=0xFF9F).contains(&c) {
                    let b = (c - 0xFF61) as u8 + 0xA1;
                    if kind == Kind::EucJp {
                        out.push(0x8E);
                    }
                    out.push(b);
                    continue;
                }
                match (kind, jis_code(character)) {
                    (Kind::ShiftJis, Some((0, row, cell))) => {
                        let lead = row.div_ceil(2) + if row <= 62 { 0x80 } else { 0xC0 };
                        let trail = if row % 2 == 1 {
                            cell + if cell <= 63 { 0x3F } else { 0x40 }
                        } else {
                            cell + 0x9E
                        };
                        out.extend_from_slice(&[lead, trail]);
                    }
                    (Kind::EucJp, Some((plane, row, cell))) => {
                        if plane == 1 {
                            out.push(0x8F);
                        }
                        out.extend_from_slice(&[row + 0xA0, cell + 0xA0]);
                    }
                    _ => return Err(unencodable),
                }
            }
            _ => match cells(kind, page).binary_search_by_key(&character, |&(c, _)| c) {
                Ok(k) => out.extend_from_slice(&cells(kind, page)[k].1),
                Err(_) => return Err(unencodable),
            },
        }
    }
    Ok(out)
}

fn encode_iso_2022_jp(page: u32, text: &str) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity((text.len()).min(16 * 1024));
    let mut state = Jp::Ascii;
    let mut switch = |out: &mut Vec<u8>, to: Jp| {
        if state != to {
            out.extend_from_slice(match to {
                Jp::Ascii => b"\x1B(B",
                Jp::Roman => b"\x1B(J",
                Jp::Jis => b"\x1B$B",
            });
            state = to;
        }
    };
    for (position, character) in text.char_indices() {
        match character {
            // The shift functions cannot appear as text.
            '\u{1B}' | '\u{0E}' | '\u{0F}' => {}
            c if c.is_ascii() => {
                switch(&mut out, Jp::Ascii);
                out.push(c as u8);
                continue;
            }
            '\u{A5}' | '\u{203E}' => {
                switch(&mut out, Jp::Roman);
                out.push(if character == '\u{A5}' { 0x5C } else { 0x7E });
                continue;
            }
            c => {
                if let Some((0, row, cell)) = jis_code(c) {
                    switch(&mut out, Jp::Jis);
                    out.extend_from_slice(&[row + 0x20, cell + 0x20]);
                    continue;
                }
            }
        }
        return Err(Error::Unencodable {
            code_page: page as u16,
            character,
            position,
        });
    }
    switch(&mut out, Jp::Ascii);
    Ok(out)
}

/// UCS-2, big-endian: code units outside the surrogate range.
pub(crate) fn decode_ucs2(bytes: &[u8], on_error: OnError) -> Result<String, Error> {
    let mut out = String::with_capacity((bytes.len() / 2).min(16 * 1024));
    for (k, unit) in bytes.chunks(2).enumerate() {
        let c = match unit {
            [hi, lo] => char::from_u32(u32::from(u16::from_be_bytes([*hi, *lo]))),
            _ => None,
        };
        match c {
            Some(c) => out.push(c),
            None => reject(&mut out, on_error, 1201, 2 * k, unit.len())?,
        }
    }
    Ok(out)
}

/// UCS-2, big-endian: the Basic Multilingual Plane only.
pub(crate) fn encode_ucs2(text: &str) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity((text.len() * 2).min(16 * 1024));
    for (position, character) in text.char_indices() {
        let unit = u16::try_from(u32::from(character)).map_err(|_| Error::Unencodable {
            code_page: 1201,
            character,
            position,
        })?;
        out.extend_from_slice(&unit.to_be_bytes());
    }
    Ok(out)
}
