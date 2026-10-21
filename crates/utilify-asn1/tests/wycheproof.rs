//! Conformance: Project Wycheproof ECDSA signature vectors (Apache-2.0,
//! fetched by tools/asn1/fetch-wycheproof.sh). Each signature is meant
//! to be a DER `Ecdsa-Sig-Value ::= SEQUENCE { r INTEGER, s INTEGER }`
//! (RFC 3279 2.2.3). Wycheproof flags BER-only encodings
//! (`BerEncodedSignature`) and malformed ones (`InvalidEncoding`,
//! `MissingZero`); a strict DER decoder plus the shape check below must
//! accept exactly the cases whose encoding is correct.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::decode_hex;
use utilify_asn1::{DecodeOptions as Options, Element, Value, parse};

/// SEQUENCE of exactly two non-negative INTEGERs.
fn is_sig_shape(e: &Element) -> bool {
    e.tag == utilify_asn1::Tag::universal(16, true)
        && e.children().len() == 2
        && e.children()
            .iter()
            .all(|c| matches!(c.value(), Some(Value::Integer(i)) if !i.is_negative()))
}

#[test]
fn ecdsa_signature_encodings() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wycheproof/ecdsa_signatures.json"
    ))
    .unwrap();
    let doc = common::parse(&text);
    let cases = doc.get("cases").unwrap().arr();
    assert!(cases.len() > 1500);
    let (mut der_ok, mut ber_only, mut rejected) = (0, 0, 0);
    let mut failures = Vec::new();
    for c in cases {
        let sig = decode_hex(c.get("sig").unwrap().str()).unwrap();
        let flags: Vec<&str> = c
            .get("flags")
            .unwrap()
            .arr()
            .iter()
            .map(|f| f.str())
            .collect();
        let comment = c.get("comment").unwrap().str();
        let der = parse(common::lk(&sig), &Options::der())
            .ok()
            .filter(is_sig_shape);
        let ber = parse(common::lk(&sig), &Options::ber())
            .ok()
            .filter(is_sig_shape);
        let encoding_bad = flags
            .iter()
            .any(|f| matches!(*f, "InvalidEncoding" | "MissingZero"));
        let ber_flag = flags.contains(&"BerEncodedSignature");
        let valid = c.get("result").unwrap().str() == "valid";
        let ok = if ber_flag {
            ber_only += 1;
            der.is_none() && ber.is_some()
        } else if encoding_bad {
            rejected += 1;
            der.is_none()
        } else if valid {
            der_ok += 1;
            der.is_some()
        } else {
            // Invalid for arithmetic or structural reasons other than the
            // encoding rules: whatever decodes as DER re-encodes exactly.
            parse(common::lk(&sig), &Options::der()).map_or(true, |e| e.to_vec() == sig)
        };
        if !ok {
            failures.push(format!(
                "{} #{} {flags:?} {comment}",
                c.get("file").unwrap().str(),
                c.get("tcId").unwrap().num()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        der_ok > 500 && ber_only >= 20 && rejected > 300,
        "{der_ok} {ber_only} {rejected}"
    );
    eprintln!(
        "{der_ok} valid DER, {ber_only} BER-only, {rejected} malformed: all classified correctly"
    );
}
