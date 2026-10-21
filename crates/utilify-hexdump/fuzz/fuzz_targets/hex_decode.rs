#![no_main]
//! The strict plain-hex decoder never panics, and what it accepts
//! re-encodes to text it decodes the same way.
use libfuzzer_sys::fuzz_target;
use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let d = Delimiter::ALL.get(sel as usize % 12).copied();
    if let Ok(bytes) = hex::decode(&text, d) {
        let delim = d
            .or_else(|| hex::detect_delimiter(&text))
            .unwrap_or(Delimiter::Bare);
        let again = hex::encode(
            &bytes,
            &EncodeOptions::new(delim).bytes_per_line((sel >> 4) as usize),
        );
        assert_eq!(hex::decode(&again, Some(delim)), Ok(bytes));
    }
});
