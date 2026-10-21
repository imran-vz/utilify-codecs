//! serde: derive, borrowed decoding, deterministic encoding, tags.
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use utilify_cbor::{EncodeOptions, Tagged, from_slice, to_vec, to_vec_with};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Event<'a> {
    kind: &'a str,
    at: Tagged<u64>,
    #[serde(with = "serde_bytes")]
    payload: &'a [u8],
    attrs: HashMap<String, i64>,
}

fn main() -> Result<(), utilify_cbor::Error> {
    let e = Event {
        kind: "login",
        at: Tagged::new(utilify_cbor::tag::EPOCH_DATE_TIME, 1_700_000_000),
        payload: b"\x01\x02",
        attrs: HashMap::from([("tries".into(), 2), ("uid".into(), -7)]),
    };
    let bytes = to_vec(&e)?;
    println!("preferred:     {}", hex(&bytes));
    let det = to_vec_with(&e, &EncodeOptions::DETERMINISTIC)?;
    println!("deterministic: {}", hex(&det));
    let back: Event<'_> = from_slice(&det)?;
    assert_eq!(back, e);
    println!("{}", utilify_cbor::decode(&det)?);
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
