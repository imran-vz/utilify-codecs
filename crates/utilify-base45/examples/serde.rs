//! Base45 fields with serde: `#[serde(with = "utilify_base45::serde")]`.

use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Certificate {
    issuer: String,
    #[serde(with = "utilify_base45::serde")]
    payload: Vec<u8>,
    #[serde(with = "utilify_base45::serde::option", default)]
    signature: Option<[u8; 4]>,
}

fn main() -> Result<(), serde_json::Error> {
    let cert = Certificate {
        issuer: "example".into(),
        payload: b"Hello!!".to_vec(),
        signature: Some([1, 2, 3, 4]),
    };
    let json = serde_json::to_string_pretty(&cert)?;
    println!("{json}");
    let back: Certificate = serde_json::from_str(&json)?;
    assert_eq!(back, cert);

    // Invalid Base45 is a deserialization error with the position.
    let bad = r#"{"issuer":"x","payload":"GGW"}"#;
    if let Err(e) = serde_json::from_str::<Certificate>(bad) {
        println!("{e}");
    }
    Ok(())
}
