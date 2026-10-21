#![no_main]
//! DER: never panics; anything accepted re-encodes to the same bytes.
use libfuzzer_sys::fuzz_target;
use utilify_asn1::{DecodeOptions, DumpOptions, dump, parse, parse_all};

fuzz_target!(|data: &[u8]| {
    for opts in [
        DecodeOptions::der(),
        DecodeOptions::der()
            .detect_encapsulated(true)
            .allow_unvalidated_strings(true),
    ] {
        if let Ok(e) = parse(data, &opts) {
            assert_eq!(e.to_vec(), data, "DER re-encoding differs");
            assert_eq!(e.encoded_len(), data.len());
            let _ = dump(&e, &DumpOptions::default());
            e.walk(|e, _| {
                let _ = e.value();
            });
        }
        let _ = parse_all(data, &opts);
    }
});
