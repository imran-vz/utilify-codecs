//! Regressions for library review round 3: allocation before limits,
//! bounded encoder steps, cooperative async decoding, private serde
//! protocols, hex-float exponents, tag-24 limits, diagnostic byte strings.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[allow(unused_imports)]
use utilify_cbor::{DecodeOptions, EncodeOptions, ErrorKind, TaggedValue, Value, diag, encode};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// Async serde writes allocate nothing large before the limit sees data.
#[cfg(all(feature = "tokio", feature = "serde"))]
#[test]
fn async_serde_allocates_within_the_limit() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let empties = Value::IndefiniteText(vec![String::new(); 1_000_000]);
    // A bignum is not joined unless it has leading zeros to drop.
    let big = Value::Tag(TaggedValue::new(
        2,
        Value::Bytes([vec![0], vec![1; 16 << 20]].concat()),
    ));
    struct Huge;
    impl std::fmt::Display for Huge {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            for _ in 0..(16 << 10) {
                f.write_str(&"x".repeat(1024))?;
            }
            Ok(())
        }
    }
    struct Collect;
    impl serde::Serialize for Collect {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(&Huge)
        }
    }
    for opts in [EncodeOptions::PREFERRED, EncodeOptions::DETERMINISTIC] {
        let mut w = utilify_cbor::tokio::SequenceWriter::new(tokio::io::sink(), opts.clone())
            .max_item_size(1024);
        for v in [&empties, &big] {
            let (r, stats) = utilify_alloc_counter::measure(|| rt.block_on(w.serialize(v)));
            assert!(matches!(
                r.unwrap_err().kind(),
                ErrorKind::ItemTooLarge { .. }
            ));
            assert!(stats.peak < 64 * 1024, "{stats:?}");
        }
        let (r, stats) = utilify_alloc_counter::measure(|| rt.block_on(w.serialize(&Collect)));
        assert!(matches!(
            r.unwrap_err().kind(),
            ErrorKind::ItemTooLarge { .. }
        ));
        assert!(stats.peak < 64 * 1024, "{stats:?}");
    }
}

fn hard_values() -> [(Value, EncodeOptions); 4] {
    let empties = Value::IndefiniteBytes(vec![Vec::new(); 1_000_000]);
    let zeros = Value::Tag(TaggedValue::new(2, Value::Bytes(vec![0; 64 << 20])));
    let mut keys = utilify_cbor::Map::new();
    for i in 0..100_000u32 {
        keys.push(Value::from(format!("k{}", 100_000 - i)), i);
    }
    [
        (empties.clone(), EncodeOptions::PREFERRED),
        (empties, EncodeOptions::DETERMINISTIC),
        (zeros, EncodeOptions::PREFERRED),
        (Value::Map(keys), EncodeOptions::DETERMINISTIC),
    ]
}

/// The encoder keeps bounded state for chunk lists and bignums, and its
/// output is that of `encode`.
#[test]
fn encoder_state_is_bounded() {
    for (v, opts) in hard_values() {
        let mut w = utilify_cbor::io::SequenceWriter::new(Vec::new(), opts.clone());
        let (r, stats) = utilify_alloc_counter::measure(|| {
            utilify_cbor::io::write_value(std::io::sink(), &v, &opts)
        });
        r.unwrap();
        if v.as_map().is_none() {
            assert!(stats.peak < 1 << 20, "{stats:?}");
        }
        w.write_value(&v).unwrap();
        assert_eq!(w.into_inner(), opts.encode(&v));
    }
}

#[cfg(feature = "tokio")]
mod cooperative_decoding {
    use super::*;
    use std::task::{Context, Poll, Waker};

    /// Polls `f` to completion; returns the number of polls. Each poll
    /// does a bounded amount of work, so large inputs take many polls
    /// (counted, not timed: timings depend on the machine's load).
    pub(super) fn polls<F: std::future::Future>(f: F) -> (F::Output, usize) {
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

    fn million() -> Vec<u8> {
        let mut b = vec![0x9a, 0x00, 0x0f, 0x42, 0x40];
        b.extend(std::iter::repeat_n(0x00, 1_000_000));
        b
    }

    /// Writes do bounded work per poll, whatever the value.
    #[test]
    fn writes_are_built_in_steps() {
        for (v, opts) in hard_values() {
            let (r, n) = polls(utilify_cbor::tokio::write_value(
                tokio::io::sink(),
                &v,
                &opts,
            ));
            r.unwrap();
            assert!(n >= 20, "{n} polls");
        }
    }

    #[test]
    fn values_are_built_in_steps() {
        let input = million();
        let (v, n) = polls(async {
            let mut r = utilify_cbor::tokio::SequenceReader::new(&input[..]);
            r.read_value().await
        });
        assert_eq!(v.unwrap().unwrap().as_array().unwrap().len(), 1_000_000);
        assert!(n >= 30, "{n} polls");
    }

    #[test]
    fn framing_errors_are_built_in_steps() {
        // A million items, then a malformed byte: the canonical error is
        // produced cooperatively.
        let mut input = vec![0x9a, 0x00, 0x0f, 0x42, 0x41];
        input.extend(std::iter::repeat_n(0x00, 1_000_000));
        input.push(0x1c);
        let (r, n) = polls(async {
            let mut r = utilify_cbor::tokio::SequenceReader::new(&input[..]);
            r.read_raw().await
        });
        let e = r.unwrap_err();
        assert_eq!(e, DecodeOptions::STRICT.decode(&input).unwrap_err());
        assert!(n >= 30, "{n} polls");
        // Validity errors too, with the same offsets as slices.
        let mut dup = vec![0xa2, 0x01, 0x00, 0x01, 0x00];
        dup.splice(0..0, [0x82, 0x01]);
        let (r, _) = polls(async {
            utilify_cbor::tokio::read_value(&dup[..], &DecodeOptions::STRICT).await
        });
        assert_eq!(
            r.unwrap_err(),
            DecodeOptions::STRICT.decode(&dup).unwrap_err()
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn typed_reads_check_in_steps() {
        let input = million();
        let (v, _) = polls(async {
            let mut r = utilify_cbor::tokio::SequenceReader::new(&input[..]);
            r.deserialize::<Vec<u8>>().await
        });
        assert_eq!(v.unwrap().unwrap().len(), 1_000_000);
        // Strict checks still apply.
        let dup = [0xa2, 0x01, 0x00, 0x01, 0x00];
        let (r, _) = polls(async {
            let mut r = utilify_cbor::tokio::SequenceReader::new(&dup[..]);
            r.deserialize::<std::collections::BTreeMap<u8, u8>>().await
        });
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::DuplicateMapKey);
    }
}

/// Private serde protocols use reserved newtype names only, and foreign
/// formats round-trip values through their ordinary representation.
#[cfg(all(feature = "serde", feature = "serde_json"))]
#[test]
fn private_protocols_round_trip_in_other_formats() {
    // No map key or name is special in other formats.
    for text in [
        r#"{"\u0000utilify_cbor::raw":"\u0001"}"#,
        r#"{"$utilify_cbor::Value":[1]}"#,
    ] {
        let v: Value = serde_json::from_str(text).unwrap();
        assert!(v.as_map().is_some(), "{text}: {v}");
    }
    let v = diag::parse(
        r#"[1, -2, "a", h'01', [_ 1], {_ 1: 2}, 1(2), undefined, simple(16), (_ "a", "b")]"#,
    )
    .unwrap();
    // serde_json: the ordinary representation.
    let j = serde_json::to_string(&v).unwrap();
    // Indefinite-length strings are their chunks joined (§3.2.3).
    assert_eq!(j, r#"[1,-2,"a",[1],[1],{"1":2},[1,2],null,16,"ab"]"#);
    let back: Value = serde_json::from_str(&j).unwrap();
    assert_eq!(
        back.to_string(),
        r#"[1, -2, "a", [1], [1], {"1": 2}, [1, 2], null, 16, "ab"]"#
    );
    let bytes = Value::IndefiniteBytes(vec![vec![1], vec![2]]);
    assert_eq!(serde_json::to_string(&bytes).unwrap(), "[1,2]");
    // bincode (not self-describing: round-trips through a typed shape).
    let t = utilify_cbor::Tagged::new(32, String::from("x"));
    let b = bincode::serialize(&t).unwrap();
    assert_eq!(
        bincode::deserialize::<utilify_cbor::Tagged<String>>(&b).unwrap(),
        t
    );
    // In this crate's format: exact.
    let bytes = utilify_cbor::to_vec(&v).unwrap();
    assert_eq!(bytes, encode(&v));
    assert_eq!(utilify_cbor::from_slice::<Value>(&bytes).unwrap(), v);
}

/// A reserved name with a payload of the wrong shape is an error before
/// anything is written, and the serializer's state does not leak into the
/// next item.
#[cfg(feature = "serde")]
#[test]
fn reserved_names_check_their_payload() {
    use serde::Serialize;
    struct Wrong<T>(&'static str, T);
    impl<T: Serialize> Serialize for Wrong<T> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_newtype_struct(self.0, &self.1)
        }
    }
    fn check<T: Serialize>(w: Wrong<T>) {
        let name = w.0;
        let mut ser = utilify_cbor::Serializer::new(Vec::new());
        assert!(w.serialize(&mut ser).is_err(), "{name}");
        assert!(ser.get_ref().is_empty(), "{name}: {:02x?}", ser.get_ref());
        // The next item is written normally.
        1u8.serialize(&mut ser).unwrap();
        assert_eq!(ser.into_inner(), [0x01], "{name}");
    }
    check(Wrong("$utilify_cbor::Tagged", "not a payload"));
    check(Wrong("$utilify_cbor::Tagged", (1u8, 2u8, 3u8)));
    check(Wrong("$utilify_cbor::Tagged", ("x", 2u8)));
    check(Wrong("$utilify_cbor::Simple", "x"));
    check(Wrong("$utilify_cbor::Simple", 24u8));
    check(Wrong("$utilify_cbor::Undefined", 1u8));
    check(Wrong("$utilify_cbor::Indefinite", true));
    check(Wrong("$utilify_cbor::Indefinite", "x"));
    check(Wrong("$utilify_cbor::IndefiniteText", "a"));
    check(Wrong("$utilify_cbor::IndefiniteText", ["a"]));
    check(Wrong("$utilify_cbor::IndefiniteText", 1u8));
}

/// Hex-float exponents are combined with the digit count before rounding.
#[test]
fn hex_float_exponents_compensate_digits() {
    let a = format!("0x1{}p-120000", "0".repeat(30_000));
    assert_eq!(diag::parse(&a).unwrap().as_f64(), Some(1.0));
    let b = format!("0x0.{}1p120004", "0".repeat(30_000));
    assert_eq!(diag::parse(&b).unwrap().as_f64(), Some(1.0));
}

/// Tag 24 content is checked under the configured limits.
#[test]
fn tag24_follows_the_configured_limits() {
    let inner_len = 64 * 1024 * 1024 + 4;
    let mut inner = vec![0x5a];
    inner.extend_from_slice(&((inner_len - 5) as u32).to_be_bytes());
    inner.resize(inner_len, 0);
    let mut outer = vec![0xd8, 0x18, 0x5a];
    outer.extend_from_slice(&(inner.len() as u32).to_be_bytes());
    outer.extend_from_slice(&inner);
    let opts = DecodeOptions::STRICT.max_item_size(70 << 20);
    assert!(opts.decode(&outer).is_ok());
}

/// Prefixed byte strings reserve nothing from their length.
#[test]
fn prefixed_byte_strings_reserve_nothing() {
    let spaces = format!("h'{}'", " ".repeat(16 << 20));
    let (r, stats) = utilify_alloc_counter::measure(|| diag::parse(&spaces).map(drop));
    r.unwrap();
    assert!(stats.peak < 1 << 16, "{stats:?}");
    let zs = format!("h'{}'", "z".repeat(16 << 20));
    let (r, stats) = utilify_alloc_counter::measure(|| diag::parse(&zs).map(drop));
    assert!(r.is_err());
    assert!(stats.peak < 1 << 16, "{stats:?}");
}
