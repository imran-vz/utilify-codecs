//! Base-85 byte fields in a JSON document with `#[serde(with = "…")]`.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Curve {
    /// A CurveZMQ public key: 32 bytes as 40 Z85 characters.
    #[serde(with = "utilify_base85::serde::z85")]
    public_key: [u8; 32],
    /// An optional payload as Adobe Ascii85.
    #[serde(with = "utilify_base85::serde::adobe::option", default)]
    payload: Option<Vec<u8>>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let doc = Curve {
        public_key: [7; 32],
        payload: Some(b"Hello World!".to_vec()),
    };
    let json = serde_json::to_string_pretty(&doc)?;
    println!("{json}");
    let back: Curve = serde_json::from_str(&json)?;
    assert_eq!(back, doc);
    // Decoding errors name the offset in the string.
    let bad = r#"{"public_key":"not z85!"}"#;
    if let Err(e) = serde_json::from_str::<Curve>(bad) {
        println!("{e}");
    }
    Ok(())
}
