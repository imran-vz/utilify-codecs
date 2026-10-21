#![no_main]
//! The serde helpers never panic, agree with `decode` on arbitrary JSON
//! strings, and round-trip arbitrary bytes.

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Doc {
    #[serde(with = "utilify_base92::serde")]
    data: Vec<u8>,
    #[serde(with = "utilify_base92::serde::option", default)]
    opt: Option<Vec<u8>>,
}

fuzz_target!(|data: &[u8]| {
    // Arbitrary text as a JSON string value.
    let text = String::from_utf8_lossy(data);
    let json = serde_json::json!({ "data": text, "opt": text }).to_string();
    match serde_json::from_str::<Doc>(&json) {
        Ok(doc) => {
            let want = utilify_base92::decode(text.as_bytes()).unwrap();
            assert_eq!(doc.data, want);
            assert_eq!(doc.opt.as_deref(), Some(want.as_slice()));
        }
        Err(_) => assert!(utilify_base92::decode(text.as_bytes()).is_err()),
    }
    // Arbitrary JSON never panics.
    let _ = serde_json::from_slice::<Doc>(data);
    // Bytes round-trip.
    let doc = Doc {
        data: data.to_vec(),
        opt: (data.len() % 2 == 0).then(|| data.to_vec()),
    };
    let s = serde_json::to_string(&doc).unwrap();
    assert_eq!(serde_json::from_str::<Doc>(&s).unwrap(), doc);
});
