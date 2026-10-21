//! Allocation bounds measured with a counting global allocator.

#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_alloc_counter::{Counting, measure};
use utilify_base85::Options;

#[global_allocator]
static A: Counting = Counting;

const BIG: usize = 16 << 20;
const CAP: usize = 64 * 1024;

#[test]
fn invalid_input_allocates_little() {
    let junk = vec![b'v'; BIG];
    let (res, stats) = measure(|| Options::ASCII85_BARE.decode(&junk));
    assert!(res.is_err());
    assert!(stats.peak <= CAP, "{stats:?}");

    let ws = vec![b' '; BIG];
    let (res, stats) = measure(|| Options::ASCII85_BARE.decode(&ws));
    assert!(res.unwrap().is_empty());
    assert!(stats.peak <= CAP, "{stats:?}");

    // Error late in the input: memory tracks the validated output only.
    let mut late = vec![b'!'; 5 * 1000];
    late.push(b'v');
    let (res, stats) = measure(|| Options::ASCII85_BARE.decode(&late));
    assert!(res.is_err());
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn serde_invalid_input_allocates_little() {
    #[derive(serde::Deserialize, Debug)]
    struct Doc {
        #[serde(with = "utilify_base85::serde::ascii85_bare")]
        #[allow(dead_code)]
        a: Vec<u8>,
    }
    let json = format!(r#"{{"a":"{}"}}"#, "v".repeat(BIG));
    let (res, stats) = measure(|| serde_json::from_str::<Doc>(&json));
    assert!(res.is_err());
    // serde_json's error message is the only other allocation.
    assert!(stats.peak <= CAP, "{stats:?}");
    let json = format!(r#"{{"a":"{}"}}"#, " ".repeat(BIG));
    let (res, stats) = measure(|| serde_json::from_str::<Doc>(&json));
    assert!(res.unwrap().a.is_empty());
    assert!(stats.peak <= CAP, "{stats:?}");
}

/// `encode_into` writes straight into the caller's (pre-reserved) string.
#[test]
fn encode_into_does_not_copy() {
    let data = vec![0x5Au8; 128 * 1024];
    let mut s = String::with_capacity(Options::ASCII85_BARE.encoded_len(&data).unwrap());
    let (res, stats) = measure(|| Options::ASCII85_BARE.encode_into(&data, &mut s));
    assert_eq!(res.unwrap(), 160 * 1024);
    assert_eq!(stats.total, 0, "{stats:?}");
    let (res, stats) = measure(|| Options::ASCII85.encode(&data));
    let text = res.unwrap();
    assert!(stats.peak <= text.len() + 64, "{stats:?}");
}

/// `decode_into` does not grow (or reallocate) the caller's full `Vec`
/// when the input fails early.
#[test]
fn decode_into_full_vec_is_untouched() {
    let mut v = vec![7u8; 8 << 20];
    v.shrink_to_fit();
    let cap = v.capacity();
    let (res, stats) = measure(|| Options::ASCII85_BARE.decode_into(b"v", &mut v));
    assert!(res.is_err());
    assert_eq!(stats.total, 0, "{stats:?}");
    assert_eq!(v.capacity(), cap);
    assert_eq!(v.len(), 8 << 20);
    // A failure after a few valid groups: still no growth (staged locally).
    let (res, stats) = measure(|| Options::ASCII85_BARE.decode_into(b"!!!!!!!!!!v", &mut v));
    assert!(res.is_err());
    assert_eq!(stats.total, 0, "{stats:?}");
    assert_eq!(v.capacity(), cap);
    assert!(v.iter().all(|&b| b == 7));
}
