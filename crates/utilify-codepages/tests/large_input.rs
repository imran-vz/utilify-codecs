//! Converters are iterative: large inputs on a 512 KiB stack (as Utilify
//! runs decoders) work and take linear time.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
// Needs every code page (the default features).
#![cfg(all(
    feature = "windows",
    feature = "oem",
    feature = "iso8859",
    feature = "ebcdic",
    feature = "mac",
    feature = "cjk",
    feature = "iscii",
    feature = "misc"
))]

use utilify_codepages::{CodePage, OnError, Options};

#[test]
fn large_inputs_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let bytes: Vec<u8> = (0..200_000u32)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
                .collect();
            let text: String = "Grüße, 日本語 テキスト + ~ 😀 ".repeat(4_000);
            let opts = Options::new().with_on_error(OnError::Replace);
            for cp in CodePage::all() {
                let _ = cp.decode(&bytes, &opts);
                let _ = cp.encode(&text, &opts);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
