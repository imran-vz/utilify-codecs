#![no_main]
//! The lenient walker: never panics, ranges stay inside the input, and it
//! accepts everything the validating BER reader accepts.
use libfuzzer_sys::fuzz_target;
use utilify_asn1::{DecodeOptions, RawWalker, parse_all};

fuzz_target!(|data: &[u8]| {
    let mut ok = true;
    for r in RawWalker::new(data).max_depth(20) {
        match r {
            Ok(e) => {
                assert!(e.end() <= data.len());
                assert_eq!(e.offset + e.header_len, e.contents.start);
                if let Some(inner) = e.encapsulated() {
                    for i in inner {
                        let i = i.expect("encapsulated walk was pre-checked");
                        assert!(i.offset >= e.contents.start && i.end() <= e.contents.end);
                    }
                }
            }
            Err(_) => ok = false,
        }
    }
    if parse_all(data, &DecodeOptions::ber().max_depth(20)).is_ok() {
        assert!(ok, "the walker rejected input the BER reader accepts");
    }
});
