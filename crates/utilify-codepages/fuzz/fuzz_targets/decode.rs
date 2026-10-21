//! Every decoder and error policy: never panics; with a replacement policy
//! decoding never fails; error positions lie inside the input.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_codepages::{CodePage, Error, OnError, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, bytes)) = data.split_first() else {
        return;
    };
    let pages: Vec<CodePage> = CodePage::all().collect();
    let cp = pages[usize::from(sel) % pages.len()];
    for on_error in [OnError::Fail, OnError::Replace, OnError::ReplaceWith('#')] {
        let opts = Options::new().with_on_error(on_error);
        let r = cp.decode(bytes, &opts);
        if on_error != OnError::Fail {
            assert!(r.is_ok(), "{cp} {r:?}");
        }
        if let Err(Error::Undecodable {
            position, length, ..
        }) = r
        {
            assert!(length >= 1 && position + length <= bytes.len());
        }
    }
});
