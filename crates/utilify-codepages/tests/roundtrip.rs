//! Exhaustive per-page round trips of the strict tables: every BMP
//! character a page can encode decodes back to itself, and every byte /
//! byte pair the page decodes re-encodes to the same bytes unless it is a
//! decode-only alias of another code.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
// Needs every code page (the default features).
#![cfg(all(
    feature = "windows",
    feature = "oem",
    feature = "iso8859",
    feature = "ebcdic",
    feature = "mac",
    feature = "cjk",
    feature = "iscii",
    feature = "misc"
))]

use utilify_codepages::{CodePage, Family, Options};

const S: Options = Options::STRICT;

/// ISCII encodes the precomposed nukta letters (U+0958..U+095F and their
/// counterparts) as consonant + nukta, which decodes to the decomposed form.
/// The ISO-2022-JP encoder (WHATWG §12.2.2) writes U+2212 as U+FF0D and, on
/// 50220, halfwidth katakana as fullwidth.
/// The gb18030 encoder's side table (WHATWG §10.2.2) is one-way by design.
fn canonically_equal(page: u16, c: char, decoded: &str) -> bool {
    if page == 54936 {
        return ('\u{E78D}'..='\u{E864}').contains(&c);
    }
    if (50220..=50222).contains(&page) {
        return c == '\u{2212}' || (page == 50220 && ('\u{FF61}'..='\u{FF9F}').contains(&c));
    }
    if !(57002..=57011).contains(&page) {
        return false;
    }
    let mut it = decoded.chars();
    let (Some(_), Some(nukta), None) = (it.next(), it.next(), it.next()) else {
        return false;
    };
    (u32::from(nukta) & 0x7F) == 0x3C && (u32::from(c) & 0x7F) >= 0x58
}

#[test]
fn every_encodable_bmp_character_round_trips() {
    let mut total = 0usize;
    for cp in CodePage::all() {
        let mut n = 0;
        for u in 0..=0xFFFFu32 {
            let Some(c) = char::from_u32(u) else { continue };
            let s = c.to_string();
            let Ok(bytes) = cp.encode(&s, &S) else {
                continue;
            };
            let back = cp
                .decode(&bytes, &S)
                .unwrap_or_else(|e| panic!("{cp}: {c:?} -> {bytes:02x?} -> {e}"));
            assert!(
                back == s || canonically_equal(cp.number(), c, &back),
                "{cp}: {c:?} -> {bytes:02x?} -> {back:?}"
            );
            n += 1;
        }
        let min = match cp.family() {
            Family::Unicode if cp.number() == 20127 => 128,
            Family::Unicode => 63_000,
            Family::Cjk => 7_000,
            _ => 90,
        };
        assert!(n >= min, "{cp}: only {n} encodable characters");
        total += n;
    }
    eprintln!("{total} characters round-tripped");
}

#[test]
fn every_decodable_code_reencodes() {
    for cp in CodePage::all() {
        if cp.family() == Family::Unicode
            || (50220..=52936).contains(&cp.number())
            || cp.number() == 54936
        {
            continue; // stateful / algorithmic: covered by the character round trip
        }
        let mut aliases = 0;
        let mut check = |bytes: &[u8]| {
            let Ok(s) = cp.decode(bytes, &S) else { return };
            if s.chars().count() != 1 {
                return;
            }
            let again = cp.encode(&s, &S).unwrap();
            if again != bytes {
                // a decode-only alias: the preferred code decodes the same
                assert_eq!(cp.decode(&again, &S).unwrap(), s, "{cp}: {bytes:02x?}");
                aliases += 1;
            }
        };
        for a in 0..=255u8 {
            check(&[a]);
            if cp.decode(&[a], &S).is_err() {
                for b in 0..=255u8 {
                    check(&[a, b]);
                }
            }
        }
        assert!(aliases < 6000, "{cp}: {aliases} aliases");
    }
}

#[test]
fn ascii_is_preserved_by_ascii_based_pages() {
    let text: String = (0x20u8..0x7F).map(char::from).collect();
    for cp in CodePage::all() {
        let n = cp.number();
        let ebcdic = cp.family() == Family::Ebcdic;
        // ISO 646 national variants (895 is ISO 646-JP), T.61 / ISO 6937,
        // Johab, and CP864's Arabic percent sign at 0x25; 21027 is
        // EBCDIC-based.
        let seven_bit_variant = [
            895, 1010, 20105, 20106, 20107, 20108, 20261, 20269, 1361, 864, 21027,
        ]
        .contains(&n);
        if ebcdic
            || seven_bit_variant
            || matches!(
                n,
                1200 | 1201 | 12000 | 12001 | 65000 | 52936 | 50220..=50227
            )
        {
            continue;
        }
        assert_eq!(cp.encode(&text, &S).unwrap(), text.as_bytes(), "{cp}");
    }
}
