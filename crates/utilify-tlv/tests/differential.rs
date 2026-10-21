//! Differential test against OpenSSL's BER parser (`openssl asn1parse`),
//! run black-box over a generated corpus by `tools/reference/tlv/gen.mjs`.
//! Every object's offset, depth, header length, length, form, class and
//! number must match.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::{hex, parse_ber};
use utilify_tlv::ber::{BerOptions, Class};

#[test]
fn openssl_asn1parse_corpus() {
    let text = include_str!("fixtures/openssl_asn1parse.json");
    let fixture: serde_json::Value = serde_json::from_str(text).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 300);
    // The corpus uses EMV-style multi-byte forms of small tag numbers and
    // non-minimal long lengths, both valid BER.
    let opts = BerOptions::STRICT
        .require_minimal_tag(false)
        .allow_ff_tags(true);
    let mut objects = 0;
    for case in cases {
        let input = hex(case["input"].as_str().unwrap());
        let tree = parse_ber(&input, &opts).unwrap();
        let got: Vec<serde_json::Value> = tree
            .iter()
            .map(|n| {
                let class = match n.tag().class() {
                    Class::Universal => 0,
                    Class::Application => 1,
                    Class::ContextSpecific => 2,
                    Class::Private => 3,
                };
                serde_json::json!([
                    n.offset(),
                    n.depth(),
                    n.header_len(),
                    n.length(),
                    n.is_constructed(),
                    class,
                    n.tag().number()
                ])
            })
            .collect();
        assert_eq!(
            &got,
            case["objects"].as_array().unwrap(),
            "{}",
            case["input"]
        );
        objects += got.len();
        // Minimal re-encoding stays valid under the strictest length rule.
        let again = tree.reencode();
        assert!(utilify_tlv::ber::validate(&again, &opts.require_minimal_length(true)).is_ok());
    }
    assert!(objects > 1000, "{objects}");
}
