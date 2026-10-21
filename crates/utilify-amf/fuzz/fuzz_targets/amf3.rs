//! AMF 3 decoder: no panics; decoded values round-trip through the encoder
//! (with and without reference tables); JSON conversion is bounded.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_amf::{DecodeOptions, EncodeOptions, amf3, json};

fuzz_target!(|data: &[u8]| {
    let limits = json::ToJsonOptions::DEFAULT
        .max_values(100_000)
        .max_string_bytes(1 << 20);
    for opts in [
        DecodeOptions::STRICT,
        DecodeOptions::FLEX.lossy_utf8(true).max_depth(64),
    ] {
        if let Ok((v, _)) = amf3::decode_prefix(data, &opts) {
            for enc in [
                EncodeOptions::DEFAULT,
                EncodeOptions::DEFAULT
                    .string_references(false)
                    .traits_references(false),
            ] {
                let bytes = amf3::encode_with(&v, &enc).expect("decoded values encode");
                let back = amf3::decode_with(&bytes, &opts).expect("re-encoded values decode");
                assert_eq!(amf3::encode_with(&back, &enc).expect("encode"), bytes);
            }
            let _ = json::amf3_to_json_with(&v, &limits);
        }
    }
});
