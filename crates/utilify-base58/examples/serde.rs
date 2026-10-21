//! Base58 fields in a serde struct, through JSON.
//!
//! `cargo run --example serde -p utilify-base58 --features serde`

use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Wallet {
    #[serde(with = "utilify_base58::serde")]
    public_key: [u8; 8],
    #[serde(with = "utilify_base58::serde::option")]
    memo: Option<Vec<u8>>,
}

fn main() -> Result<(), serde_json::Error> {
    let wallet = Wallet {
        public_key: [0, 1, 2, 3, 4, 5, 6, 7],
        memo: Some(b"coffee".to_vec()),
    };
    let json = serde_json::to_string_pretty(&wallet)?;
    println!("{json}");
    assert_eq!(serde_json::from_str::<Wallet>(&json)?, wallet);

    // Invalid Base58 is a positioned error.
    let bad = r#"{"public_key":"1Ldp0","memo":null}"#;
    println!(
        "{}",
        serde_json::from_str::<Wallet>(bad).expect_err("invalid")
    );
    Ok(())
}
