//! Differential test against the Python `cobs` package (COBS and COBS/R),
//! run black-box by `tools/reference/cobs/generate.py` over a deterministic
//! corpus of valid inputs (`tests/fixtures/python_cobs.json`).

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_cobs::{Options, decode_with, encode_with};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// `(raw, cobs, cobsr)` triples. The fixture has one `"key": "hex"` pair per
/// line, so no JSON library is needed.
fn cases() -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let text = include_str!("fixtures/python_cobs.json");
    let field = |line: &str, key: &str| -> Option<Vec<u8>> {
        let rest = line.trim().strip_prefix(&format!("\"{key}\": \""))?;
        Some(unhex(rest.trim_end_matches(',').trim_end_matches('"')))
    };
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if let Some(raw) = field(line, "raw") {
            let cobs = field(lines.next().unwrap(), "cobs").unwrap();
            let cobsr = field(lines.next().unwrap(), "cobsr").unwrap();
            out.push((raw, cobs, cobsr));
        }
    }
    out
}

#[test]
fn matches_python_cobs() {
    let cases = cases();
    assert!(cases.len() > 500, "{}", cases.len());
    for (raw, cobs, cobsr) in &cases {
        // The reference applies the §III.B optimization (no trailing 0x01
        // after a final 0xFF block), as `Options::STANDARD` does.
        assert_eq!(&encode_with(raw, &Options::STANDARD), cobs, "{raw:02x?}");
        assert_eq!(&decode_with(cobs, &Options::STANDARD).unwrap(), raw);
        assert_eq!(&encode_with(raw, &Options::COBS_R), cobsr, "{raw:02x?}");
        assert_eq!(&decode_with(cobsr, &Options::COBS_R).unwrap(), raw);
    }
}
