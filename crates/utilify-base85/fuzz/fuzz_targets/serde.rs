#![no_main]
//! The serde helpers through serde_json: arbitrary JSON strings never panic
//! and agree with `Options::decode`; values round-trip.

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Doc {
    #[serde(with = "utilify_base85::serde::ascii85")]
    a: Vec<u8>,
    #[serde(with = "utilify_base85::serde::z85_padded::option")]
    b: Option<Vec<u8>>,
}

fuzz_target!(|input: &[u8]| {
    let text = String::from_utf8_lossy(input);
    let json = serde_json::to_string(&serde_json::json!({ "a": text, "b": text })).expect("json");
    let a = utilify_base85::Options::ASCII85.decode(text.as_bytes());
    let b = utilify_base85::Options::Z85_PADDED.decode(text.as_bytes());
    match serde_json::from_str::<Doc>(&json) {
        Ok(doc) => {
            assert_eq!(Ok(&doc.a), a.as_ref());
            assert_eq!(doc.b.as_ref(), b.as_ref().ok());
        }
        Err(_) => assert!(a.is_err() || b.is_err()),
    }
    let doc = Doc {
        a: input.to_vec(),
        b: Some(input.to_vec()),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    assert_eq!(
        serde_json::from_str::<Doc>(&json).expect("deserialize"),
        doc
    );
});
