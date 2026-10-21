//! Differential test against parse5, a WHATWG-conformant HTML tokenizer used
//! black-box (fixtures from tools/reference/html-entities/generate.mjs; see
//! tests/fixtures/parse5/SOURCE). Decoded text and parse error codes, in
//! order, for text and attribute-value contexts, through the slice and
//! stream decoders.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use utilify_html_entities::{Context, decode_report};

const UNKNOWN: &str = "unknown-named-character-reference";

#[test]
fn parse5() {
    let f = common::load("parse5/differential.json");
    let cases = f.get("cases").unwrap().arr();
    assert!(cases.len() >= 4000);
    let mut failures = Vec::new();
    for case in cases {
        let input = case.get("input").unwrap().str();
        for (key, context) in [("text", Context::Text), ("attribute", Context::Attribute)] {
            let want = case.get(key).unwrap();
            let output = want.get("output").unwrap().str();
            let codes: Vec<&str> = want
                .get("errors")
                .unwrap()
                .arr()
                .iter()
                .map(|c| c.str())
                .collect();
            let (got, errors) = decode_report(input, context);
            let mut got_codes: Vec<&str> = errors.iter().map(|e| e.kind().code()).collect();
            if context == Context::Attribute {
                // Expected difference. 13.2.5.79 (ambiguous ampersand state)
                // reports unknown-named-character-reference for `;` whatever
                // the return state; parse5 8.0.1 does not report it inside
                // attribute values. Everything else must match.
                assert!(!codes.contains(&UNKNOWN), "{input:?}");
                got_codes.retain(|c| *c != UNKNOWN);
            }
            if got != output || got_codes != codes {
                failures.push(format!(
                    "{key} {input:?}: parse5 {output:?} {codes:?}, got {got:?} {got_codes:?}"
                ));
            }
            let stream = common::stream_report(input.as_bytes(), context, 2).unwrap();
            if stream.0 != got || stream.1 != errors {
                failures.push(format!("{key} {input:?}: stream differs: {stream:?}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures[..failures.len().min(20)].join("\n")
    );
}
