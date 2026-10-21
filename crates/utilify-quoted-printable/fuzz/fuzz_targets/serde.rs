//! serde helpers on arbitrary JSON strings: no panics, and whatever
//! deserialises re-serialises and deserialises to the same bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Strict(#[serde(with = "utilify_quoted_printable::serde")] Vec<u8>);

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Lenient(#[serde(with = "utilify_quoted_printable::serde::lenient")] Vec<u8>);

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Q(#[serde(with = "utilify_quoted_printable::serde::q")] Vec<u8>);

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let json = serde_json::to_string(&*text).expect("strings serialise");
    if let Ok(value) = serde_json::from_str::<Strict>(&json) {
        let again = serde_json::to_string(&Lenient(value.0.clone())).expect("serialise");
        let back: Lenient = serde_json::from_str(&again).expect("own output decodes");
        // Byte helpers encode in binary mode: exact round trip.
        assert_eq!(back.0, value.0);
        let again = serde_json::to_string(&value).expect("serialise");
        assert_eq!(
            serde_json::from_str::<Strict>(&again).expect("decodes"),
            value
        );
    }
    if let Err(e) = serde_json::from_str::<Lenient>(&json) {
        // Lenient decoding fails only on the white-space resource limit.
        assert!(
            e.to_string().contains("alternates between SPACE and TAB"),
            "{e}"
        );
    }
    if let Ok(q) = serde_json::from_str::<Q>(&json) {
        let again = serde_json::to_string(&q).expect("serialise");
        assert_eq!(
            serde_json::from_str::<Q>(&again).expect("own output decodes"),
            q
        );
    }
    // Raw bytes as input too.
    let bytes = Q(data.to_vec());
    let again = serde_json::to_string(&bytes).expect("serialise");
    assert_eq!(serde_json::from_str::<Q>(&again).expect("decodes"), bytes);
});
