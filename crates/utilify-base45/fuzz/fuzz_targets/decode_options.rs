//! Decoding with every non-alphabet policy and a fuzzer-chosen alphabet.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_base45::{Alphabet, NonAlphabet, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let mut opts = Options::rfc9285();
    let mut input = rest;
    if flags & 1 != 0 {
        // Alphabet: the first line of the input, if it is a valid one.
        if let Some(nl) = rest.iter().position(|&b| b == b'\n') {
            if let Ok(symbols) = std::str::from_utf8(&rest[..nl]) {
                if let Ok(a) = Alphabet::new(symbols) {
                    opts = opts.with_alphabet(a);
                }
            }
            input = &rest[nl + 1..];
        }
    }
    if flags & 2 != 0 {
        opts = opts.with_non_alphabet(NonAlphabet::Skip);
    }
    match opts.decode(input) {
        Ok(bytes) => {
            assert!(bytes.len() <= input.len());
            if opts.non_alphabet() == NonAlphabet::Reject {
                let e = opts.encode(&bytes);
                assert_eq!(e.as_bytes(), input);
            }
        }
        Err(e) => assert!(e.position() < input.len()),
    }
});
