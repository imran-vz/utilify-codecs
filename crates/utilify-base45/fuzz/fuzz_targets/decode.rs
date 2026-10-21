//! Strict RFC 9285 decoding: no panic; accepted input re-encodes to itself.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(bytes) = utilify_base45::decode(data) {
        assert_eq!(utilify_base45::encode(&bytes).as_bytes(), data);
    }
});
