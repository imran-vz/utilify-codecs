//! Conformance of the code page tables with the published
//! mapping data they are generated from (tests/fixtures/conformance/, written
//! by tools/codepages/generate.mjs):
//!
//! * unicode.org/Public/MAPPINGS files (Microsoft, ISO 8859, Apple, misc):
//!   every listed mapping decodes as listed and encodes back, every
//!   UNDEFINED code is rejected;
//! * ICU icu-data `windows-*.ucm` / `ibm-*.ucm` files: a SHA-256 digest of
//!   every round-trip (|0) and decode-only (|3) entry, rebuilt here from the
//!   public API by decoding every one- and two-byte code;
//! * WHATWG indexes gb18030, gb18030-ranges and jis0208;
//! * Apple DEVANAGA.TXT / GUJARATI.TXT for ISCII.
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

mod support;

use std::collections::BTreeMap;

use support::{load, read_fixture, sha256};
use utilify_codepages::{CodePage, Options};

const UNICODE_ORG: &[(u32, &str)] = &[
    (37, "VENDORS/MICSFT/EBCDIC/CP037.TXT"),
    (500, "VENDORS/MICSFT/EBCDIC/CP500.TXT"),
    (875, "VENDORS/MICSFT/EBCDIC/CP875.TXT"),
    (1026, "VENDORS/MICSFT/EBCDIC/CP1026.TXT"),
    (437, "VENDORS/MICSFT/PC/CP437.TXT"),
    (737, "VENDORS/MICSFT/PC/CP737.TXT"),
    (775, "VENDORS/MICSFT/PC/CP775.TXT"),
    (850, "VENDORS/MICSFT/PC/CP850.TXT"),
    (852, "VENDORS/MICSFT/PC/CP852.TXT"),
    (855, "VENDORS/MICSFT/PC/CP855.TXT"),
    (857, "VENDORS/MICSFT/PC/CP857.TXT"),
    (860, "VENDORS/MICSFT/PC/CP860.TXT"),
    (861, "VENDORS/MICSFT/PC/CP861.TXT"),
    (862, "VENDORS/MICSFT/PC/CP862.TXT"),
    (863, "VENDORS/MICSFT/PC/CP863.TXT"),
    (864, "VENDORS/MICSFT/PC/CP864.TXT"),
    (865, "VENDORS/MICSFT/PC/CP865.TXT"),
    (866, "VENDORS/MICSFT/PC/CP866.TXT"),
    (869, "VENDORS/MICSFT/PC/CP869.TXT"),
    (874, "VENDORS/MICSFT/WINDOWS/CP874.TXT"),
    (1250, "VENDORS/MICSFT/WINDOWS/CP1250.TXT"),
    (1251, "VENDORS/MICSFT/WINDOWS/CP1251.TXT"),
    (1252, "VENDORS/MICSFT/WINDOWS/CP1252.TXT"),
    (1253, "VENDORS/MICSFT/WINDOWS/CP1253.TXT"),
    (1254, "VENDORS/MICSFT/WINDOWS/CP1254.TXT"),
    (1255, "VENDORS/MICSFT/WINDOWS/CP1255.TXT"),
    (1256, "VENDORS/MICSFT/WINDOWS/CP1256.TXT"),
    (1257, "VENDORS/MICSFT/WINDOWS/CP1257.TXT"),
    (1258, "VENDORS/MICSFT/WINDOWS/CP1258.TXT"),
    (932, "VENDORS/MICSFT/WINDOWS/CP932.TXT"),
    (936, "VENDORS/MICSFT/WINDOWS/CP936.TXT"),
    (949, "VENDORS/MICSFT/WINDOWS/CP949.TXT"),
    (950, "VENDORS/MICSFT/WINDOWS/CP950.TXT"),
    (28591, "ISO8859/8859-1.TXT"),
    (28592, "ISO8859/8859-2.TXT"),
    (28593, "ISO8859/8859-3.TXT"),
    (28594, "ISO8859/8859-4.TXT"),
    (28595, "ISO8859/8859-5.TXT"),
    (28596, "ISO8859/8859-6.TXT"),
    (28597, "ISO8859/8859-7.TXT"),
    (28598, "ISO8859/8859-8.TXT"),
    (38598, "ISO8859/8859-8.TXT"),
    (28599, "ISO8859/8859-9.TXT"),
    (28600, "ISO8859/8859-10.TXT"),
    (28601, "ISO8859/8859-11.TXT"),
    (28603, "ISO8859/8859-13.TXT"),
    (28604, "ISO8859/8859-14.TXT"),
    (28605, "ISO8859/8859-15.TXT"),
    (28606, "ISO8859/8859-16.TXT"),
    (10000, "VENDORS/APPLE/ROMAN.TXT"),
    (10006, "VENDORS/APPLE/GREEK.TXT"),
    (10007, "VENDORS/APPLE/CYRILLIC.TXT"),
    (10029, "VENDORS/APPLE/CENTEURO.TXT"),
    (10079, "VENDORS/APPLE/ICELAND.TXT"),
    (10081, "VENDORS/APPLE/TURKISH.TXT"),
    (10082, "VENDORS/APPLE/CROATIAN.TXT"),
    (10010, "VENDORS/APPLE/ROMANIAN.TXT"),
    (20866, "VENDORS/MISC/KOI8-R.TXT"),
    (21866, "VENDORS/MISC/KOI8-U.TXT"),
    (47451, "VENDORS/MISC/ATARIST.TXT"),
];

fn code_bytes(hex: &str) -> Vec<u8> {
    let h = hex.trim_start_matches("0x");
    let v = u32::from_str_radix(h, 16).unwrap();
    if h.len() > 2 {
        vec![(v >> 8) as u8, v as u8]
    } else {
        vec![v as u8]
    }
}

fn cp_char(hex: &str) -> char {
    char::from_u32(u32::from_str_radix(hex.trim_start_matches("0x"), 16).unwrap()).unwrap()
}

#[test]
fn unicode_org_mapping_files() {
    let o = Options::STRICT;
    let mut checked = 0;
    for &(number, path) in UNICODE_ORG {
        let cp = CodePage::new(number).unwrap();
        let text = read_fixture(&format!("conformance/unicode/{path}"));
        let mut by_char: BTreeMap<char, Vec<Vec<u8>>> = BTreeMap::new();
        for line in text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let mut cols = line.split('\t');
            let code = code_bytes(cols.next().unwrap());
            let value = cols.next().unwrap();
            if value.starts_with('#') {
                assert!(
                    cp.decode(&code, &o).is_err(),
                    "{number}: {code:02x?} is {value}"
                );
                continue;
            }
            let c = cp_char(value);
            assert_eq!(
                cp.decode(&code, &o).unwrap(),
                c.to_string(),
                "{number}: decode {code:02x?}"
            );
            by_char.entry(c).or_default().push(code);
            checked += 1;
        }
        for (c, codes) in by_char {
            let got = cp.encode(&c.to_string(), &o).unwrap().into_owned();
            assert!(
                codes.contains(&got),
                "{number}: encode {c:?} -> {got:02x?}, not in {codes:02x?}"
            );
        }
    }
    assert!(checked > 70_000, "{checked}");
}

/// Windows' preferred encodings of duplicated characters (ICU's dump of the
/// Windows converter, used for 932/936/949/950).
#[test]
fn duplicate_preferences_follow_windows() {
    let o = Options::STRICT;
    // CP932: JIS X 0208 row 2 over NEC row 13; IBM extensions over NEC-selected.
    assert_eq!(
        utilify_codepages::encode(932, "\u{2252}", &o).unwrap(),
        [0x81, 0xE0]
    );
    assert_eq!(
        utilify_codepages::encode(932, "\u{2170}", &o).unwrap(),
        [0xFA, 0x40]
    );
    assert_eq!(
        utilify_codepages::encode(932, "\u{2160}", &o).unwrap(),
        [0x87, 0x54]
    );
    assert_eq!(
        utilify_codepages::decode(932, &[0xED, 0x40], &o).unwrap(),
        "\u{7E8A}"
    );
    assert_eq!(
        utilify_codepages::encode(932, "\u{7E8A}", &o).unwrap(),
        [0xFA, 0x5C]
    );
    // CP875 maps several undefined positions to SUB; the real SUB is 0x3F.
    assert_eq!(
        utilify_codepages::encode(875, "\u{1A}", &o).unwrap(),
        [0x3F]
    );
}

/// Rebuilds the "<bytes> U+XXXX |f" lines of a page from the public API.
fn ucm_lines(cp: CodePage) -> Vec<String> {
    let o = Options::STRICT;
    let mut lines = Vec::new();
    let line = |bytes: &[u8], c: char, round: bool| {
        let b: String = bytes.iter().map(|x| format!("\\x{x:02X}")).collect();
        format!("{b} U+{:04X} |{}", u32::from(c), if round { 0 } else { 3 })
    };
    let one_char = |s: &str| {
        let mut it = s.chars();
        match (it.next(), it.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    };
    for a in 0..=255u8 {
        match cp.decode(&[a], &o) {
            Ok(s) => {
                let c = one_char(&s).unwrap();
                let round = cp.encode(&s, &o).ok().as_deref() == Some(&[a][..]);
                lines.push(line(&[a], c, round));
            }
            Err(_) => {
                for b in 0..=255u8 {
                    if let Ok(s) = cp.decode(&[a, b], &o) {
                        if let Some(c) = one_char(&s) {
                            let round = cp.encode(&s, &o).ok().as_deref() == Some(&[a, b][..]);
                            lines.push(line(&[a, b], c, round));
                        }
                    }
                }
            }
        }
    }
    lines.sort();
    lines
}

#[test]
fn icu_ucm_digests() {
    let f = load("conformance/ucm.json");
    let mut n = 0;
    for (number, page) in f.get("pages").obj() {
        if page.get("role").text() != "source" {
            continue;
        }
        let cp = CodePage::new(number.parse().unwrap()).unwrap();
        let lines = ucm_lines(cp);
        assert_eq!(
            lines.len(),
            page.get("entries").u32() as usize,
            "{number}: entry count"
        );
        let digest = sha256((lines.join("\n") + "\n").as_bytes());
        assert_eq!(
            digest,
            page.get("digest").text(),
            "{number} ({})",
            page.get("file").text()
        );
        n += 1;
    }
    assert!(n >= 65, "{n}");
}

fn index(path: &str) -> Vec<(u32, u32)> {
    read_fixture(path)
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let mut c = l.split('\t');
            let p = c.next().unwrap().parse().unwrap();
            let v = u32::from_str_radix(c.next().unwrap().trim_start_matches("0x"), 16).unwrap();
            (p, v)
        })
        .collect()
}

#[test]
fn whatwg_gb18030_index() {
    let o = Options::STRICT;
    let cp = CodePage::new(54936).unwrap();
    let idx = index("conformance/whatwg/index-gb18030.txt");
    assert_eq!(idx.len(), 23940);
    for &(pointer, v) in &idx {
        let lead = 0x81 + pointer / 190;
        let off = pointer % 190;
        let trail = off + if off < 0x3F { 0x40 } else { 0x41 };
        let bytes = [lead as u8, trail as u8];
        let c = char::from_u32(v).unwrap();
        assert_eq!(
            cp.decode(&bytes, &o).unwrap(),
            c.to_string(),
            "pointer {pointer}"
        );
    }
    // ranges: the first code point of every range round-trips through four bytes
    for (pointer, v) in index("conformance/whatwg/index-gb18030-ranges.txt") {
        let p = if v == 0x10000 { 189000 } else { pointer };
        let bytes = [
            (0x81 + p / 12600) as u8,
            (0x30 + p / 1260 % 10) as u8,
            (0x81 + p / 10 % 126) as u8,
            (0x30 + p % 10) as u8,
        ];
        let c = char::from_u32(v).unwrap();
        assert_eq!(
            cp.decode(&bytes, &o).unwrap(),
            c.to_string(),
            "range {pointer}"
        );
        if (0xE5E5..=0xE5E5).contains(&v) {
            continue;
        }
        let s = c.to_string();
        let enc = cp.encode(&s, &o).unwrap();
        assert_eq!(cp.decode(&enc, &o).unwrap(), s);
    }
}

#[test]
fn whatwg_jis0208_index_through_iso_2022_jp() {
    let o = Options::STRICT;
    let cp = CodePage::new(50220).unwrap();
    let mut n = 0;
    for (pointer, v) in index("conformance/whatwg/index-jis0208.txt") {
        if pointer >= 94 * 94 {
            continue;
        }
        let bytes = [
            0x1B,
            b'$',
            b'B',
            (0x21 + pointer / 94) as u8,
            (0x21 + pointer % 94) as u8,
            0x1B,
            b'(',
            b'B',
        ];
        let c = char::from_u32(v).unwrap();
        assert_eq!(
            cp.decode(&bytes, &o).unwrap(),
            c.to_string(),
            "pointer {pointer}"
        );
        n += 1;
    }
    assert!(n > 7000);
}

#[test]
fn apple_iscii_tables() {
    let o = Options::STRICT;
    for (number, path) in [
        (57002, "VENDORS/APPLE/DEVANAGA.TXT"),
        (57010, "VENDORS/APPLE/GUJARATI.TXT"),
    ] {
        let cp = CodePage::new(number).unwrap();
        let text = read_fixture(&format!("conformance/unicode/{path}"));
        let mut n = 0;
        for line in text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let mut cols = line.split('\t');
            let code: Vec<u8> = cols
                .next()
                .unwrap()
                .split('+')
                .flat_map(code_bytes)
                .collect();
            let value: String = cols.next().unwrap().split('+').map(cp_char).collect();
            // ISCII proper is 0xA1-0xFA; Apple's 0x80-0x91 additions are not ISCII.
            if code[0] < 0xA1
                || value
                    .chars()
                    .any(|c| ('\u{F860}'..='\u{F8FF}').contains(&c))
            {
                continue;
            }
            assert_eq!(
                cp.decode(&code, &o).unwrap(),
                value,
                "{number}: {code:02x?}"
            );
            assert_eq!(
                cp.encode(&value, &o).unwrap(),
                code,
                "{number}: encode {value:?}"
            );
            n += 1;
        }
        assert!(n > 80, "{number}: {n}");
    }
}
