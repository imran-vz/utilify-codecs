//! Diagnostic notation: parsing never panics; printing a decoded item
//! parses back to an item with the same encoding (NaN payloads aside).
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_cbor::{DecodeOptions, diag, encode};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(v) = diag::parse(text) {
            let again = diag::parse(&v.to_string()).expect("printed notation parses");
            if !v.to_string().contains("NaN") {
                assert_eq!(encode(&again), encode(&v));
            }
        }
        let _ = diag::parse_sequence(text, &diag::ParseOptions::new());
    }
    if let Ok(v) = DecodeOptions::LENIENT.decode(data) {
        let text = v.to_string();
        let back = diag::parse(&text).expect("printed notation parses");
        if !text.contains("NaN") {
            assert_eq!(encode(&back), encode(&v), "{text}");
        }
    }
});
