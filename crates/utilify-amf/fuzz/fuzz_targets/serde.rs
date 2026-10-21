//! serde deserialisers: no panics on any input; whatever deserialises
//! also decodes; the serde view of a value re-serialises to a fixed point.
#![no_main]

use libfuzzer_sys::fuzz_target;
use serde::de::IgnoredAny;
use utilify_amf::{DecodeOptions, amf0, amf3};

fuzz_target!(|data: &[u8]| {
    let opts = DecodeOptions::FLEX
        .lossy_utf8(true)
        .serde_max_depth(32)
        .max_expanded_values(100_000)
        .max_expanded_bytes(1 << 20);
    if amf3::from_slice_with::<IgnoredAny>(data, &opts).is_ok() {
        assert!(amf3::decode_with(data, &opts).is_ok());
    }
    if amf0::from_slice_with::<IgnoredAny>(data, &opts).is_ok() {
        assert!(amf0::decode_with(data, &opts).is_ok());
    }
    let _ = amf3::from_slice_with::<serde_json::Value>(data, &opts);
    if let Ok(v) = amf3::from_slice_with::<amf3::Value>(data, &opts) {
        if let Ok(bytes) = amf3::to_vec(&v) {
            let w: amf3::Value =
                amf3::from_slice_with(&bytes, &opts).expect("re-serialised values deserialise");
            assert_eq!(amf3::to_vec(&w).expect("serialise"), bytes);
        }
    }
    if let Ok(v) = amf0::from_slice_with::<amf0::Value>(data, &opts) {
        if let Ok(bytes) = amf0::to_vec(&v) {
            let w: amf0::Value =
                amf0::from_slice_with(&bytes, &opts).expect("re-serialised values deserialise");
            assert_eq!(amf0::to_vec(&w).expect("serialise"), bytes);
        }
    }
});
