//! Differential test against the base92 author's Python package, run
//! black-box by `tools/reference/utilify-base92/gen.py` (seeded). Every
//! fixture entry is a valid encoding: ours must be identical, and strict
//! decoding must invert it.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_base92::{decode, encode};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn matches_reference_implementation() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/oracle.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() > 800);
    for case in cases {
        let data = unhex(case["hex"].as_str().unwrap());
        let text = case["base92"].as_str().unwrap();
        assert_eq!(encode(&data), text, "encode {:02x?}", data);
        assert_eq!(decode(text).unwrap(), data, "decode {text}");
    }
}
