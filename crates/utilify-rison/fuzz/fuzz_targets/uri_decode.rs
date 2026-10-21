//! Percent-decoding arbitrary text: no panics, error offsets inside the
//! input, and encode(decode(x)) decodes back to decode(x).
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_rison::{uri_decode, uri_encode};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    match uri_decode(text) {
        Ok(plain) => {
            assert!(plain.len() <= text.len());
            let again = uri_encode(&plain);
            assert_eq!(uri_decode(&again).expect("re-decode"), plain);
        }
        Err(e) => {
            let p = e.offset().expect("offset");
            assert!(p < text.len() && text.as_bytes()[p] == b'%', "{e:?}");
        }
    }
    assert_eq!(uri_decode(&uri_encode(text)).expect("round trip"), text);
});
