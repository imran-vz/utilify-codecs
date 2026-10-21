//! Deserialising arbitrary JSON through the serde helpers never panics,
//! and whatever deserialises serialises back to an equal value.
#![no_main]

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    #[serde(with = "utilify_base62::serde", default)]
    data: Vec<u8>,
    #[serde(with = "utilify_base62::serde::option", default)]
    maybe: Option<[u8; 2]>,
    #[serde(with = "utilify_base62::serde::u64", default)]
    id: u64,
    #[serde(with = "utilify_base62::serde::u128", default)]
    big: u128,
}

fuzz_target!(|data: &[u8]| {
    if let Ok(record) = serde_json::from_slice::<Record>(data) {
        let json = serde_json::to_vec(&record).expect("serialises");
        let back: Record = serde_json::from_slice(&json).expect("round trip");
        assert_eq!(back, record);
    }
    // A bare string through the byte helper.
    let mut de = serde_json::Deserializer::from_slice(data);
    let _ = utilify_base62::serde::deserialize::<_, Vec<u8>>(&mut de);
});
