#![no_main]
//! Strict decoding never panics, accepts only canonical encodings, and
//! reports positions inside the input (the end, for a bad length).

use libfuzzer_sys::fuzz_target;
use utilify_base92::{decode, encode};

fuzz_target!(|data: &[u8]| {
    match decode(data) {
        Ok(bytes) => {
            if data.is_empty() {
                assert!(bytes.is_empty());
            } else {
                assert_eq!(encode(&bytes).as_bytes(), data);
            }
        }
        Err(e) => assert!(e.position() as usize <= data.len()),
    }
});
