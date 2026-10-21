//! Every parser entry point, in both presets, on arbitrary input: no panics,
//! and JSON.parse-mode syntax errors always carry a V8 message.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_js_json::{Error, ParseOptions};

fn check(r: Result<utilify_js_json::Value, Error>, js: bool) {
    match r {
        Ok(v) => {
            let _ = v.to_string();
        }
        Err(e) => {
            let _ = e.to_string();
            if js {
                if let Error::Syntax { .. } = e {
                    assert!(e.js_message().is_some());
                }
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let small = ParseOptions::STRICT.max_depth(64);
    check(small.parse_bytes(data), false);
    check(
        ParseOptions::STRICT.allow_bom(true).parse_bytes(data),
        false,
    );
    check(ParseOptions::JSON_PARSE.parse_bytes(data), true);
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    check(
        ParseOptions::STRICT
            .reject_lone_surrogate_escapes(true)
            .parse_utf16(&units),
        false,
    );
    check(ParseOptions::JSON_PARSE.parse_utf16(&units), true);
});
