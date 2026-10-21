//! RFC 8949 §6 with ECMAScript JSON values (feature `utilify-js-json`): the
//! §6.1 and §6.2 examples and review regressions.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_cbor::json::js_json::{self, stringify};
use utilify_cbor::json::{
    DuplicateNames, FromJsonOptions, IntegerRange, KeyConversion, LoneSurrogates, ToJsonOptions,
    from_js_json as from_json, to_js_json as to_json,
};
use utilify_cbor::{DecodeOptions, Error, ErrorKind, TaggedValue, Value, decode, encode};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// §6.1: CBOR to JSON.
#[test]
fn cbor_to_json() {
    let cases = [
        (
            "83 01 20 3bffffffffffffffff",
            "[1,-1,-18446744073709552000]",
        ),
        ("43 010203", "\"AQID\""),
        ("d5 43 fbff00", "\"-_8A\""),
        ("d6 43 fbff00", "\"+/8A\""),
        ("d6 42 fbff", "\"+/8=\""),
        ("d7 43 fbff00", "\"FBFF00\""),
        ("d7 40", "\"\""),
        ("d6 82 41fb d5 41fb", "[\"+w==\",\"-w\"]"), // the innermost hint wins
        ("d6 a1 6161 41fb", "{\"a\":\"+w==\"}"),
        ("c2 49 010000000000000000", "\"AQAAAAAAAAAA\""),
        ("c3 49 010000000000000000", "\"~AQAAAAAAAAAA\""),
        ("c2 01", "1"), // not a bignum: tag ignored
        ("c0 6161", "\"a\""),
        ("f4", "false"),
        ("f5", "true"),
        ("f6", "null"),
        ("f7", "null"),
        ("f0", "null"),
        ("f97e00", "null"),
        ("f9fc00", "null"),
        ("f98000", "0"),
        ("fb3ff199999999999a", "1.1"),
        ("9f 01 7f6161 6162ff ff", "[1,\"ab\"]"),
        ("a2 01 02 41ff 03", "{\"1\":2,\"h'ff'\":3}"),
        ("a1 c0 6161 01", "{\"a\":1}"),
        ("62 225c", "\"\\\"\\\\\""),
    ];
    for (h, want) in cases {
        let v = DecodeOptions::LENIENT.decode(&hex(h)).unwrap();
        assert_eq!(
            stringify(&to_json(&v, &ToJsonOptions::RFC8949).unwrap()),
            want,
            "{h}"
        );
    }
    let v = decode(&hex("a2 01 02 6131 03")).unwrap();
    let e = to_json(&v, &ToJsonOptions::RFC8949).unwrap_err();
    assert_eq!(
        (e.kind(), e.message()),
        (&ErrorKind::DuplicateJsonKey, Some("1"))
    );
    let lw = ToJsonOptions::RFC8949.duplicate_names(DuplicateNames::LastWins);
    assert_eq!(stringify(&to_json(&v, &lw).unwrap()), "{\"1\":3}");
    let v = decode(&hex("a1 01 02")).unwrap();
    assert_eq!(
        to_json(&v, &ToJsonOptions::RFC8949.keys(KeyConversion::Reject)),
        Err(Error::without_offset(ErrorKind::UnsupportedKey))
    );
    let v = decode(&hex("1b0020000000000001")).unwrap();
    assert_eq!(
        to_json(&v, &ToJsonOptions::RFC8949.exact_integers(true)),
        Err(Error::without_offset(ErrorKind::InexactInteger))
    );
    let v = decode(&hex("1b0020000000000000")).unwrap();
    assert!(to_json(&v, &ToJsonOptions::RFC8949.exact_integers(true)).is_ok());
}

/// §6.2: JSON to CBOR.
#[test]
fn json_to_cbor() {
    let conv = |text: &str, opts: &FromJsonOptions| {
        let j = js_json::json_parse(text).unwrap();
        from_json(&j, opts).map(|v| encode(&v))
    };
    let rfc = FromJsonOptions::RFC8949;
    let cases = [
        ("0", "00"),
        ("-1", "20"),
        ("9007199254740991", "1b001fffffffffffff"),
        ("-9007199254740991", "3b001ffffffffffffe"),
        ("9007199254740992", "fa5a000000"),
        ("1.5", "f93e00"),
        ("1.1", "fb3ff199999999999a"),
        ("1e9", "1a3b9aca00"),
        ("-0", "f98000"),
        ("1e400", "f97c00"),
        ("\"a\"", "6161"),
        ("[true, false, null]", "83f5f4f6"),
        ("{\"b\": 1, \"a\": 2, \"1\": 3}", "a3616201616102613103"),
    ];
    for (j, h) in cases {
        assert_eq!(conv(j, &rfc).unwrap(), hex(h), "{j}");
    }
    let u64r = rfc.clone().integers(IntegerRange::U64);
    assert_eq!(
        conv("18446744073709549568", &u64r).unwrap(),
        hex("1bfffffffffffff800")
    );
    assert_eq!(
        conv("-18446744073709551616", &u64r).unwrap(),
        hex("3bffffffffffffffff")
    );
    assert_eq!(
        conv("18446744073709551616", &u64r).unwrap(),
        hex("fa5f800000")
    );
    let i32r = rfc.clone().integers(IntegerRange::I32);
    assert_eq!(conv("2147483648", &i32r).unwrap(), hex("fa4f000000"));
    assert_eq!(conv("-2147483648", &i32r).unwrap(), hex("3a7fffffff"));
    assert_eq!(
        conv("1", &rfc.clone().integers(IntegerRange::None)).unwrap(),
        hex("f93c00")
    );
    assert_eq!(
        conv("\"\\ud800\"", &rfc),
        Err(Error::without_offset(ErrorKind::LoneSurrogate {
            code_unit: 0xd800
        }))
    );
    assert_eq!(
        conv(
            "\"\\ud800\"",
            &rfc.clone().lone_surrogates(LoneSurrogates::Replace)
        )
        .unwrap(),
        hex("63efbfbd")
    );
}

// ------------------------------------------- JSON: replaced lone surrogates

#[test]
fn replaced_surrogates_that_collide_are_rejected() {
    let replace = FromJsonOptions::RFC8949.lone_surrogates(LoneSurrogates::Replace);
    for text in [
        r#"{"\ud800":1,"\ud801":2}"#,
        r#"{"�":1,"\udc00":2}"#,
        r#"[{"\ud800":{"x\udfff":1,"x\ud800":2}}]"#,
    ] {
        let j = js_json::parse(text).unwrap();
        assert!(
            matches!(from_json(&j, &replace), Err(ref e) if matches!(e.kind(), ErrorKind::DuplicateJsonKey)),
            "{text}"
        );
    }
    // No collision: replaced, and decodes strictly.
    let j = js_json::parse(r#"{"\ud800":1,"a":2,"b\ud800":{"\ud800":3}}"#).unwrap();
    let v = from_json(&j, &replace).unwrap();
    assert_eq!(
        v.to_string(),
        "{\"\u{fffd}\": 1, \"a\": 2, \"b\u{fffd}\": {\"\u{fffd}\": 3}}"
    );
    assert_eq!(decode(&encode(&v)).unwrap(), v);
}

// ------------------------------------------------ JSON: tag converter on keys

fn tag6(t: &TaggedValue) -> Option<Value> {
    match t.number {
        6 => Some(Value::from("changed")),
        7 => Some(Value::from(7)),
        _ => None,
    }
}

#[test]
fn tag_converter_applies_to_map_keys() {
    let opts = ToJsonOptions::RFC8949.tag_converter(tag6);
    // {6("old"): 1}
    let v = decode(&[0xa1, 0xc6, 0x63, b'o', b'l', b'd', 0x01]).unwrap();
    assert_eq!(stringify(&to_json(&v, &opts).unwrap()), r#"{"changed":1}"#);
    // {1000(6("old")): 1}: through an unconverted tag.
    let v = decode(&[0xa1, 0xd9, 0x03, 0xe8, 0xc6, 0x63, b'o', b'l', b'd', 0x01]).unwrap();
    assert_eq!(stringify(&to_json(&v, &opts).unwrap()), r#"{"changed":1}"#);
    // A converted non-string key: its JSON text, or an error with Reject.
    let v = decode(&[0xa1, 0xc7, 0x00, 0x01]).unwrap();
    assert_eq!(stringify(&to_json(&v, &opts).unwrap()), r#"{"7":1}"#);
    assert_eq!(
        to_json(&v, &opts.clone().keys(KeyConversion::Reject)),
        Err(Error::without_offset(ErrorKind::UnsupportedKey))
    );
    // Bignum keys go through the converter too.
    fn big(t: &TaggedValue) -> Option<Value> {
        (t.number == 2).then(|| Value::from("big"))
    }
    let v = decode(&[0xa1, 0xc2, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0x01]).unwrap();
    let o = ToJsonOptions::RFC8949.tag_converter(big);
    assert_eq!(stringify(&to_json(&v, &o).unwrap()), r#"{"big":1}"#);
    // Collisions made by the converter: {6("a"): 1, "changed": 2}.
    let v = decode(&[
        0xa2, 0xc6, 0x61, b'a', 0x01, 0x67, b'c', b'h', b'a', b'n', b'g', b'e', b'd', 0x02,
    ])
    .unwrap();
    let e = to_json(&v, &opts).unwrap_err();
    assert_eq!(
        (e.kind(), e.message()),
        (&ErrorKind::DuplicateJsonKey, Some("changed"))
    );
}
