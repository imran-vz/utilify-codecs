//! Regression tests for issues found in review.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_cbor::{
    DecodeOptions, EncodeOptions, Error, ErrorKind, Map, TaggedValue as Tagged, Value, decode,
    encode,
};

// ---------------------------------------------------------------- allocation

/// 256 nested arrays (or maps) claiming 2^32-1 items each, in 64 KiB: fails
/// with `UnexpectedEof` without reserving memory per claimed item.
#[test]
fn hostile_length_headers_fail_cheaply() {
    for head in [0x9a, 0xba] {
        let mut input = [head, 0xff, 0xff, 0xff, 0xff].repeat(256);
        input.resize(64 * 1024, 0x00);
        let r = DecodeOptions::LENIENT.decode(&input);
        assert!(
            matches!(r, Err(ref e) if matches!(e.kind(), ErrorKind::UnexpectedEof)),
            "{head:#x}: {r:?}"
        );
    }
    // Strings with hostile lengths, definite and as chunks.
    for input in [
        &[0x5a, 0xff, 0xff, 0xff, 0xff, 0x00][..],
        &[0x7b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00],
        &[0x5f, 0x5a, 0xff, 0xff, 0xff, 0xff, 0x00],
        &[0x7f, 0x7a, 0xff, 0xff, 0xff, 0xff, 0x00],
    ] {
        assert!(
            matches!(decode(input), Err(ref e) if matches!(e.kind(), ErrorKind::UnexpectedEof))
        );
    }
}

// --------------------------------------------- bignum keys (RFC 8949 §3.4.3)

fn bignum(tag: u64, bytes: &[u8]) -> Value {
    Value::Tag(Tagged::new(tag, Value::Bytes(bytes.to_vec())))
}

/// The strict decoder understands tags 2 and 3, so it compares keys in the
/// extended generic data model, where a bignum equals the basic integer of
/// the same value (§3.4.3) and leading zeros do not matter.
#[test]
fn bignum_keys_equal_to_integers_are_duplicates() {
    let cases: [&[u8]; 5] = [
        // {1: 0, 2(h'01'): 1}
        &[0xa2, 0x01, 0x00, 0xc2, 0x41, 0x01, 0x01],
        // {2(h'01'): 0, 2(h'0001'): 1}
        &[0xa2, 0xc2, 0x41, 0x01, 0x00, 0xc2, 0x42, 0x00, 0x01, 0x01],
        // {-1: 0, 3(h''): 1}
        &[0xa2, 0x20, 0x00, 0xc3, 0x40, 0x01],
        // {2(h'010000000000000000'): 0, 2(h'00010000000000000000'): 1}
        &[
            0xa2, 0xc2, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0xc2, 0x4a, 0, 1, 0, 0, 0, 0, 0, 0,
            0, 0, 0x01,
        ],
        // {[0]: 0, [2(h'')]: 1}: inside other keys too
        &[0xa2, 0x81, 0x00, 0x00, 0x81, 0xc2, 0x40, 0x01],
    ];
    for c in cases {
        assert!(
            matches!(decode(c), Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateMapKey)),
            "{c:02x?}"
        );
        // Without tag processing, the basic generic data model applies
        // (§5.6.1): the keys are distinct.
        let basic = DecodeOptions::STRICT.validate_tags(false);
        assert!(basic.decode(c).is_ok(), "{c:02x?}");
    }
    // Different values stay distinct: {1: 0, 2(h'02'): 1, 3(h'01'): 2}.
    assert!(
        decode(&[
            0xa3, 0x01, 0x00, 0xc2, 0x41, 0x02, 0x01, 0xc3, 0x41, 0x01, 0x02
        ])
        .is_ok()
    );
}

/// Whatever the strict decoder accepts, deterministic encoding gives
/// strictly decodable output (the reviewer's counterexample).
#[test]
fn strict_input_stays_valid_after_deterministic_encoding() {
    let input = [0xa2, 0x01, 0x00, 0xc2, 0x41, 0x01, 0x01];
    let v = DecodeOptions::LENIENT.decode(&input).unwrap();
    assert_eq!(
        EncodeOptions::DETERMINISTIC.encode(&v),
        [0xa2, 0x01, 0x00, 0x01, 0x01]
    );
    assert!(decode(&input).is_err());
}

#[test]
fn encode_checked_reports_keys_merged_by_rewriting() {
    let mut m = Map::new();
    m.push(1, 0);
    m.push(bignum(2, &[1]), 1);
    let v = Value::Map(m);
    for opts in [EncodeOptions::PREFERRED, EncodeOptions::DETERMINISTIC] {
        assert_eq!(
            opts.encode_checked(&v),
            Err(Error::new(ErrorKind::DuplicateMapKey, 3))
        );
    }
    // Kept as bignums, the keys are still equal in the extended data model
    // (which a strict decoder applies), so the check fails as well.
    let kept = EncodeOptions::PREFERRED.preferred_bignums(false);
    assert_eq!(
        kept.encode_checked(&v),
        Err(Error::new(ErrorKind::DuplicateMapKey, 3))
    );

    // Leading zeros.
    let mut m = Map::new();
    m.push(bignum(3, &[1; 9]), 0);
    m.push(bignum(3, &[0, 1, 1, 1, 1, 1, 1, 1, 1, 1]), 1);
    assert!(matches!(
        EncodeOptions::DETERMINISTIC.encode_checked(&Value::Map(m)),
        Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateMapKey)
    ));

    // NaN payloads merged by canonical_nan.
    let mut m = Map::new();
    m.push(f64::from_bits(0x7ff8_0000_0000_0001), 0);
    m.push(f64::from_bits(0x7ff8_0000_0000_0002), 1);
    let v = Value::Map(m);
    assert!(EncodeOptions::DETERMINISTIC.encode_checked(&v).is_ok());
    assert!(matches!(
        EncodeOptions::DETERMINISTIC
            .canonical_nan(true)
            .encode_checked(&v),
        Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateMapKey)
    ));

    // Valid maps pass, nested ones included.
    let mut inner = Map::new();
    inner.push("a", 1);
    inner.push(bignum(2, &[1; 9]), 2);
    let mut outer = Map::new();
    outer.push(Value::Map(inner), 0);
    outer.push(2, 1);
    let v = Value::Map(outer);
    assert_eq!(
        EncodeOptions::DETERMINISTIC.encode_checked(&v).unwrap(),
        EncodeOptions::DETERMINISTIC.encode(&v)
    );
}

// ---------------------------------------------- tag 0 leap seconds (RFC 3339)

fn tag0(s: &str) -> Result<Value, Error> {
    let mut bytes = vec![0xc0, 0x78, s.len() as u8];
    bytes.extend_from_slice(s.as_bytes());
    decode(&bytes)
}

#[test]
fn tag0_leap_seconds_only_at_the_end_of_a_utc_month() {
    for ok in [
        // RFC 3339 §5.8 examples.
        "1990-12-31T23:59:60Z",
        "1990-12-31T15:59:60-08:00",
        "2016-12-31T23:59:60.5Z",
        "2015-06-30T23:59:60Z",
        // End of any month (ITU-R TF.460), through offsets across days,
        // months and years.
        "2013-03-31T23:59:60Z",
        "2012-07-01T00:59:60+01:00",
        "2013-01-01T05:29:60+05:30",
        "2012-02-29T23:59:60Z",
        "2016-02-29T23:59:60-00:00",
        "1999-12-31T00:00:60-23:59",
    ] {
        assert!(tag0(ok).is_ok(), "{ok}");
    }
    for bad in [
        "2013-03-21T20:04:60Z",
        "1990-12-31T23:58:60Z",
        "1990-12-31T22:59:60Z",
        "1990-12-31T23:59:60+01:00",
        "2012-02-28T23:59:60Z",
        "1990-12-30T23:59:60Z",
        "2012-07-01T00:59:60+02:00",
        "1990-12-31T23:59:61Z",
    ] {
        assert!(
            matches!(tag0(bad), Err(ref e) if matches!(e.kind(), ErrorKind::InvalidTagContent { tag: 0, .. })),
            "{bad}"
        );
    }
}

// ---------------------------------------------------------------- round 2

/// `to_definite` changes length encodings only: bignums are not rewritten,
/// so keys that are distinct in the basic data model stay distinct.
#[test]
fn to_definite_keeps_bignums() {
    // {1: 0, 2(h'01'): 1}, valid in the basic generic data model (§5.6.1).
    let input = [0xa2, 0x01, 0x00, 0xc2, 0x41, 0x01, 0x01];
    let basic = DecodeOptions::STRICT.validate_tags(false);
    let v = basic.decode(&input).unwrap();
    let d = v.to_definite();
    assert_eq!(d, v);
    let kept = EncodeOptions::PREFERRED.preferred_bignums(false);
    assert_eq!(basic.decode(&kept.encode(&d)).unwrap(), v);

    // {_ 2(h'0001'): 0, 2(_ h'01'): 1}: only the lengths change.
    let input = [
        0xbf, 0xc2, 0x42, 0x00, 0x01, 0x00, 0xc2, 0x5f, 0x41, 0x01, 0xff, 0x01, 0xff,
    ];
    let v = basic.decode(&input).unwrap();
    assert_eq!(
        kept.encode(&v.to_definite()),
        [0xa2, 0xc2, 0x42, 0x00, 0x01, 0x00, 0xc2, 0x41, 0x01, 0x01]
    );
}

/// Preferred input that strict decoding accepts round-trips exactly, bignums
/// with indefinite-length content included.
#[test]
fn preferred_bignums_keep_their_chunks() {
    let preferred = DecodeOptions::STRICT.require(utilify_cbor::Conformance::Preferred);
    // 2(_ h'010000000000000000'), and the same split over two chunks.
    for input in [
        &[0xc2, 0x5f, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xff][..],
        &[0xc2, 0x5f, 0x41, 1, 0x48, 0, 0, 0, 0, 0, 0, 0, 0, 0xff],
        &[0xc3, 0x5f, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xff],
    ] {
        let v = preferred.decode(input).unwrap();
        assert_eq!(encode(&v), input);
        let mut definite = vec![input[0], 0x49, 1];
        definite.extend([0; 8]);
        assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), definite);
    }
    // Non-preferred bignums are still rewritten: 2(_ h'00', h'01') is 1.
    let v = DecodeOptions::STRICT
        .decode(&[0xc2, 0x5f, 0x41, 0, 0x41, 1, 0xff])
        .unwrap();
    assert_eq!(encode(&v), [0x01]);
}

/// Tags 4 and 5 are not compared by numeric value (documented; §4.2.2):
/// {4([0, 1]): 0, 4([-1, 10]): 1, 1: 2} has three distinct keys.
#[test]
fn decimal_fraction_keys_are_not_numeric() {
    let input = [
        0xa3, 0xc4, 0x82, 0x00, 0x01, 0x00, 0xc4, 0x82, 0x20, 0x0a, 0x01, 0x01, 0x02,
    ];
    let v = decode(&input).unwrap();
    assert_eq!(encode(&v), input);
}

/// v0 = null, vn = {0: 0, v(n-1): 0}, nested 256k levels deep (1 MB).
fn nested_keys() -> (Value, Vec<u8>) {
    let n = 256_000;
    let mut bytes = [0xa2, 0x00, 0x00].repeat(n);
    bytes.push(0xf6);
    bytes.extend(std::iter::repeat_n(0x00, n));
    let v = DecodeOptions::STRICT
        .max_depth(usize::MAX)
        .decode(&bytes)
        .unwrap();
    (v, bytes)
}

/// Deterministic encoding of map keys that hold multi-entry maps, nested
/// deep. That the work is linear is checked by counting it, in the unit
/// test `encode::tests::nested_key_work_is_linear`.
#[test]
fn deterministic_encoding_of_nested_keys() {
    let (v, bytes) = nested_keys();
    for opts in [
        EncodeOptions::DETERMINISTIC,
        EncodeOptions::LENGTH_FIRST_DETERMINISTIC,
    ] {
        assert_eq!(opts.encode(&v), bytes);
    }
}

/// Timing for the case above (machine-dependent, so not run by default:
/// `cargo test -- --ignored`). Copying each key into every enclosing key,
/// as an earlier version did, took about 90 times as long as preferred
/// encoding here; it now takes 10 to 20 times as long (sorting has a cost).
#[test]
#[ignore = "timing"]
fn deterministic_encoding_of_nested_keys_timing() {
    use std::time::{Duration, Instant};
    let (v, _) = nested_keys();
    let time = |e: &EncodeOptions| {
        (0..3)
            .map(|_| {
                let t = Instant::now();
                let out = e.encode(&v);
                let d = t.elapsed();
                drop(out);
                d
            })
            .min()
            .unwrap()
    };
    let det = time(&EncodeOptions::DETERMINISTIC);
    let pref = time(&EncodeOptions::PREFERRED);
    eprintln!("deterministic {det:?}, preferred {pref:?}");
    assert!(
        det < pref * 40 + Duration::from_millis(50),
        "deterministic {det:?}, preferred {pref:?}"
    );
}
