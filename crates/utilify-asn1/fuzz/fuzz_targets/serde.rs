#![no_main]
//! Deserialize arbitrary bytes into a typed struct; whatever decodes
//! re-serialises and decodes to the same value.
use std::borrow::Cow;

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};
use utilify_asn1::serde::{Explicit, Implicit, RawElement, SetOf, from_slice_with, to_vec_with};
use utilify_asn1::{
    BitString, CharString, DecodeOptions, EncodeOptions, Integer, Oid, Rules, Time,
};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Choice<'a> {
    A(i64),
    #[serde(borrow)]
    B(CharString<'a>),
    C {
        x: bool,
        y: Option<f64>,
    },
    D,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Doc<'a> {
    #[serde(borrow)]
    id: Oid<'a>,
    n: Integer<'a>,
    tagged: Explicit<Option<u32>, 0>,
    imp: Implicit<Option<BitString<'a>>, 1>,
    items: SetOf<Choice<'a>>,
    when: Option<Time<'a>>,
    raw: Option<RawElement<'a>>,
    text: Option<Cow<'a, str>>,
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, data)) = data.split_first() else {
        return;
    };
    let rules = [Rules::Ber, Rules::Cer, Rules::Der][usize::from(sel % 3)];
    let dec = DecodeOptions::with_rules(rules).max_depth(30);
    let Ok(doc) = from_slice_with::<Doc>(data, &dec) else {
        return;
    };
    let Ok(again) = to_vec_with(&doc, EncodeOptions::with_rules(rules)) else {
        return;
    };
    let back: Doc = from_slice_with(&again, &dec).expect("re-serialised value must decode");
    // NaN != NaN; compare encodings instead of values.
    let twice = to_vec_with(&back, EncodeOptions::with_rules(rules)).expect("encode");
    assert_eq!(twice, again);
});
