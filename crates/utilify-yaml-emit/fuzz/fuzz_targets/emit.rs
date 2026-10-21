//! The emitter never panics, for any value and options.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "input.rs"]
mod input;

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    let opts = input::options(&data[..2]);
    let v = input::value(&data[2..]);
    match utilify_yaml_emit::to_yaml_with(&v, &opts) {
        Ok(out) => assert!(out.ends_with('\n')),
        Err(e) if matches!(e.kind(), utilify_yaml_emit::ErrorKind::LoneSurrogate { .. }) => {
            assert_eq!(
                opts.get_lone_surrogates(),
                utilify_yaml_emit::LoneSurrogates::Reject
            );
        }
        Err(e) => panic!("depth is bounded by the parser: {e}"),
    }
});
