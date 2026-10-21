//! AMF packets: no panics; decoded packets re-encode to bytes that decode
//! to the same encoding.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_amf::{DecodeOptions, packet};

fuzz_target!(|data: &[u8]| {
    let opts = DecodeOptions::FLEX
        .max_depth(64)
        .check_packet_lengths(false);
    if let Ok(p) = packet::decode_with(data, &opts) {
        let bytes = packet::encode(&p).expect("decoded packets encode");
        let back =
            packet::decode_with(&bytes, &DecodeOptions::FLEX).expect("re-encoded packets decode");
        assert_eq!(packet::encode(&back).expect("encode"), bytes);
    }
});
