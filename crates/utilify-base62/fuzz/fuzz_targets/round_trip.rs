//! Encoding then decoding returns the input (Preserve, FixedWidth) or its
//! value (Integer); every encoding entry point gives the same text.
#![no_main]

use std::fmt::Write as _;

use libfuzzer_sys::fuzz_target;
use utilify_base62::{LeadingZeros, Options};

fuzz_target!(|data: &[u8]| {
    for policy in [
        LeadingZeros::Preserve,
        LeadingZeros::Integer,
        LeadingZeros::FixedWidth,
    ] {
        let opts = Options::new()
            .with_leading_zeros(policy)
            .with_max_input_len(usize::MAX);
        let text = opts.encode(data);
        let mut fmt = String::new();
        write!(fmt, "{}", opts.display(data)).expect("String");
        assert_eq!(fmt, text);
        let bound = opts.max_encoded_len(data.len()).expect("fits");
        assert!(text.len() <= bound);
        let mut buf = vec![0; bound];
        let n = opts
            .encode_to_slice(data, &mut buf)
            .expect("bound suffices");
        assert_eq!(&buf[..n], text.as_bytes());
        let back = opts.decode(&text).expect("encoder output decodes");
        if policy == LeadingZeros::Integer {
            let minimal: &[u8] = match data.iter().position(|&b| b != 0) {
                Some(i) => &data[i..],
                None if data.is_empty() => &[],
                None => &[0],
            };
            assert_eq!(back, minimal);
        } else {
            assert_eq!(back, data);
        }
    }
});
