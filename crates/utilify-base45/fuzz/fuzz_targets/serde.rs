//! The serde helper agrees with `decode` on any JSON string, and serializing
//! round-trips.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
struct Wrap {
    #[serde(with = "utilify_base45::serde")]
    v: Vec<u8>,
    #[serde(with = "utilify_base45::serde::option", default)]
    o: Option<Vec<u8>>,
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let json = serde_json::json!({ "v": text, "o": text }).to_string();
    let parsed = serde_json::from_str::<Wrap>(&json);
    match utilify_base45::decode(text) {
        Ok(bytes) => {
            let w = parsed.expect("valid Base45 deserializes");
            assert_eq!(w.v, bytes);
            assert_eq!(w.o.as_deref(), Some(&bytes[..]));
        }
        Err(_) => assert!(parsed.is_err()),
    }
    // Arbitrary JSON never panics.
    let _ = serde_json::from_slice::<Wrap>(data);
    // Bytes round-trip.
    let w = Wrap {
        v: data.to_vec(),
        o: None,
    };
    let s = serde_json::to_string(&w).expect("serialize");
    assert_eq!(serde_json::from_str::<Wrap>(&s).expect("round trip"), w);
});
