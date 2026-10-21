//! Typed serde deserialisation (structs, enums of every shape, options,
//! maps with integer keys, borrowed strings): no panics, and whatever
//! deserialises serialises (sorted and streaming) to text that
//! deserialises to an equal value.
#![no_main]
use std::borrow::Cow;
use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};
use utilify_rison::EncodeOptions;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum E<'a> {
    U,
    N(i64),
    T(u8, #[serde(borrow)] Cow<'a, str>),
    S { a: Option<bool>, b: Vec<u16> },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct S<'a> {
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(default)]
    n: Option<i32>,
    #[serde(borrow, default)]
    e: Vec<E<'a>>,
    #[serde(default)]
    m: BTreeMap<u8, String>,
    #[serde(default)]
    f: f64,
    #[serde(default)]
    t: (char, ()),
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for v in [
        utilify_rison::from_str::<S<'_>>(text).ok(),
        utilify_rison::from_str_object::<S<'_>>(text).ok(),
    ]
    .into_iter()
    .flatten()
    {
        for opts in [EncodeOptions::SPEC, EncodeOptions::SPEC.sort_keys(false)] {
            let out = utilify_rison::to_string_with(&v, &opts).expect("serialise");
            let back: S<'_> = utilify_rison::from_str(&out).expect("deserialise again");
            // f is compared by bits (NaN cannot appear: Rison has no NaN).
            assert_eq!(back, v);
        }
    }
    let _ = utilify_rison::from_str::<Vec<E<'_>>>(text);
    let _ = utilify_rison::from_str_array::<(E<'_>, Option<u8>)>(text);
});
