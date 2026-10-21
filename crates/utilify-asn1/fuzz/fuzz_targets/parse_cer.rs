#![no_main]
//! CER: never panics; anything accepted by CER is valid BER and
//! re-encodes exactly.
use libfuzzer_sys::fuzz_target;
use utilify_asn1::{DecodeOptions, parse};

fuzz_target!(|data: &[u8]| {
    let opts = DecodeOptions::cer().allow_unvalidated_strings(true);
    if let Ok(e) = parse(data, &opts) {
        assert_eq!(e.to_vec(), data, "CER re-encoding differs");
        assert!(
            parse(data, &DecodeOptions::ber()).is_ok(),
            "CER accepted, BER rejected"
        );
    }
});
