//! Regressions for library review round 4: every step of async decoding,
//! dropping and encoding does work bounded by a constant (checked by
//! counting polls, not by timing), JSON-style joining of indefinite-length
//! strings in other formats, reserved payload shapes, exact base64 padding.
#![cfg(feature = "tokio")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::task::{Context, Poll, Waker};

use utilify_cbor::{DecodeOptions, EncodeOptions, ErrorKind, Map, Value, decode};

/// Polls `f` to completion; returns the number of polls.
fn polls<F: std::future::Future>(f: F) -> (F::Output, usize) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    let mut n = 0;
    loop {
        n += 1;
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return (v, n);
        }
    }
}

fn read_value(
    input: &[u8],
    opts: DecodeOptions,
) -> (Result<Option<Value>, utilify_cbor::Error>, usize) {
    polls(async move {
        let mut r = utilify_cbor::tokio::SequenceReader::with_options(input, opts);
        r.read_value().await
    })
}

fn head(major: u8, len: u32) -> Vec<u8> {
    let mut v = vec![(major << 5) | 26];
    v.extend_from_slice(&len.to_be_bytes());
    v
}

/// Long strings inside tags are copied, hashed and checked in pieces.
#[test]
fn long_strings_are_checked_in_pieces() {
    let mb8 = 8 << 20;
    // An 8 MiB chunk of an indefinite-length byte string, as a map key
    // (hashed for the duplicate check).
    let mut chunk = vec![0xa1, 0x5f];
    chunk.extend(head(2, mb8));
    chunk.resize(chunk.len() + mb8 as usize, 7);
    chunk.extend([0xff, 0x00]);
    // A chunked bignum with a leading zero (strict: preferred check of the
    // gathered magnitude, no joining).
    let mut big = vec![0xc2, 0x5f, 0x41, 0x00];
    big.extend(head(2, mb8));
    big.resize(big.len() + mb8 as usize, 1);
    big.push(0xff);
    // Chunked tag 24 content: an 8 MiB byte string item.
    let mut inner = head(2, mb8 - 5);
    inner.resize(mb8 as usize, 0);
    let mut t24 = vec![0xd8, 0x18, 0x5f];
    t24.extend(head(2, 5));
    t24.extend_from_slice(&inner[..5]);
    t24.extend(head(2, mb8 - 5));
    t24.extend_from_slice(&inner[5..]);
    t24.push(0xff);
    // 32 MiB of base64 under tag 34.
    let mut b64 = vec![0xd8, 0x22];
    b64.extend(head(3, 32 << 20));
    b64.resize(b64.len() + (32 << 20), b'A');
    // A long date fraction under tag 0.
    let date = format!("2013-03-21T20:04:00.{}Z", "1".repeat(8 << 20));
    let mut t0 = vec![0xc0];
    t0.extend(head(3, date.len() as u32));
    t0.extend_from_slice(date.as_bytes());
    let opts = DecodeOptions::STRICT.max_item_size(64 << 20);
    for (input, ok) in [
        (&chunk, true),
        (&big, true),
        (&t24, true),
        (&b64, true),
        (&t0, true),
    ] {
        let (r, n) = read_value(input, opts.clone());
        assert_eq!(r.is_ok(), ok, "{r:?}");
        assert!(n >= 100, "{n} polls");
        assert_eq!(r.ok().flatten(), opts.decode(input).ok());
    }
    // Under preferred serialization the chunked bignum is rejected.
    let pref = opts.clone().require(utilify_cbor::Conformance::Preferred);
    let (r, _) = read_value(&big, pref.clone());
    assert_eq!(r.unwrap_err(), pref.decode(&big).unwrap_err());
}

/// Deterministic key order is checked in pieces.
#[test]
fn long_keys_are_compared_in_pieces() {
    let len = 4 << 20;
    let mut input = vec![0xa2];
    for last in [1u8, 0] {
        input.extend(head(2, len));
        input.resize(input.len() + len as usize - 1, 9);
        input.extend([last, 0x00]);
    }
    let opts = DecodeOptions::DETERMINISTIC.max_item_size(64 << 20);
    let (r, n) = read_value(&input, opts.clone());
    let e = r.unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::UnsortedMapKeys);
    assert_eq!(e, opts.decode(&input).unwrap_err());
    assert!(n >= 100, "{n} polls");
}

/// Values discarded after an error are dropped in pieces.
#[test]
fn rejected_values_are_dropped_in_pieces() {
    let mut input = vec![0x82, 0x9a, 0x00, 0x0f, 0x42, 0x40];
    input.extend(std::iter::repeat_n(0x00, 1_000_000));
    input.push(0x1c);
    let (r, n) = read_value(&input, DecodeOptions::STRICT);
    assert_eq!(r.unwrap_err(), decode(&input).unwrap_err());
    assert!(n >= 30, "{n} polls");
    // Tag content rejected by a check (1M items, then invalid tag 41
    // content) goes through the same cleanup.
    let mut t = vec![0xd8, 0x29, 0x9a, 0x00, 0x0f, 0x42, 0x40];
    t.extend(std::iter::repeat_n(0x00, 1_000_000));
    let opts = DecodeOptions::STRICT.tag_validator(
        |tag: u64, _: &Value| {
            if tag == 41 { Err("no") } else { Ok(()) }
        },
    );
    let (r, _) = read_value(&t, opts.clone());
    assert_eq!(r.unwrap_err(), opts.decode(&t).unwrap_err());
}

/// Switching from a cancelled read to `read_raw` hands the frame over at
/// once.
#[test]
fn read_raw_after_a_cancelled_read_is_immediate() {
    let mut input = vec![0x9a, 0x00, 0x0f, 0x42, 0x40];
    input.extend(std::iter::repeat_n(0x00, 1_000_000));
    input.push(0x01);
    let mut r = utilify_cbor::tokio::SequenceReader::new(&input[..]);
    let mut cx = Context::from_waker(Waker::noop());
    // Frame and start decoding, then drop the read.
    // Framing takes ~16 polls (bounded work each), decoding ~60 more.
    for _ in 0..40 {
        let mut f = Box::pin(r.read_value());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    let mut f = Box::pin(r.read_raw());
    match f.as_mut().poll(&mut cx) {
        Poll::Ready(Ok(Some((frame, 0)))) => assert_eq!(frame.len(), 1_000_005),
        other => panic!("{other:?}"),
    }
    drop(f);
    // The next item follows (after the leftover work is dropped in pieces).
    let (v, _) = polls(r.read_value());
    assert_eq!(v.unwrap(), Some(Value::from(1)));
}

/// Deterministic encoding of large composite keys takes many bounded
/// steps, and gives the same bytes as `encode`.
#[test]
fn composite_keys_are_sorted_in_steps() {
    let small_maps = |seed: u64| {
        Value::Map(
            (0..100_000u64)
                .map(|i| {
                    (
                        Value::from(i),
                        Value::from(Map::from(vec![(Value::from(seed), Value::Null)])),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
        )
    };
    let mut m = Map::new();
    m.push(small_maps(1), 0);
    m.push(small_maps(0), 1);
    let v = Value::Map(m);
    let (r, n) = polls(utilify_cbor::tokio::write_value(
        tokio::io::sink(),
        &v,
        &EncodeOptions::DETERMINISTIC,
    ));
    r.unwrap();
    assert!(n >= 100, "{n} polls");
    let mut out = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    rt.block_on(utilify_cbor::tokio::write_value(
        &mut out,
        &v,
        &EncodeOptions::DETERMINISTIC,
    ))
    .unwrap();
    assert_eq!(out, EncodeOptions::DETERMINISTIC.encode(&v));
    // The key that sorts first (seed 0) comes first.
    let d = decode(&out).unwrap();
    assert_eq!(d.as_map().unwrap()[0].1, Value::from(1));
}

/// Other formats get indefinite-length strings joined (§3.2.3); this
/// crate's serializer keeps text chunks.
#[cfg(all(feature = "serde", feature = "serde_json"))]
#[test]
fn indefinite_strings_are_joined_elsewhere() {
    let t = Value::IndefiniteText(vec!["a".into(), "b".into()]);
    let b = Value::IndefiniteBytes(vec![vec![1], vec![2]]);
    assert_eq!(serde_json::to_string(&t).unwrap(), r#""ab""#);
    assert_eq!(serde_json::to_string(&b).unwrap(), "[1,2]");
    assert_eq!(utilify_cbor::to_vec(&t).unwrap(), utilify_cbor::encode(&t));
    assert_eq!(utilify_cbor::to_vec(&b).unwrap(), [0x42, 1, 2]);
}

/// RFC 4648 padding is exact and alphabets are not mixed.
#[test]
fn base_encodings_are_exact() {
    for bad in [
        "b64'AA======'",
        "b64'AQI====='",
        "b32'AA=============='",
        "h32'00=============='",
        "b64'+_8='",
    ] {
        assert!(utilify_cbor::diag::parse(bad).is_err(), "{bad}");
    }
    for (good, want) in [
        ("b64'AA=='", "h'00'"),
        ("b32'AA======'", "h'00'"),
        ("b64'+/8='", "h'fbff'"),
    ] {
        assert_eq!(
            utilify_cbor::diag::parse(good).unwrap().to_string(),
            want,
            "{good}"
        );
    }
}
