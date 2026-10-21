#![no_main]
//! The serde field helpers accept exactly what `hex::decode` accepts for
//! their delimiter, never panic, and round-trip.
use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};
use utilify_hexdump::hex::{self, Delimiter};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Bare(#[serde(with = "utilify_hexdump::serde::hex")] Vec<u8>);

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Colon(#[serde(with = "utilify_hexdump::serde::colon")] Vec<u8>);

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Fixed(#[serde(with = "utilify_hexdump::serde::colon")] [u8; 4]);

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let json = serde_json::to_string(&text).unwrap();

    let bare = serde_json::from_str::<Bare>(&json);
    assert_eq!(
        bare.as_ref().ok().map(|b| &b.0),
        hex::decode(&text, Some(Delimiter::Bare)).ok().as_ref()
    );
    let colon = serde_json::from_str::<Colon>(&json);
    let expected = hex::decode(&text, Some(Delimiter::Colon)).ok();
    assert_eq!(colon.as_ref().ok().map(|c| &c.0), expected.as_ref());
    let fixed = serde_json::from_str::<Fixed>(&json);
    assert_eq!(fixed.is_ok(), expected.is_some_and(|v| v.len() == 4));

    for v in [Bare(data.to_vec())] {
        let s = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<Bare>(&s).unwrap(), v);
    }
    let c = Colon(data.to_vec());
    let s = serde_json::to_string(&c).unwrap();
    assert_eq!(serde_json::from_str::<Colon>(&s).unwrap(), c);
});
