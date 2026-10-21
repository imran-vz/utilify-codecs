//! Every two-byte code a double-byte page decodes lies in the code
//! structure the page's encoding scheme publishes (lead and trail byte
//! ranges), so no decoder accepts a byte pair the scheme does not have.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
#![cfg(feature = "cjk")]

use utilify_codepages::{CodePage, Options};

type Ranges = &'static [(u8, u8)];

const EUC: Ranges = &[(0xA1, 0xFE)];
const SHIFT_JIS: Ranges = &[(0x40, 0x7E), (0x80, 0xFC)];
const GBK: Ranges = &[(0x40, 0x7E), (0x80, 0xFE)];
const UHC: Ranges = &[(0x41, 0x5A), (0x61, 0x7A), (0x81, 0xFE)];
const BIG5: Ranges = &[(0x40, 0x7E), (0xA1, 0xFE)];
/// KS C 5601-1992 Annex 3: hangul trail bytes 0x41-0x7E, 0x81-0xFE; symbol
/// and hanja trail bytes 0x31-0x7E, 0x91-0xFE.
const JOHAB: Ranges = &[(0x31, 0x7E), (0x81, 0xFE)];

/// (page, lead byte ranges, trail byte ranges).
const PAGES: &[(u32, Ranges, Ranges)] = &[
    // Shift_JIS (JIS X 0208:1997 Annex 1) and its Windows/Mac forms.
    (932, &[(0x81, 0x9F), (0xE0, 0xFC)], SHIFT_JIS),
    (10001, &[(0x81, 0x9F), (0xE0, 0xFC)], SHIFT_JIS),
    // EUC (ISO/IEC 2022 8-bit form): G1 pairs 0xA1-0xFE, and for EUC-JP
    // SS2 (0x8E) before a JIS X 0201 katakana byte.
    (51932, &[(0x8E, 0x8E), (0xA1, 0xFE)], EUC),
    (51949, &[(0xA1, 0xFE)], EUC),
    (20936, &[(0xA1, 0xFE)], EUC),
    (20949, &[(0xA1, 0xFE)], EUC),
    (10003, &[(0xA1, 0xFE)], EUC),
    (10008, &[(0xA1, 0xFE)], EUC),
    // GBK / GB18030 two-byte codes; Windows' 51936 table is GBK-shaped.
    (936, &[(0x81, 0xFE)], GBK),
    (54936, &[(0x81, 0xFE)], GBK),
    (51936, &[(0x81, 0xFE)], GBK),
    (949, &[(0x81, 0xFE)], UHC),
    (950, &[(0x81, 0xFE)], BIG5),
    (10002, &[(0x81, 0xFE)], BIG5),
    (1361, &[(0x84, 0xF9)], JOHAB),
];

fn within(b: u8, ranges: Ranges) -> bool {
    ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&b))
}

#[test]
fn two_byte_codes_follow_the_code_structure() {
    for &(n, leads, trails) in PAGES {
        let cp = CodePage::new(n).unwrap();
        let mut pairs = 0;
        for a in 0x80..=0xFFu8 {
            if cp.decode(&[a], &Options::STRICT).is_ok() {
                continue;
            }
            for b in 0..=0xFFu8 {
                let pair = [a, b];
                let Ok(s) = cp.decode(&pair, &Options::STRICT) else {
                    continue;
                };
                if s.chars().count() != 1 {
                    continue;
                }
                pairs += 1;
                assert!(within(a, leads), "{n}: lead {a:02X} (pair {a:02X} {b:02X})");
                if n == 51932 && a == 0x8E {
                    assert!((0xA1..=0xDF).contains(&b), "51932: 8E {b:02X}");
                } else {
                    assert!(
                        within(b, trails),
                        "{n}: trail {b:02X} (pair {a:02X} {b:02X})"
                    );
                }
            }
        }
        assert!(pairs > 0, "{n}: no pairs");
    }
}

/// Windows' 51932 converter also reverse-maps pairs with Shift_JIS-range
/// trail bytes (`D4 53` -> U+5563); EUC-JP has no such codes.
#[test]
fn euc_jp_rejects_shift_jis_range_trail_bytes() {
    let cp = CodePage::new(51932).unwrap();
    assert!(cp.decode(b"\xD4\x53", &Options::STRICT).is_err());
    assert!(cp.decode(b"\xD4\x9F", &Options::STRICT).is_err());
    assert!(cp.decode(b"\xD4\xA2", &Options::STRICT).is_ok());
    // SS2 is followed by JIS X 0201 katakana only (0xA1-0xDF).
    assert!(cp.decode(b"\x8E\xFD", &Options::STRICT).is_err());
    assert_eq!(
        cp.decode(b"\x8E\xB1", &Options::STRICT).unwrap(),
        "\u{FF71}"
    );
    // JIS X 0212 (three bytes after 0x8F) follows the same rule.
    assert!(cp.decode(b"\x8F\xB0\x41", &Options::STRICT).is_err());
}
