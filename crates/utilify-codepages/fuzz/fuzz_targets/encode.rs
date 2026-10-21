//! Every encoder on arbitrary text: never panics; with replacement it never
//! fails; its output (with any replacement character) is accepted by the
//! page's strict decoder.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_codepages::{CodePage, Error, OnError, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let pages: Vec<CodePage> = CodePage::all().collect();
    let cp = pages[usize::from(sel) % pages.len()];
    let r = cp.encode(&text, &Options::new().with_on_error(OnError::Replace));
    assert!(r.is_ok(), "{cp} {r:?}");
    if let Ok(enc) = &r {
        assert!(
            cp.decode(enc, &Options::STRICT).is_ok(),
            "{cp} {text:?} -> {enc:02X?}"
        );
    }
    // The first character of the text as the replacement (when encodable).
    if let Some(rc) = text.chars().next() {
        let opts = Options::new().with_on_error(OnError::ReplaceWith(rc));
        if let Ok(enc) = cp.encode(&text, &opts) {
            assert!(
                cp.decode(&enc, &Options::STRICT).is_ok(),
                "{cp} {text:?} {rc:?} -> {enc:02X?}"
            );
        }
    }
    if let Err(Error::Unencodable {
        position,
        character,
        ..
    }) = cp.encode(&text, &Options::STRICT)
    {
        assert!(text[position..].starts_with(character));
    }
});
