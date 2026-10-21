//! Bitcoin Core's public Base58 conformance vectors
//! (`src/test/data/base58_encode_decode.json`, Bitcoin Core v28.0, MIT;
//! fetched by `tools/base58/fetch-bitcoin-core-vectors.sh`, license in
//! `tests/fixtures/bitcoin-core-LICENSE.txt`).

#![cfg(feature = "std")]

mod common;

use common::{decode_all, encode_all, hex};
use utilify_base58::Alphabet;

#[test]
fn bitcoin_core_encode_decode_vectors() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/bitcoin-core-base58_encode_decode.json"
    ))
    .expect("fixture");
    // The file is an array of `["hex", "base58"]` pairs; neither field
    // contains quotes or escapes, so the quoted strings pair up in order.
    let strings: Vec<&str> = text.split('"').skip(1).step_by(2).collect();
    assert_eq!(strings.len() % 2, 0, "pairs");
    assert!(strings.len() / 2 >= 14);
    for pair in strings.chunks(2) {
        let (bytes, b58) = (hex(pair[0]), pair[1]);
        assert_eq!(
            encode_all(&Alphabet::BITCOIN, &bytes),
            b58,
            "encode {}",
            pair[0]
        );
        assert_eq!(
            decode_all(&Alphabet::BITCOIN, b58.as_bytes()),
            Ok(bytes),
            "decode {b58}"
        );
    }
}
