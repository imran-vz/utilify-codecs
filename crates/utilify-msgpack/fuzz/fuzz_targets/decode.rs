//! The strict and lenient decoders never panic; a decoded value re-encodes,
//! with the encoder options matching the decoder's, to bytes that decode to
//! the same value.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_msgpack::{DecodeOptions, EncodeOptions, decode, encode};

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = decode(data) {
        let bytes = encode(&v).expect("decoded values encode");
        assert_eq!(decode(&bytes).as_ref(), Ok(&v));
    }
    let lenient = DecodeOptions::new()
        .allow_invalid_utf8(true)
        .timestamps(false)
        .max_depth(64);
    if let Ok((v, used)) = lenient.decode_prefix(data) {
        assert!(used <= data.len());
        // The encoder with the matching options accepts what it decoded.
        let raw = EncodeOptions::new()
            .allow_invalid_utf8(true)
            .timestamps(false);
        let bytes = raw.encode(&v).expect("decoded values encode");
        assert_eq!(lenient.decode(&bytes).as_ref(), Ok(&v));
    }
});
