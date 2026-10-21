//! Spec examples and rules from RFC 8949 outside Appendix A.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_cbor::{
    Conformance, DecodeOptions, EncodeOptions, Error, ErrorKind, Map, TaggedValue as Tagged, Value,
    check_well_formed, decode, encode,
};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Appendix F.1: every example that is not well-formed, by kind.
#[test]
fn appendix_f_not_well_formed() {
    let eof = [
        // End of input in a head
        "18",
        "19",
        "1a",
        "1b",
        "1901",
        "1a0102",
        "1b01020304050607",
        "38",
        "58",
        "78",
        "98",
        "9a01ff00",
        "b8",
        "d8",
        "f8",
        "f900",
        "fa0000",
        "fb000000",
        // Definite-length strings with short data
        "41",
        "61",
        "5affffffff00",
        "5bffffffffffffffff010203",
        "7affffffff00",
        "7b7fffffffffffffff010203",
        // Definite-length maps and arrays not closed with enough items
        "81",
        "818181818181818181",
        "8200",
        "a1",
        "a20102",
        "a100",
        "a2000000",
        // Tag number not followed by tag content
        "c0",
        // Indefinite-length strings not closed by a "break" stop code
        "5f4100",
        "7f6100",
        // Indefinite-length maps and arrays not closed by a "break" stop code
        "9f",
        "9f0102",
        "bf",
        "bf01020102",
        "819f",
        "9f8000",
        "9f9f9f9f9fffffffff",
        "9f819f819f9fffffff",
    ];
    for h in eof {
        let e = check_well_formed(&hex(h)).unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::UnexpectedEof), "{h}: {e:?}");
    }
    let reserved = [
        "1c", "1d", "1e", "3c", "3d", "3e", "5c", "5d", "5e", "7c", "7d", "7e", "9c", "9d", "9e",
        "bc", "bd", "be", "dc", "dd", "de", "fc", "fd", "fe",
    ];
    for h in reserved {
        let b = hex(h);
        assert_eq!(
            check_well_formed(&b),
            Err(Error::new(
                ErrorKind::ReservedAdditionalInfo { byte: b[0] },
                0
            )),
            "{h}"
        );
    }
    for (h, v) in [("f800", 0), ("f801", 1), ("f818", 24), ("f81f", 31)] {
        assert_eq!(
            check_well_formed(&hex(h)),
            Err(Error::new(ErrorKind::InvalidSimpleEncoding { value: v }, 0)),
            "{h}"
        );
    }
    let chunks = [
        "5f00ff",
        "5f21ff",
        "5f6100ff",
        "5f80ff",
        "5fa0ff",
        "5fc000ff",
        "5fe0ff",
        "7f4100ff",
        "5f5f4100ffff",
        "7f7f6100ffff",
    ];
    for h in chunks {
        assert_eq!(
            check_well_formed(&hex(h)),
            Err(Error::new(ErrorKind::InvalidChunk, 1)),
            "{h}"
        );
    }
    let breaks = [
        ("ff", 0),
        ("81ff", 1),
        ("8200ff", 2),
        ("a1ff", 1),
        ("a1ff00", 1),
        ("a100ff", 2),
        ("a20000ff", 3),
        ("9f81ff", 2),
        ("9f829f819f9fffffffff", 9),
    ];
    for (h, at) in breaks {
        assert_eq!(
            check_well_formed(&hex(h)),
            Err(Error::new(ErrorKind::UnexpectedBreak, at)),
            "{h}"
        );
    }
    assert_eq!(
        check_well_formed(&hex("bf00ff")),
        Err(Error::new(ErrorKind::MissingMapValue, 2))
    );
    assert_eq!(
        check_well_formed(&hex("bf000000ff")),
        Err(Error::new(ErrorKind::MissingMapValue, 4))
    );
    for (h, major) in [("1f", 0), ("3f", 1), ("df", 6)] {
        assert_eq!(
            check_well_formed(&hex(h)),
            Err(Error::new(ErrorKind::InvalidIndefiniteLength { major }, 0)),
            "{h}"
        );
    }
    // Too much data (Appendix F, kind 1).
    assert_eq!(
        decode(&hex("0000")),
        Err(Error::new(ErrorKind::TrailingData, 1))
    );
    assert_eq!(
        DecodeOptions::STRICT.decode_prefix(&hex("0000")).unwrap(),
        (Value::from(0), 1)
    );
}

/// §4.1 and §4.2.1: shortest floats.
#[test]
fn preferred_floats() {
    for (x, h) in [
        (5.5, "f94580"),
        (5555.5, "fa45ad9c00"),
        (1.5, "f93e00"),
        (1000000.5, "fa49742408"),
    ] {
        assert_eq!(encode(&Value::from(x)), hex(h), "{x}");
    }
    // NaN payloads: shorter only if zero-padding restores the value.
    let nan_payload = f64::from_bits(0x7ff8_0000_0000_0001);
    assert_eq!(
        encode(&Value::Float(nan_payload)),
        hex("fb7ff8000000000001")
    );
    assert_eq!(
        encode(&Value::Float(f64::from_bits(0x7ff4_0000_0000_0000))),
        hex("f97d00")
    );
    assert_eq!(
        encode(&Value::Float(f64::from_bits(0x7ff0_0000_2000_0000))),
        hex("fa7f800001")
    );
    // §4.2.2: a single NaN encoding on request.
    assert_eq!(
        EncodeOptions::DETERMINISTIC
            .canonical_nan(true)
            .encode(&Value::Float(nan_payload)),
        hex("f97e00")
    );
    // Infinity selects binary16 (§4.2.1).
    assert_eq!(encode(&Value::from(f64::NEG_INFINITY)), hex("f9fc00"));
}

/// §4.2.1 and §4.2.3: the two key orders, with the RFC's example keys.
#[test]
fn deterministic_key_orders() {
    let keys = || {
        vec![
            Value::from(10),
            Value::from(100),
            Value::from(-1),
            Value::from("z"),
            Value::from("aa"),
            Value::from(vec![Value::from(100)]),
            Value::from(vec![Value::from(-1)]),
            Value::from(false),
        ]
    };
    let mut shuffled = keys();
    shuffled.reverse();
    shuffled.swap(1, 5);
    let map: Map = shuffled.into_iter().map(|k| (k, Value::Null)).collect();
    let v = Value::Map(map);

    let core = decode(&EncodeOptions::DETERMINISTIC.encode(&v)).unwrap();
    let got: Vec<Value> = core
        .as_map()
        .unwrap()
        .iter()
        .map(|(k, _)| k.clone())
        .collect();
    assert_eq!(got, keys());

    let lf = decode(&EncodeOptions::LENGTH_FIRST_DETERMINISTIC.encode(&v)).unwrap();
    let got: Vec<String> = lf
        .as_map()
        .unwrap()
        .iter()
        .map(|(k, _)| k.to_string())
        .collect();
    assert_eq!(
        got,
        [
            "10", "-1", "false", "100", "\"z\"", "[-1]", "\"aa\"", "[100]"
        ]
    );

    // Decoders that require the order reject the other one.
    let core_bytes = EncodeOptions::DETERMINISTIC.encode(&v);
    let lf_bytes = EncodeOptions::LENGTH_FIRST_DETERMINISTIC.encode(&v);
    assert!(DecodeOptions::DETERMINISTIC.decode(&core_bytes).is_ok());
    assert!(matches!(
        DecodeOptions::DETERMINISTIC.decode(&lf_bytes),
        Err(ref e) if matches!(e.kind(), ErrorKind::UnsortedMapKeys)
    ));
    let lf_opts = DecodeOptions::STRICT.require(Conformance::LengthFirstDeterministic);
    assert!(lf_opts.decode(&lf_bytes).is_ok());
    assert!(matches!(
        lf_opts.decode(&core_bytes),
        Err(ref e) if matches!(e.kind(), ErrorKind::UnsortedMapKeys)
    ));
}

/// §4.2.1: what deterministic decoding rejects.
#[test]
fn deterministic_requirements() {
    let det = DecodeOptions::DETERMINISTIC;
    for (h, what) in [
        ("1817", "argument not in its shortest form"),
        ("190017", "argument not in its shortest form"),
        ("1a0000ffff", "argument not in its shortest form"),
        ("1b00000000ffffffff", "argument not in its shortest form"),
        ("5801ff", "argument not in its shortest form"),
        ("d81701", "argument not in its shortest form"),
        ("fa3fc00000", "float not in its shortest form"),
        ("fb3ff8000000000000", "float not in its shortest form"),
        ("5fff", "indefinite length"),
        ("9fff", "indefinite length"),
        ("c24101", "bignum that fits a basic integer"),
        ("c249000100000000000000", "bignum with leading zero bytes"),
    ] {
        match det.decode(&hex(h)) {
            Err(e) => match e.kind() {
                ErrorKind::NotPreferred { reason } => assert_eq!(*reason, what, "{h}"),
                other => panic!("{h}: {other:?}"),
            },
            other => panic!("{h}: {other:?}"),
        }
    }
    assert!(det.decode(&hex("c249010000000000000000")).is_ok());
    assert!(det.decode(&hex("fa47c35000")).is_ok());
    // Preferred serialization allows indefinite lengths.
    assert!(
        DecodeOptions::STRICT
            .require(Conformance::Preferred)
            .decode(&hex("9f01ff"))
            .is_ok()
    );
    // Deterministic encoding makes them definite.
    let v = decode(&hex("bf61610161629f0203ffff")).unwrap();
    assert_eq!(
        EncodeOptions::DETERMINISTIC.encode(&v),
        hex("a26161016162820203")
    );
    let v = decode(&hex("5f42010243030405ff")).unwrap();
    assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), hex("450102030405"));
}

/// §3.4.3: bignums in preferred serialization.
#[test]
fn bignum_preferred_serialization() {
    let tagged = |n, b: &[u8]| Value::Tag(Tagged::new(n, b.to_vec()));
    assert_eq!(encode(&tagged(2, &[0, 0, 1])), hex("01"));
    assert_eq!(encode(&tagged(2, &[])), hex("00"));
    assert_eq!(encode(&tagged(3, &[0xff; 8])), hex("3bffffffffffffffff"));
    assert_eq!(
        encode(&tagged(2, &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0])),
        hex("c249010000000000000000")
    );
    assert_eq!(
        EncodeOptions::PREFERRED
            .preferred_bignums(false)
            .encode(&tagged(2, &[1])),
        hex("c24101")
    );
    assert_eq!(
        Value::from_big_integer(true, &[1, 0, 0, 0, 0, 0, 0, 0, 0]),
        Value::Negative(u64::MAX)
    );
    assert_eq!(
        Value::from_big_integer(true, &[1, 0, 0, 0, 0, 0, 0, 0, 1]),
        tagged(3, &[1, 0, 0, 0, 0, 0, 0, 0, 0])
    );
}

/// §3.4 / §5.3.2: tag validity for the RFC 8949 tags.
#[test]
fn tag_validity() {
    let t = |n: u64, v: Value| encode(&Value::Tag(Tagged::new(n, v)));
    let text = |n: u64, s: &str| t(n, Value::from(s));
    let mut valid = vec![
        text(0, "2013-03-21T20:04:00Z"),
        text(0, "1985-04-12T23:20:50.52+05:00"),
        text(0, "1990-12-31T23:59:60Z"),
        text(0, "2000-02-29T00:00:00-00:00"),
        text(32, "http://www.example.com"),
        text(32, "./a/b?c=d"),
        text(32, "mailto:a@b.org"),
        text(32, "http://[::1]:8080/path#frag"),
        text(32, "http://[v1.x]/"),
        text(32, "urn:isbn:0451450523"),
        text(32, "//user:pw@host:80/p%20q"),
        text(32, ""),
        text(32, "#"),
        text(33, "ABCD"),
        text(33, "AB-_"),
        text(33, "AQ"),
        text(33, ""),
        text(34, "ABCD"),
        text(34, "AQ=="),
        text(34, "AB+/"),
        text(34, ""),
        text(35, "^a+$"),
        text(36, "MIME-Version: 1.0\r\n\r\n"),
        text(21, "anything"),
    ];
    valid.extend(
        [
            "c11a514b67b0",
            "c13a514b67af",
            "c1f97c00",
            "c240",
            "c35f41014102ff",
            "c482211a00006ab3",
            "c5822003",
            "c58220c24101",
            "d5f5",
            "d6f5",
            "d7f5",
            "d818456449455446",
            "d9d9f700",
        ]
        .into_iter()
        .map(hex),
    );
    for b in valid {
        assert!(decode(&b).is_ok(), "{b:02x?}: {:?}", decode(&b));
    }
    let mut invalid = vec![
        (text(0, "2013-03-21"), 0),
        (text(0, "2013-03-21t20:04:00Z"), 0),
        (text(0, "2013-03-21T20:04:00z"), 0),
        (text(0, "2013-02-30T20:04:00Z"), 0),
        (text(0, "2013-03-21T24:00:00Z"), 0),
        (text(0, "2013-03-21T20:04:00"), 0),
        (text(0, "2013-03-21T20:04:00.Z"), 0),
        (text(0, "2013-03-21T20:04:00+0500"), 0),
        (text(0, "yesterday"), 0),
        (text(32, ":/"), 32),
        (text(32, "a b"), 32),
        (text(32, "http://[::1"), 32),
        (text(32, "http://[1::2::3]/"), 32),
        (text(32, "1a:b"), 32),
        (text(32, "http://h:p/"), 32),
        (text(32, "%zz"), 32),
        (text(32, "http://ex\u{e4}mple.org/"), 32),
        (text(33, "===="), 33),
        (text(33, "AB=="), 33),
        (text(33, "A"), 33),
        (text(33, "AB"), 33),
        (text(33, "AB+/"), 33),
        (text(34, "ABC"), 34),
        (text(34, "AB=="), 34),
        (text(34, "AB-_"), 34),
        (text(34, "A==="), 34),
    ];
    invalid.extend(
        [
            ("c001", 0),
            ("c1626162", 1),
            ("c1f6", 1),
            ("c201", 2),
            ("c36161", 3),
            ("c48101", 4),
            ("c482f601", 4),
            ("c483010203", 4),
            ("c482f9000001", 4),
            ("c58201f6", 5),
            ("d81801", 24),
            ("d8184181", 24),
            ("d818420000", 24),
            ("d82001", 32),
            ("d82101", 33),
            ("d82201", 34),
            ("d82301", 35),
            ("d82401", 36),
            ("d9ffff00", 65535),
            ("daffffffff00", 4294967295),
            ("dbffffffffffffffff00", u64::MAX),
        ]
        .into_iter()
        .map(|(h, n)| (hex(h), n)),
    );
    for (b, tag) in invalid {
        match decode(&b) {
            Err(e) => match (e.kind(), e.offset()) {
                (ErrorKind::InvalidTagContent { tag: got, .. }, Some(0)) => {
                    assert_eq!(*got, tag, "{b:02x?}")
                }
                other => panic!("{b:02x?}: {other:?}"),
            },
            other => panic!("{b:02x?}: {other:?}"),
        }
        // Without tag validation they decode.
        assert!(DecodeOptions::LENIENT.decode(&b).is_ok(), "{b:02x?}");
    }
}

/// §5.3.1 and §5.6.1: duplicate keys, and which keys are equal.
#[test]
fn duplicate_keys() {
    let dup = [
        "a2616101616102",                    // "a" twice
        "a2f90000 01 f98000 02",             // 0.0 and -0.0 are equal keys
        "a2f97e00 01 fb7ff8000000000000 02", // NaN with equal zero-extended significands
        "a2 7f6161ff 01 6161 02",            // (_ "a") and "a"
        "a2 a201020304 01 a203040102 02",    // maps equal regardless of order
        "a2 f93c00 01 fa3f800000 02",        // 1.0 in two widths
        "a2 a0 01 bfff 02",                  // {} and {_ } (found by proptest)
        "a2 80 01 9fff 02",
    ];
    for h in dup {
        assert!(
            matches!(decode(&hex(h)), Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateMapKey)),
            "{h}"
        );
        assert!(DecodeOptions::LENIENT.decode(&hex(h)).is_ok(), "{h}");
    }
    let distinct = [
        "a2 01 01 f93c00 02",     // 1 and 1.0
        "a2 4161 01 6161 02",     // h'61' and "a"
        "a2 6161 01 c16161 02",   // "a" and 1("a") (tag not validated? it is: 1 needs a number)
        "a2 f97e00 01 f97e01 02", // different NaN payloads
        "a2 e0 01 02 02",         // simple(0) and 2
    ];
    for h in distinct {
        let r = DecodeOptions::STRICT.validate_tags(false).decode(&hex(h));
        assert!(r.is_ok(), "{h}: {r:?}");
    }
    assert_eq!(
        decode(&hex("a3 01 01 02 02 01 03")),
        Err(Error::new(ErrorKind::DuplicateMapKey, 5))
    );
}

#[test]
fn invalid_utf8_is_rejected() {
    // §5.2: "0x62c0ae" does not contain valid UTF-8.
    assert_eq!(
        decode(&hex("62c0ae")),
        Err(Error::new(ErrorKind::InvalidUtf8, 0))
    );
    // Each chunk of an indefinite-length text string must be valid on its own.
    assert_eq!(
        decode(&hex("7f 61c3 61bc ff")),
        Err(Error::new(ErrorKind::InvalidUtf8, 1))
    );
    // Surrogates encoded in UTF-8 are not valid.
    assert_eq!(
        decode(&hex("63eda080")),
        Err(Error::new(ErrorKind::InvalidUtf8, 0))
    );
}

#[test]
fn depth_limit() {
    let mut bytes = vec![0x81; 10];
    bytes.push(0x00);
    assert!(DecodeOptions::STRICT.max_depth(10).decode(&bytes).is_ok());
    assert_eq!(
        DecodeOptions::STRICT.max_depth(9).decode(&bytes),
        Err(Error::new(ErrorKind::DepthLimitExceeded { limit: 9 }, 9))
    );
    // Tags count too; empty containers count.
    assert!(
        DecodeOptions::STRICT
            .max_depth(1)
            .decode(&hex("8180"))
            .is_err()
    );
    assert!(
        DecodeOptions::STRICT
            .max_depth(1)
            .decode(&hex("c0c0"))
            .is_err()
    );
    assert!(
        DecodeOptions::STRICT
            .max_depth(0)
            .decode(&hex("80"))
            .is_err()
    );
    assert!(
        DecodeOptions::STRICT
            .max_depth(0)
            .decode(&hex("00"))
            .is_ok()
    );
}

#[test]
fn diagnostic_notation() {
    for (h, d) in [
        ("5fff", "''_"),
        ("7fff", "\"\"_"),
        ("5f40ff", "(_ h'')"),
        ("bfff", "{_ }"),
        ("c1c2 40", "1(2(h''))"),
        ("f8 20", "simple(32)"),
        ("fb0000000000000001", "5.0e-324"),
        ("fb4415af1d78b58c40", "100000000000000000000.0"),
        ("fb4415af1d78b58c41", "100000000000000020000.0"),
        ("fb44b52d02c7e14af6", "1.0e+23"),
        ("fbc415af1d78b58c40", "-100000000000000000000.0"),
        ("6401 1f7f22", "\"\\u0001\\u001f\u{7f}\\\"\""),
        ("61 0a", "\"\\n\""),
        ("a1 8101 a0", "{[1]: {}}"),
    ] {
        assert_eq!(
            DecodeOptions::LENIENT
                .decode(&hex(h))
                .unwrap()
                .to_diagnostic(),
            d,
            "{h}"
        );
    }
}

#[test]
fn sequences() {
    // RFC 8742 CBOR sequences.
    let seq = DecodeOptions::STRICT
        .decode_sequence(&hex("01 6161 80"))
        .unwrap();
    assert_eq!(
        seq,
        vec![
            Value::from(1),
            Value::from("a"),
            Value::from(Vec::<Value>::new())
        ]
    );
    assert_eq!(DecodeOptions::STRICT.decode_sequence(&[]).unwrap(), vec![]);
    assert!(
        DecodeOptions::STRICT
            .decode_sequence(&hex("01 82"))
            .is_err()
    );
}
