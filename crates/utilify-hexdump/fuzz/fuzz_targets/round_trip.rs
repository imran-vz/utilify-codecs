#![no_main]
//! Formatting then parsing returns the bytes, for every preset layout,
//! and plain hex.
use libfuzzer_sys::fuzz_target;
use utilify_hexdump::Squeeze;
use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let Some((&sel, bytes)) = data.split_first() else {
        return;
    };
    let layout = common::preset(sel);
    let text = layout.format(bytes).unwrap();
    let lossy = layout.offset().is_none() && layout.squeeze() != Squeeze::Off;
    if !lossy {
        assert_eq!(layout.parse(&text).as_deref(), Ok(bytes));
    }
    let d = Delimiter::ALL[sel as usize % 11];
    let opts = EncodeOptions::new(d)
        .bytes_per_line((sel >> 4) as usize)
        .uppercase(sel & 8 != 0);
    let h = hex::encode(bytes, &opts);
    assert_eq!(hex::decode(&h, Some(d)).as_deref(), Ok(bytes));
    assert_eq!(hex::decode(&h, None).as_deref(), Ok(bytes));
});
