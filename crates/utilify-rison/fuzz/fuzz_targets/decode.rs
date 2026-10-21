//! Every decoder (all three forms, a small and the default depth limit): no
//! panics on arbitrary input, and error positions are character boundaries
//! inside the input.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_rison::{DecodeOptions, Form};

fuzz_target!(|data: &[u8]| {
    let _ = utilify_rison::decode_slice(data);
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for form in [Form::Rison, Form::ORison, Form::ARison] {
        for depth in [4, utilify_rison::DEFAULT_MAX_DEPTH] {
            let opts = DecodeOptions::SPEC.form(form).max_depth(depth);
            if let Err(e) = opts.decode(text) {
                let p = e.position().expect("decode errors have a position");
                assert!(
                    p.offset <= text.len() && text.is_char_boundary(p.offset),
                    "{e:?}"
                );
                assert!(p.line >= 1 && p.column >= 1);
                let _ = e.to_string();
            }
        }
    }
});
