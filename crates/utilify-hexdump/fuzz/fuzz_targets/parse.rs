#![no_main]
//! Parsing arbitrary text in every preset layout never panics, and
//! whatever parses re-formats to text that parses to the same bytes.
use libfuzzer_sys::fuzz_target;
use utilify_hexdump::ParseOptions;

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let layout = common::preset(sel);
    let opts = ParseOptions::new()
        .max_len(1 << 20)
        .verify_chars(sel & 1 == 0)
        .any_start_offset(sel & 2 != 0);
    if let Ok(p) = layout.parse_with(&text, &opts) {
        let again = layout.format_at(&p.data, p.start).unwrap();
        let q = layout.parse_with(
            &again,
            &ParseOptions::new()
                .any_start_offset(true)
                .max_len(usize::MAX),
        );
        assert_eq!(q.map(|q| q.data), Ok(p.data));
    }
});
