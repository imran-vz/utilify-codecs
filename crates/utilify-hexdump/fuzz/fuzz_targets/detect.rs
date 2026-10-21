#![no_main]
//! Format detection and `decode_any` never panic on arbitrary text, and a
//! detected layout parses the text (or reports the output limit).
use libfuzzer_sys::fuzz_target;
use utilify_hexdump::ErrorKind;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    if text.len() > 4096 {
        return;
    }
    if let Ok(layout) = utilify_hexdump::detect(&text) {
        let r = layout.parse(&text);
        assert!(r.is_ok() || r.is_err_and(|e| e.kind() == ErrorKind::TooLarge));
    }
    let _ = utilify_hexdump::parse_auto(&text);
    let _ = utilify_hexdump::decode_any(&text);
});
