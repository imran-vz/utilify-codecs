//! Text decoded from arbitrary bytes (with replacement) and stripped of
//! U+FFFD re-encodes strictly and decodes back to itself.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_codepages::{CodePage, OnError, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, bytes)) = data.split_first() else {
        return;
    };
    let pages: Vec<CodePage> = CodePage::all().collect();
    let cp = pages[usize::from(sel) % pages.len()];
    let lossy = Options::new().with_on_error(OnError::Replace);
    let Ok(text) = cp.decode(bytes, &lossy) else {
        return;
    };
    let text: String = text.chars().filter(|&c| c != '\u{FFFD}').collect();
    // 50220 writes halfwidth katakana (which its decoder accepts) as
    // fullwidth.
    if cp.number() == 50220 {
        return;
    }
    if let Ok(enc) = cp.encode(&text, &Options::STRICT) {
        let back = cp
            .decode(&enc, &Options::STRICT)
            .expect("own output decodes");
        assert_eq!(back, text, "{cp}");
    }
});
