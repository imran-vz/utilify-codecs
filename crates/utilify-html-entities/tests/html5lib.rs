//! html5lib-tests tokenizer cases for character references
//! (tests/fixtures/html5lib, MIT licence, commit in SOURCE): namedEntities,
//! numericEntities and entities. Checks the decoded text and the parse error
//! codes, in order.
//!
//! Each case also runs through `StreamDecoder`, split at every byte offset
//! (`push_bytes`) and at every character (`push`).
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::Json;
use utilify_html_entities::{
    Context, DecodeOptions, Error, StreamDecoder, decode_report, decode_with,
};

/// Codes this crate reports; html5lib also lists tokenizer errors unrelated
/// to character references.
const CHARREF_CODES: &[&str] = &[
    "absence-of-digits-in-numeric-character-reference",
    "character-reference-outside-unicode-range",
    "control-character-reference",
    "missing-semicolon-after-character-reference",
    "noncharacter-character-reference",
    "null-character-reference",
    "surrogate-character-reference",
    "unknown-named-character-reference",
];

/// Returns (context, text to decode, expected decoded text).
fn case(t: &Json) -> (Context, String, String) {
    let input = t.get("input").unwrap().str();
    let output = t.get("output").unwrap().arr();
    if let Some(rest) = input.strip_prefix("<h a=") {
        // A start tag with one attribute: decode the attribute value.
        let rest = rest.strip_suffix('>').unwrap();
        let value = match rest.as_bytes()[0] {
            b'"' | b'\'' => &rest[1..rest.len() - 1],
            _ => rest,
        };
        let tok = output[0].arr();
        assert_eq!(tok[0].str(), "StartTag");
        let expected = tok[2].get("a").unwrap().str();
        return (Context::Attribute, value.to_string(), expected.to_string());
    }
    let mut expected = String::new();
    for tok in output {
        let tok = tok.arr();
        assert_eq!(tok[0].str(), "Character");
        expected.push_str(tok[1].str());
    }
    (Context::Text, input.to_string(), expected)
}

fn run(file: &str, min: usize) {
    let f = common::load(file);
    let tests = f.get("tests").unwrap().arr();
    assert!(tests.len() >= min);
    let mut failures = Vec::new();
    for t in tests {
        let desc = t.get("description").unwrap().str();
        let (context, input, expected) = case(t);
        let codes: Vec<&str> = t
            .get("errors")
            .map(|e| {
                e.arr()
                    .iter()
                    .map(|e| e.get("code").unwrap().str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|c| CHARREF_CODES.contains(c))
            .collect();
        let (got, errors) = decode_report(&input, context);
        let got_codes: Vec<&str> = errors.iter().map(|e| e.kind().code()).collect();
        if got != expected || got_codes != codes {
            failures.push(format!(
                "{desc}: {input:?}: expected {expected:?} {codes:?}, got {got:?} {got_codes:?}"
            ));
        }
        // Strict mode fails exactly when there are errors, on the first one.
        let strict = decode_with(&input, &DecodeOptions::STRICT.context(context));
        match (strict, errors.first()) {
            (Ok(s), None) => assert_eq!(s, expected, "{desc}"),
            (Err(e), Some(first)) => assert_eq!(e, Error::from(*first), "{desc}"),
            (r, first) => failures.push(format!("{desc}: strict {r:?} vs first error {first:?}")),
        }
        // The stream decoder, split everywhere.
        let whole = (got.clone().into_owned(), errors.clone());
        for at in 0..=input.len() {
            let (a, b) = input.as_bytes().split_at(at);
            let mut d = StreamDecoder::new(DecodeOptions::RECOVER.context(context));
            let mut out = String::new();
            let mut errs = Vec::new();
            d.push_bytes_reporting(a, &mut out, &mut |e| errs.push(e))
                .unwrap();
            d.push_bytes_reporting(b, &mut out, &mut |e| errs.push(e))
                .unwrap();
            d.finish_reporting(&mut out, &mut |e| errs.push(e)).unwrap();
            if (out.clone(), errs) != whole {
                failures.push(format!("{desc}: stream split at {at}: {out:?}"));
            }
        }
        for chunk in [1, 2, 5] {
            let r = common::stream_report_str(&input, context, chunk).unwrap();
            if r != whole {
                failures.push(format!("{desc}: str stream, chunk {chunk}: {r:?}"));
            }
        }
        // Strict streaming fails on the same first error.
        let mut d = StreamDecoder::new(DecodeOptions::STRICT.context(context));
        let mut out = String::new();
        let r = input
            .as_bytes()
            .iter()
            .try_for_each(|b| d.push_bytes(std::slice::from_ref(b), &mut out))
            .and_then(|()| d.finish(&mut out));
        match (r, errors.first()) {
            (Ok(()), None) => {}
            (Err(e), Some(first)) if e == Error::from(*first) => {}
            (r, first) => failures.push(format!("{desc}: strict stream {r:?} vs {first:?}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} failed:\n{}",
        failures.len(),
        tests.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn named_entities() {
    run("html5lib/namedEntities.test", 4210);
}

#[test]
fn numeric_entities() {
    run("html5lib/numericEntities.test", 336);
}

#[test]
fn entities() {
    run("html5lib/entities.test", 80);
}
