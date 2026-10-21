//! decode → encode → decode is the identity, and deterministic encoding is
//! accepted by the deterministic decoder and idempotent.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_cbor::{Conformance, DecodeOptions, EncodeOptions};

fuzz_target!(|data: &[u8]| {
    let lenient = DecodeOptions::LENIENT;
    let Ok(v) = lenient.decode(data) else { return };
    let lossless = EncodeOptions::PREFERRED.preferred_bignums(false);
    let bytes = lossless.encode(&v);
    let back = lenient.decode(&bytes).expect("own encoding decodes");
    assert_eq!(back, v);
    assert_eq!(v.clone(), v);
    // to_definite changes length encodings only.
    let definite = lossless.clone().definite_lengths(true);
    assert_eq!(definite.encode(&v.to_definite()), definite.encode(&v));
    // Preferred input comes back unchanged from the default encoder.
    if DecodeOptions::LENIENT
        .require(Conformance::Preferred)
        .decode(data)
        .is_ok()
    {
        assert_eq!(EncodeOptions::PREFERRED.encode(&v), data);
    }
    let det = EncodeOptions::DETERMINISTIC.encode(&v);
    let d = lenient
        .require(Conformance::CoreDeterministic)
        .decode(&det)
        .expect("deterministic decodes");
    assert_eq!(EncodeOptions::DETERMINISTIC.encode(&d), det);
    // Strict decoding agrees with lenient decoding where it succeeds.
    // and its deterministic encoding is strictly valid too: rewriting
    // bignums never merges keys the strict decoder accepted as distinct.
    if let Ok(s) = DecodeOptions::STRICT.decode(data) {
        assert_eq!(s, v);
        DecodeOptions::DETERMINISTIC
            .decode(&det)
            .expect("deterministic encoding of a valid item is valid");
        assert!(EncodeOptions::DETERMINISTIC.encode_checked(&s).is_ok());
    }
});
