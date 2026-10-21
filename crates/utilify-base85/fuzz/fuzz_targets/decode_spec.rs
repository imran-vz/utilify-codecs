#![no_main]
//! Spec decoders never panic; re-encoding what they accept decodes back.

use libfuzzer_sys::fuzz_target;
use utilify_base85::Options;

fuzz_target!(|data: &[u8]| {
    for opts in [
        Options::ASCII85,
        Options::ASCII85_BARE,
        Options::ADOBE,
        Options::BTOA,
        Options::Z85,
        Options::Z85_PADDED,
        Options::RFC1924,
    ] {
        for opts in [
            opts,
            opts.skip_invalid(true),
            opts.ignore_whitespace(false).line_width(0),
        ] {
            if let Ok(bytes) = opts.decode(data) {
                let s = opts.encode(&bytes).expect("encode accepted data");
                assert_eq!(opts.decode(s.as_bytes()).as_deref(), Ok(bytes.as_slice()));
            }
        }
    }
});
