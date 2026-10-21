//! serde helpers: arbitrary JSON never panics; accepted values re-serialize
//! to the same strings.
#![no_main]
use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct Doc {
    #[serde(with = "utilify_base58::serde")]
    a: Vec<u8>,
    #[serde(with = "utilify_base58::serde")]
    b: [u8; 4],
    #[serde(with = "utilify_base58::serde::option", default)]
    c: Option<Vec<u8>>,
    #[serde(with = "utilify_base58::serde::check::option", default)]
    d: Option<Vec<u8>>,
}

fuzz_target!(|data: &[u8]| {
    if let Ok(doc) = serde_json::from_slice::<Doc>(data) {
        let json = serde_json::to_string(&doc).expect("serialize");
        let again: Doc = serde_json::from_str(&json).expect("round trip");
        assert_eq!(serde_json::to_string(&again).expect("serialize"), json);
    }
    // Arbitrary bytes as one field value.
    let text = String::from_utf8_lossy(data);
    let json = serde_json::json!({ "a": text, "b": "1111" }).to_string();
    if let Ok(doc) = serde_json::from_str::<Doc>(&json) {
        assert_eq!(utilify_base58::encode(&doc.a), text);
    }
});
