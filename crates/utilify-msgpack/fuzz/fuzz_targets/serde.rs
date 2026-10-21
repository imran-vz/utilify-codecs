//! The serde deserializer never panics; `Value` through serde agrees with
//! the core decoder; derived types round trip through both struct forms.
#![no_main]
use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};
use utilify_msgpack::{
    DecodeOptions, EncodeOptions, Ext, Extension, Timestamp, Value, from_slice, from_slice_with,
    to_vec_with,
};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum E<'a> {
    Unit,
    New(i64),
    Tup(u8, #[serde(borrow)] &'a str),
    Rec { a: Option<f64>, b: Vec<Self> },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct S<'a> {
    #[serde(borrow)]
    name: &'a str,
    #[serde(with = "serde_bytes", borrow)]
    data: &'a [u8],
    map: BTreeMap<u8, E<'a>>,
    ext: Option<Extension>,
    at: Option<Timestamp>,
    typed: Option<Ext<Timestamp>>,
}

fuzz_target!(|data: &[u8]| {
    let strict = DecodeOptions::new();
    let lenient = DecodeOptions::new()
        .allow_invalid_utf8(true)
        .timestamps(false);
    let raw = EncodeOptions::new()
        .allow_invalid_utf8(true)
        .timestamps(false);
    for (opts, enc) in [(strict, EncodeOptions::new()), (lenient, raw)] {
        match from_slice_with::<Value>(data, &opts) {
            Ok(v) => {
                assert_eq!(opts.decode(data).as_ref(), Ok(&v));
                // Serde serialization equals the core encoder within its guard.
                // Encoders with the matching options accept what was decoded.
                let core = enc.encode(&v).unwrap();
                if let Ok(bytes) = to_vec_with(&v, &enc) {
                    assert_eq!(bytes, core);
                }
            }
            Err(e) => assert!(opts.decode(data).is_err(), "{e}"),
        }
        let _ = from_slice_with::<serde_json::Value>(data, &opts);
        let _ = from_slice_with::<serde::de::IgnoredAny>(data, &opts);
    }
    if let Ok(s) = from_slice::<S>(data) {
        for o in [EncodeOptions::SMALLEST, EncodeOptions::COMPACT] {
            let bytes = to_vec_with(&s, &o).unwrap();
            let back: S = from_slice(&bytes).unwrap();
            // NaN != NaN in derived PartialEq; compare encodings instead.
            assert_eq!(to_vec_with(&back, &o).unwrap(), bytes);
        }
    }
    let _ = from_slice::<Vec<E>>(data);
});
