//! Encode then decode in every mode; the first byte picks the line length.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_quoted_printable::{EncodeOptions, Mode, decode, encode_with};

fn canonical(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &b) in input.iter().enumerate() {
        if b == b'\n' && (i == 0 || input[i - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, data)) = data.split_first() else {
        return;
    };
    let len = 4 + usize::from(first % 73);
    let binary = encode_with(
        data,
        &EncodeOptions::RFC2045.mode(Mode::Binary).line_length(len),
    );
    assert_eq!(decode(binary.as_bytes()).expect("valid"), data);
    let text = encode_with(data, &EncodeOptions::RFC2045.line_length(len));
    assert_eq!(decode(text.as_bytes()).expect("valid"), canonical(data));
    for encoded in [&binary, &text] {
        for line in encoded.split("\r\n") {
            assert!(line.len() <= 76);
            assert!(!line.ends_with([' ', '\t']));
        }
    }
});
