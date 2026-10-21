//! MessagePack ⇄ JSON conversion and its options.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json as js;
use utilify_msgpack::{
    BinaryRepr, ConvertErrorKind, DEFAULT_MAX_KEY_TEXT, DecodeOptions, DuplicateKeys, Error,
    Extension, ExtensionRepr, FromJsonOptions, IntegerRepr, KeyOrder, Map, MapKeyRepr,
    NonFiniteRepr, Str, Timestamp, TimestampRepr, ToJsonOptions, Value, decode, encode, from_json,
    json_to_msgpack, msgpack_to_json, msgpack_to_json_with, to_json, to_json_with,
};

fn j(v: &Value, o: &ToJsonOptions) -> String {
    js::stringify(&to_json(v, o).unwrap())
}

fn kind(v: &Value, o: &ToJsonOptions) -> (ConvertErrorKind, String) {
    let e = to_json(v, o).unwrap_err();
    (e.kind().clone(), e.path().to_string())
}

#[test]
fn round_trip_text() {
    for text in [
        "null",
        "true",
        "[1,-1,0.5,\"x\",{}]",
        r#"{"a":{"b":[1,{"c":null}]},"2":3,"1":"x"}"#,
        "9007199254740993",
        "18446744073709551615",
        "-9223372036854775808",
        "1e300",
        r#""😀é""#,
    ] {
        let bytes = json_to_msgpack(text).unwrap();
        let back = msgpack_to_json(&bytes).unwrap();
        assert_eq!(
            js::parse(&back).unwrap(),
            js::parse(text).unwrap(),
            "{text}"
        );
    }
    assert_eq!(json_to_msgpack("[1,2]").unwrap(), [0x92, 1, 2]);
    assert!(matches!(json_to_msgpack("[1,"), Err(Error::Json(_))));
    assert!(matches!(msgpack_to_json(&[0xc1]), Err(Error::Decode(_))));
}

#[test]
fn numbers_from_json() {
    let o = FromJsonOptions::new();
    let conv = |t: &str| from_json(&js::parse(t).unwrap(), &o).unwrap();
    assert_eq!(conv("1"), Value::from(1));
    assert_eq!(conv("1.0"), Value::from(1));
    assert_eq!(conv("-0"), Value::Float(-0.0));
    assert_eq!(conv("1.5"), Value::Float(1.5));
    assert_eq!(
        conv("18446744073709551615"),
        Value::Float(18446744073709551616.0)
    ); // 2^64 as a double
    assert_eq!(
        conv("18446744073709549568"),
        Value::from(18446744073709549568u64)
    );
    assert_eq!(conv("-9223372036854775808"), Value::from(i64::MIN));
    assert_eq!(
        conv("-9223372036854777856"),
        Value::Float(-9223372036854777856.0)
    );
    assert_eq!(conv("1e300"), Value::Float(1e300));
    let floats = FromJsonOptions::new().integers(false);
    assert_eq!(
        from_json(&js::parse("7").unwrap(), &floats).unwrap(),
        Value::Float(7.0)
    );
}

#[test]
fn strings_from_json() {
    let lone = js::parse(r#"["a", "\ud800b"]"#).unwrap();
    let e = from_json(&lone, &FromJsonOptions::new()).unwrap_err();
    assert_eq!(*e.kind(), ConvertErrorKind::LoneSurrogate(0xd800));
    assert_eq!(e.path(), "/1");
    let v = from_json(&lone, &FromJsonOptions::new().replace_lone_surrogates(true)).unwrap();
    assert_eq!(
        v,
        Value::from(vec![Value::from("a"), Value::from("\u{fffd}b")])
    );
    let key = js::parse(r#"{"x": {"\udc00": 1}}"#).unwrap();
    assert_eq!(
        from_json(&key, &FromJsonOptions::new())
            .unwrap_err()
            .path()
            .to_string(),
        "/x/\u{fffd}"
    );
}

#[test]
fn key_order() {
    let t = js::parse(r#"{"b":1,"2":2,"a":3,"1":4}"#).unwrap();
    let ins = encode(&from_json(&t, &FromJsonOptions::new()).unwrap()).unwrap();
    assert_eq!(ins, b"\x84\xa1b\x01\xa12\x02\xa1a\x03\xa11\x04");
    let ecma =
        encode(&from_json(&t, &FromJsonOptions::new().key_order(KeyOrder::EcmaScript)).unwrap())
            .unwrap();
    assert_eq!(ecma, b"\x84\xa11\x04\xa12\x02\xa1b\x01\xa1a\x03");
}

#[test]
fn integers_to_json() {
    let big = Value::from(u64::MAX);
    assert_eq!(
        kind(&big, &ToJsonOptions::STRICT).0,
        ConvertErrorKind::InexactInteger(u64::MAX.into())
    );
    assert_eq!(
        j(&big, &ToJsonOptions::STRICT.integers(IntegerRepr::Nearest)),
        "18446744073709552000"
    );
    assert_eq!(
        j(
            &big,
            &ToJsonOptions::STRICT.integers(IntegerRepr::StringIfInexact)
        ),
        r#""18446744073709551615""#
    );
    assert_eq!(
        j(&Value::from(1u64 << 63), &ToJsonOptions::STRICT),
        "9223372036854776000"
    ); // exact power of two
    assert_eq!(
        j(
            &Value::from((1i64 << 53) + 1),
            &ToJsonOptions::STRICT.integers(IntegerRepr::StringIfInexact)
        ),
        r#""9007199254740993""#
    );
    assert_eq!(
        j(&Value::from(i64::MIN), &ToJsonOptions::STRICT),
        "-9223372036854776000"
    );
}

#[test]
fn floats_to_json() {
    let nan = Value::Float(f64::NAN);
    assert_eq!(
        kind(&nan, &ToJsonOptions::STRICT).0,
        ConvertErrorKind::NonFiniteFloat
    );
    assert_eq!(
        j(&nan, &ToJsonOptions::STRICT.non_finite(NonFiniteRepr::Null)),
        "null"
    );
    assert_eq!(j(&Value::Float(-0.0), &ToJsonOptions::STRICT), "0");
    assert_eq!(j(&Value::Float(1e21), &ToJsonOptions::STRICT), "1e+21");
}

#[test]
fn binary_ext_timestamp_to_json() {
    let bin = Value::Binary(vec![0xfb, 0xff, 0xbf, 0x00]);
    assert_eq!(
        kind(&bin, &ToJsonOptions::STRICT).0,
        ConvertErrorKind::Binary
    );
    assert_eq!(
        j(&bin, &ToJsonOptions::STRICT.binary(BinaryRepr::Base64)),
        r#""+/+/AA==""#
    );
    assert_eq!(
        j(&bin, &ToJsonOptions::STRICT.binary(BinaryRepr::ByteArray)),
        "[251,255,191,0]"
    );
    // RFC 4648 §10 test vectors.
    for (raw, b64) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        let v = Value::Binary(raw.as_bytes().to_vec());
        assert_eq!(j(&v, &ToJsonOptions::LENIENT), format!("\"{b64}\""));
    }
    let ext = Value::Extension(Extension {
        type_id: -5,
        data: vec![1, 2, 3],
    });
    assert_eq!(
        kind(&ext, &ToJsonOptions::STRICT).0,
        ConvertErrorKind::Extension(-5)
    );
    assert_eq!(
        j(
            &ext,
            &ToJsonOptions::STRICT.extension(ExtensionRepr::Object)
        ),
        r#"{"type":-5,"data":"AQID"}"#
    );
    let ts = Value::Timestamp(Timestamp::new(1514862245, 678901234).unwrap());
    assert_eq!(
        kind(&ts, &ToJsonOptions::STRICT).0,
        ConvertErrorKind::Timestamp
    );
    assert_eq!(
        j(
            &ts,
            &ToJsonOptions::STRICT.timestamp(TimestampRepr::Rfc3339)
        ),
        r#""2018-01-02T03:04:05.678901234Z""#
    );
    assert_eq!(
        j(&ts, &ToJsonOptions::STRICT.timestamp(TimestampRepr::Object)),
        r#"{"seconds":1514862245,"nanoseconds":678901234}"#
    );
    let far = Value::Timestamp(Timestamp::from_seconds(i64::MAX));
    assert_eq!(
        kind(
            &far,
            &ToJsonOptions::LENIENT.timestamp(TimestampRepr::Rfc3339)
        )
        .0,
        ConvertErrorKind::TimestampOutOfRange
    );
    assert_eq!(
        j(&far, &ToJsonOptions::LENIENT),
        r#""+292277026596-12-04T15:30:07Z""#
    );
    assert_eq!(
        j(
            &Value::Timestamp(Timestamp::from_seconds(i64::MIN)),
            &ToJsonOptions::LENIENT
        ),
        r#""-292277022657-01-27T08:29:52Z""#
    );
    assert_eq!(
        j(
            &Value::Timestamp(Timestamp::from_seconds(-62167219201)),
            &ToJsonOptions::LENIENT
        ),
        r#""-000001-12-31T23:59:59Z""#
    );
    assert_eq!(
        kind(
            &far,
            &ToJsonOptions::LENIENT.timestamp(TimestampRepr::Object)
        )
        .0,
        ConvertErrorKind::TimestampOutOfRange
    );
    assert_eq!(
        j(
            &Value::Timestamp(Timestamp::from_seconds(-1)),
            &ToJsonOptions::LENIENT
        ),
        r#""1969-12-31T23:59:59Z""#
    );
    assert_eq!(
        j(
            &Value::Timestamp(Timestamp::new(0, 500_000_000).unwrap()),
            &ToJsonOptions::LENIENT
        ),
        r#""1970-01-01T00:00:00.5Z""#
    );
}

#[test]
fn maps_to_json() {
    let mut m = Map::new();
    m.push(Value::from(1), Value::Nil);
    m.push(
        Value::from(vec![Value::from(1), Value::from("a")]),
        Value::Bool(true),
    );
    m.push(Value::Nil, Value::from(2));
    let v = Value::Map(m);
    assert_eq!(
        kind(&v, &ToJsonOptions::STRICT),
        (ConvertErrorKind::NonStringKey("integer"), String::new())
    );
    assert_eq!(
        j(&v, &ToJsonOptions::STRICT.map_keys(MapKeyRepr::Stringify)),
        r#"{"1":null,"[1,\"a\"]":true,"null":2}"#
    );

    let dup = decode(b"\x83\xa1a\x01\xa1b\x02\xa1a\x03").unwrap();
    let (k, p) = kind(&dup, &ToJsonOptions::STRICT);
    assert_eq!(k, ConvertErrorKind::DuplicateKey("a".into()));
    assert_eq!(p, "/a");
    assert_eq!(
        j(
            &dup,
            &ToJsonOptions::STRICT.duplicate_keys(DuplicateKeys::LastWins)
        ),
        r#"{"a":3,"b":2}"#
    );
}

#[test]
fn error_paths() {
    let v = decode(b"\x82\xa1a\x92\x01\xc4\x00\xa3x/y\x81\xa1~\xcb\x7f\xf8\0\0\0\0\0\0").unwrap();
    let e = to_json(&v, &ToJsonOptions::STRICT).unwrap_err();
    assert_eq!(
        (e.kind().clone(), e.path()),
        (ConvertErrorKind::Binary, "/a/1")
    );
    assert_eq!(
        e.to_string(),
        "binary has no JSON form (choose a BinaryRepr) at /a/1"
    );
    let e = to_json(&v, &ToJsonOptions::STRICT.binary(BinaryRepr::Base64)).unwrap_err();
    assert_eq!(e.path(), "/x~1y/~0");
}

#[test]
fn invalid_utf8_to_json() {
    let v = Value::String(Str::from_bytes(vec![b'a', 0xff]));
    assert_eq!(
        kind(&v, &ToJsonOptions::STRICT).0,
        ConvertErrorKind::InvalidUtf8
    );
    assert_eq!(
        j(&v, &ToJsonOptions::STRICT.replace_invalid_utf8(true)),
        "\"a\u{fffd}\""
    );
    let lenient = utilify_msgpack::DecodeOptions::new().allow_invalid_utf8(true);
    assert_eq!(
        msgpack_to_json_with(&[0xa1, 0xff], &lenient, &ToJsonOptions::LENIENT).unwrap(),
        "\"\u{fffd}\""
    );
}

/// `depth` single-entry maps, each the key of the next: `{{{nil: nil}: nil}: nil}`.
fn nested_keys(depth: usize) -> Value {
    let mut v = Value::Nil;
    for _ in 0..depth {
        let mut m = Map::new();
        m.push(v, Value::Nil);
        v = Value::Map(m);
    }
    v
}

#[test]
fn stringified_keys_are_budgeted() {
    let stringify = ToJsonOptions::STRICT.map_keys(MapKeyRepr::Stringify);
    // Keys stringified: "null" (4), {"null":null} (13), {"{\"null\":null}":null} (24).
    let v = nested_keys(3);
    assert_eq!(
        j(&v, &stringify),
        r#"{"{\"{\\\"null\\\":null}\":null}":null}"#
    );
    let total = 4 + 13 + 24;
    assert_eq!(j(&v, &stringify.max_key_text(total)).len(), 39);
    assert_eq!(
        kind(&v, &stringify.max_key_text(total - 1)).0,
        ConvertErrorKind::KeyTextLimitExceeded { limit: total - 1 }
    );
    // String keys do not count.
    let v = decode(b"\x81\xa3abc\xc0").unwrap();
    assert_eq!(j(&v, &stringify.max_key_text(0)), r#"{"abc":null}"#);

    // Escaping doubles the text at every level: 41 bytes of MessagePack
    // would give a 2 MiB key at depth 20, 2 TiB at depth 40. The budget stops
    // it before the text is built.
    let mut bytes = vec![0x81; 40];
    bytes.extend([0xc0; 41]);
    let e =
        msgpack_to_json_with(&bytes, &DecodeOptions::new(), &ToJsonOptions::LENIENT).unwrap_err();
    assert!(
        matches!(&e, Error::Convert(c) if *c.kind() == ConvertErrorKind::KeyTextLimitExceeded {
            limit: DEFAULT_MAX_KEY_TEXT
        }),
        "{e:?}"
    );
    let e = to_json(
        &nested_keys(20),
        &ToJsonOptions::LENIENT.max_key_text(1 << 16),
    )
    .unwrap_err();
    assert_eq!(
        *e.kind(),
        ConvertErrorKind::KeyTextLimitExceeded { limit: 1 << 16 }
    );
    assert_eq!(
        e.to_string(),
        "stringified map keys exceed 65536 code units"
    );
}

/// `{key: nil}` stringifies `key` to exactly `text` under `o`, and the
/// budget charges its full JSON text (quotes included): `text.len()` units
/// fit, one fewer does not.
fn assert_key_charged(
    key: Value,
    o: ToJsonOptions,
    hook: &mut dyn FnMut(&Extension) -> Option<js::Value>,
    text: &str,
) {
    let mut m = Map::new();
    m.push(key, Value::Nil);
    let v = Value::Map(m);
    let units = text.encode_utf16().count();
    let mut expected = js::Object::new();
    expected.insert(text, js::Value::Null);
    let got = to_json_with(&v, &o.max_key_text(units), hook).unwrap();
    assert_eq!(got, js::Value::Object(expected), "{text}");
    let e = to_json_with(&v, &o.max_key_text(units - 1), hook).unwrap_err();
    assert_eq!(
        *e.kind(),
        ConvertErrorKind::KeyTextLimitExceeded { limit: units - 1 },
        "{text}"
    );
}

/// Every key that was not a MessagePack String is stringified and charged,
/// even when its representation is already a JSON string.
#[test]
fn non_string_keys_are_charged_whatever_their_representation() {
    let l = ToJsonOptions::LENIENT;
    let none = &mut |_: &Extension| None;
    // Decoded `81 c4 01 00 c0`: {bin [0]: nil}.
    let v = decode(b"\x81\xc4\x01\x00\xc0").unwrap();
    assert_eq!(j(&v, &l), r#"{"\"AA==\"":null}"#);
    assert!(to_json(&v, &l.max_key_text(0)).is_err());

    assert_key_charged(Value::Binary(vec![0]), l, none, r#""AA==""#);
    assert_key_charged(
        Value::Binary(vec![0, 255]),
        l.binary(BinaryRepr::ByteArray),
        none,
        "[0,255]",
    );
    let t = Value::Timestamp(Timestamp::from_seconds(0));
    assert_key_charged(t.clone(), l, none, r#""1970-01-01T00:00:00Z""#);
    assert_key_charged(
        t.clone(),
        l.timestamp(TimestampRepr::Rfc3339),
        none,
        r#""1970-01-01T00:00:00Z""#,
    );
    assert_key_charged(
        t,
        l.timestamp(TimestampRepr::Object),
        none,
        r#"{"seconds":0,"nanoseconds":0}"#,
    );
    let big = Value::from(u64::MAX);
    assert_key_charged(
        big.clone(),
        l.integers(IntegerRepr::StringIfInexact),
        none,
        r#""18446744073709551615""#,
    );
    assert_key_charged(big, l, none, "18446744073709552000");
    assert_key_charged(Value::from(7), l, none, "7");
    assert_key_charged(Value::Nil, l, none, "null");
    assert_key_charged(Value::Float(f64::NAN), l, none, "null");
    let ext = Value::Extension(Extension {
        type_id: 3,
        data: vec![0],
    });
    assert_key_charged(ext.clone(), l, none, r#"{"type":3,"data":"AA=="}"#);
    // Hook output: a string from the hook is still a non-string key.
    assert_key_charged(
        ext.clone(),
        l,
        &mut |_| Some(js::Value::String("x\"".into())),
        r#""x\"""#,
    );
    assert_key_charged(ext, l, &mut |_| Some(js::Value::Number(1.5)), "1.5");

    // MessagePack String keys are never charged, escapes or not.
    let v = decode(b"\x81\xa2\"\\\xc0").unwrap();
    assert_eq!(j(&v, &l.max_key_text(0)), r#"{"\"\\":null}"#);
}
