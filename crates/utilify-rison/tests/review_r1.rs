//! Regression tests for library review round 1: number equality and
//! hashing, JavaScript float formatting (differential fixtures from
//! Node.js), 128-bit integers through the sorted serde path, bytes counted
//! as a nesting level, and bounded allocation in `uri_decode`.

#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use utilify_rison::{Number, Value, uri_decode};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn hash(n: &Number) -> u64 {
    let mut h = DefaultHasher::new();
    n.hash(&mut h);
    h.finish()
}

fn f(x: f64) -> Number {
    Number::from_f64(x).unwrap()
}

#[test]
fn number_equality_is_exact_and_transitive() {
    let two53 = 9_007_199_254_740_992u64;
    // An integral float equals exactly the integer it is.
    assert_eq!(f(two53 as f64), Number::from(two53));
    // It does not equal a neighbour that rounds to it.
    assert_ne!(f(two53 as f64), Number::from(two53 + 1));
    assert_ne!(Number::from(two53), Number::from(two53 + 1));
    assert_ne!(f(0.5), Number::from(0));
    assert_eq!(f(-0.0), Number::from(0));
    assert_eq!(f(-0.0), f(0.0));
    assert_eq!(f(-3.0), Number::from(-3));
    assert_eq!(f(2f64.powi(100)), Number::from(1u128 << 100));
    assert_eq!(f(-(2f64.powi(127))), Number::from(i128::MIN));
    assert_ne!(f(2f64.powi(128)), Number::from(u128::MAX));
    // Hash agrees with equality.
    for (a, b) in [
        (f(two53 as f64), Number::from(two53)),
        (f(-0.0), Number::from(0)),
        (f(0.0), f(-0.0)),
        (f(-3.0), Number::from(-3i8)),
        (f(2f64.powi(100)), Number::from(1u128 << 100)),
    ] {
        assert_eq!(a, b);
        assert_eq!(hash(&a), hash(&b), "{a:?} {b:?}");
    }
    // Every triple in a small set of tricky values is transitive.
    let set = [
        f(two53 as f64),
        Number::from(two53),
        Number::from(two53 + 1),
        f((two53 + 2) as f64),
        Number::from(two53 + 2),
        f(0.0),
        f(-0.0),
        Number::from(0),
        Number::from(u64::MAX),
        f(u64::MAX as f64),
        Number::from(u128::from(u64::MAX) + 1),
    ];
    for a in &set {
        for b in &set {
            for c in &set {
                if a == b && b == c {
                    assert_eq!(a, c, "{a:?} {b:?} {c:?}");
                }
            }
        }
    }
}

/// Node.js `String(x)` for the tie cases a 1M-value differential found
/// (`tools/reference/rison/number-ties.txt`) and 5000 seeded doubles.
#[test]
fn floats_format_like_javascript() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/numbers.json"
    ))
    .unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let cases = doc["cases"].as_array().unwrap();
    assert!(cases.len() > 5600);
    let mut failures = Vec::new();
    for case in cases {
        let hex = case[0].as_str().unwrap();
        let js = case[1].as_str().unwrap().replace('+', "");
        let x = f64::from_bits(u64::from_str_radix(hex, 16).unwrap());
        let ours = f(x).to_string();
        if ours != js {
            failures.push(format!("{hex}: {ours} vs {js}"));
        }
        // And the text decodes back to the same double.
        let back = utilify_rison::decode(&ours).unwrap().as_f64().unwrap();
        assert!(back == x, "{hex}: {ours}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        f(f64::from_bits(0x4312_1b16_0766_d7c1)).to_string(),
        "1274082752050672.2"
    );
}

#[test]
fn wide_integers_are_exact() {
    for text in [
        "340282366920938463463374607431768211455",
        "-170141183460469231731687303715884105728",
        "18446744073709551616",
        "-9223372036854775809",
    ] {
        let v = utilify_rison::decode(text).unwrap();
        assert!(
            v.as_number().unwrap().as_i128().is_some()
                || v.as_number().unwrap().as_u128().is_some()
        );
        assert_eq!(utilify_rison::encode(&v).unwrap(), text);
    }
    // Beyond 128 bits: the nearest float.
    let v = utilify_rison::decode("340282366920938463463374607431768211456").unwrap();
    assert!(v.as_number().unwrap().is_f64());
    assert_eq!(Number::from(u128::MAX).as_u128(), Some(u128::MAX));
    assert_eq!(Number::from(i128::MIN).as_i128(), Some(i128::MIN));
    assert_eq!(Number::from(-1i128).as_i64(), Some(-1));
}

#[cfg(feature = "serde")]
mod serde_paths {
    use utilify_rison::{DecodeOptions, EncodeOptions, ErrorKind, Value};

    #[test]
    fn sorted_serialization_keeps_128_bit_integers() {
        let unsorted = EncodeOptions::SPEC.sort_keys(false);
        assert_eq!(
            utilify_rison::to_string(&u128::MAX).unwrap(),
            "340282366920938463463374607431768211455"
        );
        assert_eq!(
            utilify_rison::to_string_with(&u128::MAX, &unsorted).unwrap(),
            "340282366920938463463374607431768211455"
        );
        assert_eq!(
            utilify_rison::to_string(&(i128::MIN, 1u128 << 64)).unwrap(),
            "!(-170141183460469231731687303715884105728,18446744073709551616)"
        );
        let back: (i128, u128) = utilify_rison::from_str(
            "!(-170141183460469231731687303715884105728,18446744073709551616)",
        )
        .unwrap();
        assert_eq!(back, (i128::MIN, 1u128 << 64));
        // Through Value and from_value.
        let v = utilify_rison::to_value(&u128::MAX).unwrap();
        assert_eq!(utilify_rison::from_value::<u128>(&v).unwrap(), u128::MAX);
        let v: Value = utilify_rison::from_str("340282366920938463463374607431768211455").unwrap();
        assert_eq!(v.as_number().unwrap().as_u128(), Some(u128::MAX));
    }

    #[test]
    fn bytes_count_as_a_nesting_level() {
        #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
        struct S {
            #[serde(with = "serde_bytes")]
            b: Vec<u8>,
        }
        let s = S { b: vec![1, 2] };
        for sort in [true, false] {
            let one = EncodeOptions::SPEC.sort_keys(sort).recursion_limit(1);
            let e = utilify_rison::to_string_with(&s, &one).unwrap_err();
            assert_eq!(
                e.kind(),
                &ErrorKind::DepthLimitExceeded { limit: 1 },
                "sort {sort}"
            );
            let two = EncodeOptions::SPEC.sort_keys(sort).recursion_limit(2);
            let text = utilify_rison::to_string_with(&s, &two).unwrap();
            assert_eq!(text, "(b:!(1,2))");
            // The same limits on the way back.
            let dec = DecodeOptions::SPEC.recursion_limit(2);
            assert_eq!(utilify_rison::from_str_with::<S>(&text, &dec).unwrap(), s);
            let dec = DecodeOptions::SPEC.recursion_limit(1);
            assert!(utilify_rison::from_str_with::<S>(&text, &dec).is_err());
        }
        // A bare byte string is one level.
        let bytes = serde_bytes::Bytes::new(&[7]);
        let zero = EncodeOptions::SPEC.recursion_limit(0);
        assert!(utilify_rison::to_string_with(&bytes, &zero).is_err());
        assert!(utilify_rison::to_value(&bytes).is_ok());
    }
}

#[test]
fn uri_decode_does_not_reserve_from_the_input_length() {
    let mut text = String::from("%");
    text.push_str(&"x".repeat(16 * 1024 * 1024));
    let (r, stats) = utilify_alloc_counter::measure(|| uri_decode(&text).map(|c| c.len()));
    assert_eq!(r.unwrap_err().offset(), Some(0));
    assert!(stats.peak <= 64 * 1024, "{stats:?}");
    // Valid input grows with its output.
    let text = "a+".repeat(1 << 20);
    let (r, stats) = utilify_alloc_counter::measure(|| uri_decode(&text).map(|c| c.len()));
    assert_eq!(r.unwrap(), 2 << 20);
    assert!(stats.peak <= 8 << 20, "{stats:?}");
}

#[test]
fn encode_into_leaves_the_buffer_alone_on_error() {
    let v: Value = "(a:1)".parse().unwrap();
    let mut out = String::from("x");
    let opts = utilify_rison::EncodeOptions::SPEC.form(utilify_rison::Form::ARison);
    assert!(opts.encode_into(&v, &mut out).is_err());
    assert_eq!(out, "x");
}

/// Library review round 2.
mod review_r2 {
    #[cfg(feature = "serde")]
    use utilify_rison::ErrorKind;
    use utilify_rison::{EncodeOptions, Value};

    #[cfg(feature = "serde")]
    #[test]
    fn integers_deserialize_into_floats() {
        assert_eq!(
            utilify_rison::to_string(&1e20f64).unwrap(),
            "100000000000000000000"
        );
        assert_eq!(
            utilify_rison::from_str::<f64>("100000000000000000000").unwrap(),
            1e20
        );
        assert_eq!(utilify_rison::from_str::<f32>("7").unwrap(), 7.0);
        assert_eq!(
            utilify_rison::from_str::<f64>("340282366920938463463374607431768211455").unwrap(),
            u128::MAX as f64
        );
        let v: Value = "100000000000000000000".parse().unwrap();
        assert_eq!(utilify_rison::from_value::<f64>(&v).unwrap(), 1e20);
        assert_eq!(utilify_rison::from_value::<f32>(&v).unwrap(), 1e20f32);
        #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
        struct S {
            name: String,
            f: f64,
            t: (char, ()),
        }
        let s: S = utilify_rison::from_str("(name:x,f:1e20,t:!(x,!n))").unwrap();
        assert_eq!(s.f, 1e20);
        let text = utilify_rison::to_string(&s).unwrap();
        assert_eq!(utilify_rison::from_str::<S>(&text).unwrap(), s);
        assert!(utilify_rison::from_str::<f64>("x").is_err());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn streaming_serialization_honours_max_depth() {
        for sort in [true, false] {
            let opts = EncodeOptions::SPEC.sort_keys(sort).max_depth(0);
            let e = utilify_rison::to_string_with(&[1], &opts).unwrap_err();
            assert_eq!(
                e.kind(),
                &ErrorKind::DepthLimitExceeded { limit: 0 },
                "{sort}"
            );
            let opts = EncodeOptions::SPEC.sort_keys(sort).max_depth(1);
            assert_eq!(utilify_rison::to_string_with(&[1], &opts).unwrap(), "!(1)");
            assert!(utilify_rison::to_string_with(&[[1]], &opts).is_err());
        }
        let mut out = String::new();
        let opts = EncodeOptions::SPEC.max_depth(0);
        let r = serde::Serialize::serialize(
            &[1],
            &mut utilify_rison::Serializer::with_options(&mut out, &opts),
        );
        assert!(r.is_err());
    }

    #[cfg(feature = "serde_json")]
    #[test]
    fn json_conversion_does_not_round_wide_integers() {
        let v: Value = "!(18446744073709551617)".parse().unwrap();
        let e = serde_json::Value::try_from(v).unwrap_err();
        assert_eq!(e.kind(), &ErrorKind::NumberOutOfRange);
        let v: Value = "!(18446744073709551615,-9223372036854775808,1.5)"
            .parse()
            .unwrap();
        assert_eq!(
            serde_json::Value::try_from(v).unwrap(),
            serde_json::json!([u64::MAX, i64::MIN, 1.5])
        );
    }

    #[test]
    fn depth_check_keeps_only_the_ancestry() {
        // 100,000 empty arrays under one array: the pre-check must not
        // queue every sibling.
        let v = Value::from(
            (0..100_000)
                .map(|_| Value::from(Vec::new()))
                .collect::<Vec<_>>(),
        );
        let (r, stats) = utilify_alloc_counter::measure(|| {
            EncodeOptions::SPEC.encode_to_writer(&v, std::io::sink())
        });
        r.unwrap();
        assert!(stats.peak <= 64 * 1024, "{stats:?}");
    }
}
