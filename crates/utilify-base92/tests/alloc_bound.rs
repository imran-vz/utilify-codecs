//! Decoding reserves from validated output, not from the input length
//! (LIBRARY_STANDARD.md §3), measured with a counting allocator.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_alloc_counter::{Counting, measure};
use utilify_base92::{Options, decode, decode_into, decode_with, encode};

#[global_allocator]
static A: Counting = Counting;

const CAP: usize = 64 * 1024;

fn spaces() -> Vec<u8> {
    vec![b' '; 64 << 20]
}

#[test]
fn strict_reject_at_byte_zero_allocates_little() {
    let input = spaces();
    let (r, stats) = measure(|| decode(&input));
    assert!(r.is_err());
    assert!(stats.peak <= CAP, "{stats:?}");
    let (r, stats) = measure(|| decode_with(&input, Options::SPEC.strict(false)));
    assert!(r.is_err());
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn whitespace_only_allocates_little() {
    let input = spaces();
    let (r, stats) = measure(|| decode_with(&input, Options::LENIENT));
    assert_eq!(r.unwrap(), b"");
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn growth_follows_decoded_bytes_and_rolls_back() {
    // 1 MiB of valid data, a 64 MiB whitespace tail, then a bad byte.
    let mut text = encode(&vec![7u8; 1 << 20]).into_bytes();
    text.resize(text.len() + (64 << 20), b'\n');
    text.push(b'"');
    let mut buf = b"keep".to_vec();
    let (r, stats) = measure(|| decode_into(&text, &mut buf, Options::LENIENT));
    assert!(r.is_err());
    assert_eq!(buf, b"keep");
    assert!(stats.peak <= 4 << 20, "{stats:?}");
}

#[cfg(feature = "serde")]
#[test]
fn serde_whitespace_string_allocates_little() {
    // The JSON string itself is borrowed; only decoding output counts.
    let json = format!("\"{}\"", " ".repeat(8 << 20));
    let mut de = serde_json::Deserializer::from_str(&json);
    let (r, stats) =
        measure(|| utilify_base92::serde::deserialize::<Vec<u8>, _>(&mut de).map(|_| ()));
    assert!(r.is_err());
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn populated_buffer_is_not_grown_before_validation() {
    let mut out = vec![b'x'; 64 << 20];
    let cap = out.capacity();
    for (input, opts) in [
        (&b"  "[..], Options::SPEC),
        (b"D,\"", Options::SPEC),
        (b"D-", Options::SPEC),
        (b"}}", Options::LENIENT),
    ] {
        let (r, stats) = measure(|| decode_into(input, &mut out, opts));
        assert!(r.is_err());
        assert_eq!(stats.count, 0, "{stats:?}");
        assert_eq!((out.len(), out.capacity()), (64 << 20, cap));
    }
    // Valid input that decodes to nothing does not grow it either.
    let (r, stats) = measure(|| decode_into(b"  \n", &mut out, Options::LENIENT));
    assert_eq!(r, Ok(0));
    assert_eq!(stats.count, 0, "{stats:?}");
    assert_eq!(out.capacity(), cap);
}
