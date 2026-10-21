//! JSON text → CBOR → JSON on arbitrary input: no panics; values that
//! convert round-trip through CBOR.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_cbor::json::js_json::{self, stringify};
use utilify_cbor::json::{
    FromJsonOptions, LoneSurrogates, ToJsonOptions, from_js_json as from_json, from_serde_json,
    to_js_json as to_json, to_serde_json,
};
use utilify_cbor::{DecodeOptions, EncodeOptions, decode, encode};

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    // serde_json values round-trip through CBOR too.
    if let Ok(sj) = serde_json::from_str::<serde_json::Value>(&text) {
        if let Ok(v) = from_serde_json(&sj, &FromJsonOptions::RFC8949) {
            let back = decode(&encode(&v)).expect("own encoding decodes");
            let _ = to_serde_json(&back, &ToJsonOptions::RFC8949);
        }
    }
    let Ok(j) = js_json::parse(&text) else { return };
    // With lone surrogates replaced, the deterministic encoding of the
    // converted value decodes back to it.
    if let Ok(replaced) = from_json(
        &j,
        &FromJsonOptions::RFC8949.lone_surrogates(LoneSurrogates::Replace),
    ) {
        let det = EncodeOptions::DETERMINISTIC.encode(&replaced);
        let opts = DecodeOptions::LENIENT.max_depth(usize::MAX);
        let back = opts.decode(&det).expect("CBOR from JSON decodes");
        // Replacement never produces duplicate keys.
        DecodeOptions::DETERMINISTIC
            .decode(&det)
            .expect("CBOR from JSON is valid");
        assert_eq!(EncodeOptions::DETERMINISTIC.encode(&back), det);
    }
    let Ok(v) = from_json(&j, &FromJsonOptions::RFC8949) else {
        return;
    };
    let back = decode(&encode(&v)).expect("own encoding decodes");
    if let Ok(j2) = to_json(&back, &ToJsonOptions::RFC8949) {
        // -0 and integers beyond 2^53 print the same either way.
        assert_eq!(stringify(&j2), stringify(&j));
    }
});
