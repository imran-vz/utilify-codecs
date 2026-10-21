//! JSON conversion never panics; JSON text that parses converts both ways.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_msgpack::{
    DecodeOptions, FromJsonOptions, ToJsonOptions, from_json, json_to_msgpack, msgpack_to_json,
    to_json,
};

fuzz_target!(|data: &[u8]| {
    // As MessagePack.
    if let Ok(v) = DecodeOptions::new().allow_invalid_utf8(true).decode(data) {
        let _ = to_json(&v, &ToJsonOptions::STRICT);
        // Stringified keys included; a small key budget keeps iterations fast
        // (it is what bounds the exponential key text).
        let j = to_json(&v, &ToJsonOptions::LENIENT.max_key_text(1 << 16));
        if let Ok(j) = j {
            let _ = from_json(&j, &FromJsonOptions::new().replace_lone_surrogates(true));
        }
    }
    // As JSON text.
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(bytes) = json_to_msgpack(text) {
            let back = msgpack_to_json(&bytes).expect("strict JSON converts back");
            assert_eq!(
                utilify_js_json::parse(&back).ok(),
                utilify_js_json::parse(text).ok()
            );
        }
    }
});
