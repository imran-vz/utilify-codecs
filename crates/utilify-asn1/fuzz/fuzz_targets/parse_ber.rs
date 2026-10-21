#![no_main]
//! BER: never panics; re-encoding an accepted tree is accepted again and
//! is a fixed point.
use libfuzzer_sys::fuzz_target;
use utilify_asn1::{DecodeOptions, DumpOptions, dump, parse};

fuzz_target!(|data: &[u8]| {
    for opts in [
        DecodeOptions::ber(),
        DecodeOptions::ber().detect_encapsulated(true).max_depth(20),
    ] {
        if let Ok(e) = parse(data, &opts) {
            assert_eq!(e.encoded_len(), data.len());
            let once = e.to_vec();
            let again = parse(&once, &opts).expect("re-encoded BER must parse");
            assert_eq!(again.to_vec(), once, "re-encoding is not a fixed point");
            let _ = dump(&e, &DumpOptions::default().max_bytes(None));
        }
    }
});
