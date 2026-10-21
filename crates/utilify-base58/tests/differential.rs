//! Differential fixtures from bs58 / bs58check / base-x (npm, MIT), run as
//! black boxes by `tools/reference/base58/generate.mjs` over seeded valid
//! inputs. No differences are expected: every case is valid input, where the
//! draft fully determines the output.
#![cfg(feature = "std")]

mod common;

use common::{decode_all, encode_all, hex};
use serde::Deserialize;
use utilify_base58::Alphabet;

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct Case {
    hex: String,
    bitcoin: String,
    ripple: String,
    flickr: String,
    check: String,
}

fn fixture() -> Fixture {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/differential.json"
    ))
    .expect("fixture");
    serde_json::from_str(&text).expect("valid fixture")
}

#[test]
fn agrees_with_reference_implementations() {
    let fixture = fixture();
    assert!(fixture.cases.len() >= 400);
    for case in &fixture.cases {
        let bytes = hex(&case.hex);
        for (alphabet, text) in [
            (&Alphabet::BITCOIN, &case.bitcoin),
            (&Alphabet::RIPPLE, &case.ripple),
            (&Alphabet::FLICKR, &case.flickr),
        ] {
            assert_eq!(&encode_all(alphabet, &bytes), text, "encode {}", case.hex);
            assert_eq!(
                decode_all(alphabet, text.as_bytes()).as_ref(),
                Ok(&bytes),
                "decode {text}"
            );
        }
    }
}

#[cfg(feature = "check")]
#[test]
fn base58check_agrees_with_reference() {
    for case in fixture().cases {
        let bytes = hex(&case.hex);
        assert_eq!(
            utilify_base58::encode_check(&bytes),
            case.check,
            "{}",
            case.hex
        );
        assert_eq!(utilify_base58::decode_check(&case.check), Ok(bytes.clone()));
        let mut buf = vec![0u8; Alphabet::BITCOIN.max_encoded_check_len(bytes.len())];
        let n = Alphabet::BITCOIN
            .encode_check_to_slice(&bytes, &mut buf)
            .expect("fits");
        assert_eq!(&buf[..n], case.check.as_bytes());
        let mut out = vec![0u8; case.check.len()];
        let m = Alphabet::BITCOIN
            .decode_check_to_slice(&case.check, &mut out)
            .expect("valid");
        assert_eq!(&out[..m], &bytes[..]);
    }
}
