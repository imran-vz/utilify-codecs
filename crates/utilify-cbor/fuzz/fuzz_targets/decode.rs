//! Every decoder and converter on arbitrary bytes: no panics.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_cbor::json::{
    DuplicateNames, KeyConversion, ToJsonOptions, to_js_json as to_json, to_serde_json,
};
use utilify_cbor::{DecodeOptions, check_well_formed};

fuzz_target!(|data: &[u8]| {
    let _ = check_well_formed(data);
    for opts in [
        DecodeOptions::STRICT,
        DecodeOptions::LENIENT,
        DecodeOptions::DETERMINISTIC,
    ] {
        let _ = opts.decode_sequence(data);
        if let Ok(v) = opts.decode(data) {
            let _ = v.to_diagnostic();
            let _ = to_json(&v, &ToJsonOptions::RFC8949);
            let _ = to_serde_json(&v, &ToJsonOptions::RFC8949);
            let _ = to_json(
                &v,
                &ToJsonOptions::RFC8949
                    .duplicate_names(DuplicateNames::LastWins)
                    .keys(KeyConversion::Reject)
                    .exact_integers(true),
            );
        }
    }
});
