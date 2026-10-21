//! Regression (review round 1): decoders reserved the whole output estimate
//! before validating anything, so a large input rejected at byte 0 (or all
//! skipped) allocated about two thirds of its length up front.
//!
//! `utilify-alloc-counter` counts heap use per thread.
#![cfg(feature = "serde")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

use utilify_base45::{NonAlphabet, Options};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

const BIG: usize = 16 << 20;
const CAP: usize = 64 * 1024;

/// Peak heap bytes allocated by `f` (inputs built before are not counted).
fn peak(f: impl FnOnce()) -> usize {
    let ((), stats) = utilify_alloc_counter::measure(f);
    stats.peak.max(stats.largest)
}

#[derive(serde::Deserialize)]
struct W {
    #[serde(with = "utilify_base45::serde")]
    _v: Vec<u8>,
}

#[test]
fn reservations_follow_validated_output() {
    // Rejected at byte 0.
    let mut input = vec![b'0'; BIG];
    input[0] = b'a';
    let p = peak(|| {
        assert!(utilify_base45::decode(&input).is_err());
        let mut v = Vec::new();
        assert!(utilify_base45::decode_into(&input, &mut v).is_err());
        assert!(v.is_empty());
    });
    assert!(p <= CAP, "rejected: {p}");

    // All skipped: no large allocation, and no large capacity kept.
    let noise = vec![b'a'; BIG];
    let opts = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
    let mut out = Vec::new();
    let p = peak(|| out = opts.decode(&noise).unwrap());
    assert!(out.is_empty());
    assert!(out.capacity() <= CAP, "capacity {}", out.capacity());
    assert!(p <= CAP, "skipped: {p}");

    // serde: rejected at the first symbol.
    let mut text = String::from("{\"_v\":\"a");
    text.push_str(&"0".repeat(BIG));
    text.push_str("\"}");
    let p = peak(|| assert!(serde_json::from_str::<W>(&text).is_err()));
    assert!(p <= CAP, "serde: {p}");

    // Review round 2: appending to an existing, full Vec must not grow it
    // (Vec's geometric growth doubled 16 MiB) before input is validated.
    let mut full = vec![7u8; BIG];
    full.shrink_to_fit();
    let cap = full.capacity();
    let ((), stats) = utilify_alloc_counter::measure(|| {
        assert!(utilify_base45::decode_into(b"a0", &mut full).is_err());
        assert!(utilify_base45::decode_into(b"BB8GGW", &mut full).is_err());
        assert!(utilify_base45::decode_into(b"BB8A", &mut full).is_err());
    });
    assert_eq!(stats.count, 0, "{stats:?}");
    assert_eq!((full.len(), full.capacity()), (BIG, cap));
    // Valid input grows it by exactly what was decoded.
    let ((), stats) = utilify_alloc_counter::measure(|| {
        assert_eq!(utilify_base45::decode_into(b"BB8", &mut full), Ok(2));
    });
    assert_eq!(stats.count, 1, "{stats:?}");
    assert!(stats.largest <= BIG + 2, "{stats:?}");
    assert_eq!(&full[BIG..], b"AB");

    // Valid input still decodes, growing with the output.
    let data: Vec<u8> = (0..1_000_000u32).map(|i| i as u8).collect();
    let text = utilify_base45::encode(&data);
    assert_eq!(utilify_base45::decode(&text).unwrap(), data);
}
