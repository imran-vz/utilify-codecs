//! Byte fields as base92 strings in JSON.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Message {
    id: u32,
    #[serde(with = "utilify_base92::serde")]
    payload: Vec<u8>,
    #[serde(with = "utilify_base92::serde::option", default)]
    signature: Option<[u8; 4]>,
}

fn main() -> Result<(), serde_json::Error> {
    let msg = Message {
        id: 7,
        payload: b"hello world".to_vec(),
        signature: Some([0xde, 0xad, 0xbe, 0xef]),
    };
    let json = serde_json::to_string_pretty(&msg)?;
    println!("{json}");
    let back: Message = serde_json::from_str(&json)?;
    assert_eq!(back, msg);
    Ok(())
}
