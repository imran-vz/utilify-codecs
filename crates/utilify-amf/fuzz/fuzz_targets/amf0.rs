//! AMF 0 decoder: no panics; whatever decodes re-encodes to bytes that
//! decode to the same value (and the same bytes again); JSON conversion of
//! decoded values is bounded.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_amf::{DecodeOptions, amf0, json};

fuzz_target!(|data: &[u8]| {
    let limits = json::ToJsonOptions::DEFAULT
        .max_values(100_000)
        .max_string_bytes(1 << 20);
    for opts in [
        DecodeOptions::STRICT,
        DecodeOptions::FLEX.lossy_utf8(true).max_depth(64),
    ] {
        if let Ok((v, _)) = amf0::decode_prefix(data, &opts) {
            let bytes = amf0::encode(&v).expect("decoded values encode");
            let back = amf0::decode_with(&bytes, &opts).expect("re-encoded values decode");
            // NaN != NaN, so compare encodings.
            assert_eq!(amf0::encode(&back).expect("encode"), bytes);
            let _ = json::amf0_to_json_with(&v, &limits);
        }
    }
});
