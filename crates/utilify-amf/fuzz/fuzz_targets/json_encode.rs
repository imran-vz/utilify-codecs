//! JSON to AMF: no panics on any text; whatever JSON parses and converts
//! encodes, and decodes back to the same JSON.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_amf::{JsonOptions, decode_to_json, encode_from_json};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(json) = utilify_js_json::parse(text) else {
        return;
    };
    for opts in [JsonOptions::AMF0, JsonOptions::AMF3] {
        if let Ok(bytes) = encode_from_json(&json, &opts) {
            let back = decode_to_json(&bytes, &opts).expect("encoded JSON decodes");
            assert_eq!(back.to_string(), json.to_string());
        }
    }
});
