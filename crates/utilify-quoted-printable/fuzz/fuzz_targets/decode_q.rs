//! RFC 2047 "Q" decoding on arbitrary bytes, and the "Q" round trip.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_quoted_printable::{Strictness, decode_q, encode_q};

fuzz_target!(|data: &[u8]| {
    let lenient = decode_q(data, Strictness::Lenient).expect("lenient never fails");
    if let Ok(strict) = decode_q(data, Strictness::Strict) {
        assert_eq!(strict, lenient);
    }
    let encoded = encode_q(data);
    assert_eq!(
        decode_q(encoded.as_bytes(), Strictness::Strict)
            .ok()
            .as_deref(),
        Some(data)
    );
    // RFC 2047 §4.2 rule 1 only recommends uppercase: lowercase escapes
    // decode the same in strict mode.
    let mut lowered = encoded.into_bytes();
    let mut i = 0;
    while i < lowered.len() {
        if lowered[i] == b'=' {
            lowered[i + 1].make_ascii_lowercase();
            lowered[i + 2].make_ascii_lowercase();
            i += 3;
        } else {
            i += 1;
        }
    }
    assert_eq!(
        decode_q(&lowered, Strictness::Strict).ok().as_deref(),
        Some(data)
    );
});
