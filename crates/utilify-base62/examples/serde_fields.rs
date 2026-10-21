//! Struct fields stored as base-62 strings with `#[serde(with = "…")]`.
//!
//! `cargo run -p utilify-base62 --example serde_fields --features serde`

use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Session {
    #[serde(with = "utilify_base62::serde::u64")]
    user: u64,
    #[serde(with = "utilify_base62::serde")]
    token: Vec<u8>,
    #[serde(with = "utilify_base62::serde::option", default)]
    parent: Option<[u8; 4]>,
}

fn main() -> Result<(), serde_json::Error> {
    let session = Session {
        user: 1_000_000,
        token: b"\0secret".to_vec(),
        parent: Some(*b"abcd"),
    };
    let json = serde_json::to_string(&session)?;
    println!("{json}");
    assert_eq!(serde_json::from_str::<Session>(&json)?, session);

    // Malformed fields are reported by the format, with the position.
    let bad = r#"{"user":"4C9!","token":"","parent":null}"#;
    if let Err(e) = serde_json::from_str::<Session>(bad) {
        println!("{e}");
    }
    Ok(())
}
