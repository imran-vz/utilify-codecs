//! Behaviour of the public API beyond the spec vectors.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::{
    Array, Error, Indent, JsString, Object, ParseOptions, Position, SyntaxErrorKind, Value,
    json_parse, parse, stringify, stringify_into,
};

#[test]
fn object_with_many_keys_uses_the_index() {
    let mut o = Object::new();
    for i in 0..1000 {
        o.insert(format!("k{i}"), i);
    }
    for i in (0..1000).rev() {
        assert_eq!(o.get(&format!("k{i}")), Some(&Value::from(i)));
    }
    assert!(o.get("k1000").is_none());
    for i in (0..1000).step_by(2) {
        assert_eq!(o.remove(&format!("k{i}")), Some(Value::from(i)));
    }
    assert_eq!(o.len(), 500);
    assert_eq!(o.keys().next().unwrap(), "k1");
    assert!(o.contains_key("k999"));
    assert!(!o.contains_key("k998"));
    o.insert("k1", "replaced");
    assert_eq!(o.iter().next().unwrap().1, &Value::from("replaced"));
    *o.get_or_insert_with("new", || Value::Null) = Value::from(1);
    assert_eq!(o.get("new"), Some(&Value::from(1)));
    o.clear();
    assert!(o.is_empty());
}

#[test]
fn object_lookup_key_types() {
    let o: Object = [("\u{1F600}", 1), ("a", 2)].into_iter().collect();
    let k = JsString::from("\u{1F600}");
    assert_eq!(o.get("\u{1F600}"), Some(&Value::from(1)));
    assert_eq!(o.get(&String::from("a")), Some(&Value::from(2)));
    assert_eq!(o.get(&k), Some(&Value::from(1)));
    assert_eq!(o.get(&[0xD83Du16, 0xDE00][..]), Some(&Value::from(1)));
    assert_eq!(o.get_key_value("a").unwrap().0, "a");
}

#[test]
fn display_and_debug() {
    let v = parse(r#"{"a":[1,"x\u0000"],"b":{}}"#).unwrap();
    assert_eq!(v.to_string(), r#"{"a":[1,"x\u0000"],"b":{}}"#);
    assert_eq!(
        format!("{v:#}"),
        "{\n  \"a\": [\n    1,\n    \"x\\u0000\"\n  ],\n  \"b\": {}\n}"
    );
    let odd: Value = vec![f64::NAN, f64::NEG_INFINITY, -0.0, 1e21]
        .into_iter()
        .collect();
    assert_eq!(format!("{odd:?}"), "[NaN,-Infinity,-0,1e+21]");
    assert_eq!(odd.to_string(), "[null,null,0,1e+21]");
    let a = v.get("a").unwrap().as_array().unwrap();
    assert_eq!(format!("{a:?}"), r#"[1,"x\u0000"]"#);
    assert_eq!(format!("{a:#?}"), "[\n  1,\n  \"x\\u0000\"\n]");
    let o = v.as_object().unwrap();
    assert_eq!(format!("{o:?}"), r#"{"a":[1,"x\u0000"],"b":{}}"#);
    assert_eq!(
        format!("{:?}", JsString::from_code_units(&[0x61, 0xDC00])),
        r#""a\udc00""#
    );
    assert_eq!(
        format!("{}", JsString::from_code_units(&[0x61, 0xDC00])),
        "a\u{FFFD}"
    );
}

#[test]
fn strict_error_positions_and_messages() {
    let e = parse("{\"a\": 1,\n  \"b\" 2}").unwrap_err();
    assert_eq!(
        e,
        Error::Syntax {
            kind: SyntaxErrorKind::ExpectedColon,
            position: Position {
                offset: 15,
                line: 2,
                column: 7
            },
            js_message: None
        }
    );
    assert_eq!(
        e.to_string(),
        "expected ':' after property name at line 2 column 7 (offset 15)"
    );
    // UTF-8 input counts bytes, JS messages count UTF-16 code units.
    let e = json_parse("[\"\u{e9}\u{1F600}\" x]").unwrap_err();
    assert_eq!(e.position().offset, 10);
    assert_eq!(
        e.js_message().unwrap(),
        "Expected ',' or ']' after array element in JSON at position 7 (line 1 column 8)"
    );
    let e = parse("[tru]").unwrap_err();
    assert_eq!(
        e.to_string(),
        "unexpected character ']' at line 1 column 5 (offset 4)"
    );
    let e = parse("[1, 2").unwrap_err();
    assert!(matches!(
        e,
        Error::Syntax {
            kind: SyntaxErrorKind::ExpectedCommaOrBracket,
            ..
        }
    ));
    let e = ParseOptions::STRICT
        .js_messages(true)
        .parse("[")
        .unwrap_err();
    assert_eq!(e.to_string(), "Unexpected end of JSON input");
    let e: Box<dyn std::error::Error> = Box::new(parse("").unwrap_err());
    assert_eq!(
        e.to_string(),
        "unexpected end of input at line 1 column 1 (offset 0)"
    );
}

#[test]
fn json_parse_messages_quote_raw_lone_surrogates() {
    let units = [0x5B, 0xD800, 0x5D];
    let e = ParseOptions::JSON_PARSE.parse_utf16(&units).unwrap_err();
    let msg = e.js_message_utf16().unwrap();
    assert_eq!(
        msg.as_code_units()[..18],
        *JsString::from("Unexpected token '").as_code_units()
    );
    assert_eq!(msg.as_code_units()[18], 0xD800);
}

#[test]
fn value_conversions_and_accessors() {
    assert_eq!(Value::from(Some(1)), Value::from(1.0));
    assert_eq!(Value::from(None::<bool>), Value::Null);
    assert_eq!(Value::from(u64::MAX).as_f64(), Some(18446744073709551616.0));
    let mut v = Value::from(vec![Value::from("a")]);
    assert_eq!(v.type_name(), "array");
    v.as_array_mut().unwrap().push(Value::Bool(false));
    assert_eq!(v.get_index(1).and_then(Value::as_bool), Some(false));
    assert!(v.get("x").is_none());
    let taken = v.take();
    assert!(v.is_null());
    let arr: Array = match taken {
        Value::Array(a) => a,
        _ => unreachable!(),
    };
    assert_eq!(arr.into_vec().len(), 2);
    let mut a: Array = (0..3).collect();
    a.extend([Value::Null]);
    assert_eq!(Value::Array(a.clone()).to_string(), "[0,1,2,null]");
    assert_eq!(a.iter().count(), 4);
}

#[test]
fn stringify_into_appends() {
    let mut out = String::from("x=");
    stringify_into(&mut out, &parse("[1,2]").unwrap(), &Indent::NONE);
    assert_eq!(out, "x=[1,2]");
    stringify_into(&mut out, &Value::Null, &Indent::from(2));
    assert_eq!(out, "x=[1,2]null");
}

#[test]
fn duplicate_keys_in_text_keep_first_position() {
    let v = json_parse(r#"{"x":1,"y":2,"x":{"z":3},"0":4,"x":5}"#).unwrap();
    assert_eq!(stringify(&v), r#"{"0":4,"x":5,"y":2}"#);
}

#[test]
fn equality_semantics() {
    assert_ne!(Value::Number(f64::NAN), Value::Number(f64::NAN));
    assert_eq!(Value::Number(0.0), Value::Number(-0.0));
    // Same keys in a different insertion order are different objects
    // (they serialise differently).
    assert_ne!(
        parse(r#"{"a":1,"b":2}"#).unwrap(),
        parse(r#"{"b":2,"a":1}"#).unwrap()
    );
    // Array-index keys are ordered numerically, so these are equal.
    assert_eq!(
        parse(r#"{"1":1,"0":2}"#).unwrap(),
        parse(r#"{"0":2,"1":1}"#).unwrap()
    );
}

#[cfg(feature = "std")]
#[test]
fn streaming_writers_match_stringify() {
    use utilify_js_json::{stringify_pretty, stringify_to_fmt, stringify_to_writer};
    let v = parse(r#"{"a":[1,"\ud800",{"é":null}],"2":-0}"#).unwrap();
    for indent in [Indent::NONE, Indent::from(2), Indent::from("\t")] {
        let expected = stringify_pretty(&v, &indent);
        let mut s = String::new();
        stringify_to_fmt(&mut s, &v, &indent).unwrap();
        assert_eq!(s, expected);
        let mut b = Vec::new();
        stringify_to_writer(&mut b, &v, &indent).unwrap();
        assert_eq!(b, expected.as_bytes());
    }
}

#[cfg(feature = "std")]
#[test]
fn streaming_writers_report_the_first_error() {
    struct Full(usize);
    impl std::io::Write for Full {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.0 < b.len() {
                return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "full"));
            }
            self.0 -= b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let v = parse(r#"["abcdef", "ghijkl"]"#).unwrap();
    let err = utilify_js_json::stringify_to_writer(&mut Full(5), &v, &Indent::NONE).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
    struct Fails;
    impl std::fmt::Write for Fails {
        fn write_str(&mut self, _: &str) -> std::fmt::Result {
            Err(std::fmt::Error)
        }
    }
    assert!(utilify_js_json::stringify_to_fmt(&mut Fails, &v, &Indent::NONE).is_err());
}

#[cfg(feature = "std")]
#[test]
fn error_kind_and_io_conversion() {
    use utilify_js_json::ErrorKind;
    let e = parse("[1").unwrap_err();
    assert!(!e.is_eof());
    assert_eq!(
        e.kind(),
        ErrorKind::Syntax(SyntaxErrorKind::ExpectedCommaOrBracket)
    );
    let e = parse("\"abc").unwrap_err();
    assert!(e.is_eof());
    assert_eq!(
        std::io::Error::from(e).kind(),
        std::io::ErrorKind::UnexpectedEof
    );
    let e = parse("1e999").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NumberOutOfRange);
    assert!(!e.is_eof());
    let io = std::io::Error::from(e.clone());
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(io.to_string(), e.to_string());
    let e = ParseOptions::STRICT.max_depth(1).parse("[[]]").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::DepthLimitExceeded);
    let e = parse_bytes_helper(b"\"\xff\"");
    assert_eq!(e.kind(), ErrorKind::InvalidUnicode);
    let e = ParseOptions::STRICT
        .reject_lone_surrogate_escapes(true)
        .parse(r#""\ud800""#)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::LoneSurrogateEscape);
    fn assert_traits<T: Send + Sync + Clone + Eq + std::error::Error + 'static>() {}
    assert_traits::<Error>();
}

#[cfg(feature = "std")]
fn parse_bytes_helper(b: &[u8]) -> Error {
    utilify_js_json::parse_bytes(b).unwrap_err()
}
