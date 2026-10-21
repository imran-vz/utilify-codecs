#![no_main]
//! decode(encode(x)) == x for every preset.

use libfuzzer_sys::fuzz_target;
use utilify_base85::{Delimiters, Options};

fuzz_target!(|data: &[u8]| {
    for opts in [
        Options::ASCII85,
        Options::ASCII85_BARE,
        Options::ADOBE,
        Options::BTOA,
        Options::Z85_PADDED,
        Options::RFC1924,
    ] {
        let s = opts.encode(data).expect("encode");
        assert_eq!(opts.decode(s.as_bytes()).as_deref(), Ok(data));
    }
    if data.len() % 4 == 0 {
        let s = Options::Z85.encode(data).expect("encode");
        assert_eq!(Options::Z85.decode(s.as_bytes()).as_deref(), Ok(data));
    }
    // Delimiters with a non-default alphabet, without shorthands.
    let opts = Options::Z85_PADDED.delimiters(Delimiters::Required);
    let s = opts.encode(data).expect("encode");
    assert_eq!(opts.decode(s.as_bytes()).as_deref(), Ok(data));
});
