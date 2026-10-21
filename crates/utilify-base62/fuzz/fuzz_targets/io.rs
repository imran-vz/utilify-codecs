//! The reader / writer helpers never panic, stay within the limit, and
//! agree with the slice APIs.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_base62::{InvalidSymbols, LeadingZeros, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    let limit = usize::from(selector & 0x3f);
    let zeros = match (selector >> 6) % 3 {
        0 => LeadingZeros::Preserve,
        1 => LeadingZeros::Integer,
        _ => LeadingZeros::FixedWidth,
    };
    let opts = Options::new()
        .with_leading_zeros(zeros)
        .with_invalid_symbols(InvalidSymbols::Skip)
        .with_max_input_len(limit);
    match opts.decode_from_reader(rest) {
        Ok(bytes) => {
            assert!(rest.len() <= limit);
            assert_eq!(opts.decode(rest).ok(), Some(bytes.clone()));
            let mut out = Vec::new();
            opts.decode_to_writer(rest, &mut out).expect("decodes");
            assert_eq!(out, bytes);
        }
        Err(e) => {
            let inner = e
                .get_ref()
                .and_then(|e| e.downcast_ref::<utilify_base62::Error>())
                .copied()
                .expect("decoding error");
            assert_eq!(opts.decode(rest), Err(inner));
        }
    }
    let full = opts.encode(rest);
    match opts.encode_from_reader(rest) {
        Ok(text) => {
            assert!(rest.len() <= limit && text.len() <= limit);
            assert_eq!(text, full);
            // The same options decode what they encode.
            assert!(opts.decode(&text).is_ok());
        }
        Err(_) => assert!(rest.len() > limit || full.len() > limit),
    }
    let mut out = Vec::new();
    match opts.encode_to_writer(rest, &mut out) {
        Ok(()) => {
            assert_eq!(out, full.as_bytes());
            assert!(opts.decode(&out).is_ok());
        }
        Err(_) => {
            assert!(out.is_empty());
            assert!(full.len() > limit);
        }
    }
});
