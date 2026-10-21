//! Examples and normative statements from RFC 8259 (The JavaScript Object
//! Notation (JSON) Data Interchange Format) and ECMA-262 (JSON.parse /
//! JSON.stringify), cited by section.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::{
    Error, Indent, JsString, Object, ParseOptions, SyntaxErrorKind, Value, json_parse,
    number_to_string, parse, parse_bytes, parse_utf16, stringify, stringify_pretty,
    stringify_to_js_string,
};

const RFC_13_OBJECT: &str = r#"{
        "Image": {
            "Width":  800,
            "Height": 600,
            "Title":  "View from 15th Floor",
            "Thumbnail": {
                "Url":    "http://www.example.com/image/481989943",
                "Height": 125,
                "Width":  100
            },
            "Animated" : false,
            "IDs": [116, 943, 234, 38793]
          }
      }"#;

const RFC_13_ARRAY: &str = r#"[
        {
           "precision": "zip",
           "Latitude":  37.7668,
           "Longitude": -122.3959,
           "Address":   "",
           "City":      "SAN FRANCISCO",
           "State":     "CA",
           "Zip":       "94107",
           "Country":   "US"
        },
        {
           "precision": "zip",
           "Latitude":  37.371991,
           "Longitude": -122.026020,
           "Address":   "",
           "City":      "SUNNYVALE",
           "State":     "CA",
           "Zip":       "94085",
           "Country":   "US"
        }
      ]"#;

/// RFC 8259 §13, first example (expected output from Node.js JSON.stringify).
#[test]
fn rfc8259_13_object_example() {
    let v = parse(RFC_13_OBJECT).unwrap();
    let image = v.get("Image").unwrap();
    assert_eq!(image.get("Width"), Some(&Value::from(800)));
    assert_eq!(
        image.get("Thumbnail").unwrap().get("Width"),
        Some(&Value::from(100))
    );
    assert_eq!(image.get("Animated"), Some(&Value::Bool(false)));
    assert_eq!(image.get("IDs").unwrap().as_array().unwrap().len(), 4);
    assert_eq!(
        stringify(&v),
        r#"{"Image":{"Width":800,"Height":600,"Title":"View from 15th Floor","Thumbnail":{"Url":"http://www.example.com/image/481989943","Height":125,"Width":100},"Animated":false,"IDs":[116,943,234,38793]}}"#
    );
}

/// RFC 8259 §13, second example, printed with a tab indent (Node.js output).
#[test]
fn rfc8259_13_array_example() {
    let v = parse(RFC_13_ARRAY).unwrap();
    assert_eq!(
        v.get_index(1).unwrap().get("Longitude"),
        Some(&Value::from(-122.02602))
    );
    assert_eq!(
        stringify_pretty(&v, "\t"),
        "[\n\t{\n\t\t\"precision\": \"zip\",\n\t\t\"Latitude\": 37.7668,\n\t\t\"Longitude\": -122.3959,\n\t\t\"Address\": \"\",\n\t\t\"City\": \"SAN FRANCISCO\",\n\t\t\"State\": \"CA\",\n\t\t\"Zip\": \"94107\",\n\t\t\"Country\": \"US\"\n\t},\n\t{\n\t\t\"precision\": \"zip\",\n\t\t\"Latitude\": 37.371991,\n\t\t\"Longitude\": -122.02602,\n\t\t\"Address\": \"\",\n\t\t\"City\": \"SUNNYVALE\",\n\t\t\"State\": \"CA\",\n\t\t\"Zip\": \"94085\",\n\t\t\"Country\": \"US\"\n\t}\n]"
    );
}

/// RFC 8259 §13: "three small JSON texts containing only values"; §2: a JSON
/// text is any serialised value.
#[test]
fn rfc8259_13_scalar_texts() {
    assert_eq!(
        parse(r#""Hello world!""#).unwrap(),
        Value::from("Hello world!")
    );
    assert_eq!(parse("42").unwrap(), Value::from(42));
    assert_eq!(parse("true").unwrap(), Value::Bool(true));
}

/// RFC 8259 §2: insignificant whitespace is exactly space, tab, LF, CR.
#[test]
fn rfc8259_2_whitespace() {
    assert_eq!(
        parse(" \t\n\r[ \t\n\r1 \t\n\r] \t\n\r").unwrap(),
        Value::from(vec![Value::from(1)])
    );
    for ws in ["\u{0B}", "\u{0C}", "\u{A0}", "\u{2028}", "\u{FEFF}"] {
        assert!(parse(&format!("{ws}1")).is_err(), "{ws:?}");
    }
    assert!(parse("").is_err());
    assert!(parse("  ").is_err());
}

/// RFC 8259 §3: literal names are lowercase.
#[test]
fn rfc8259_3_literals() {
    assert_eq!(parse("null").unwrap(), Value::Null);
    assert_eq!(parse("false").unwrap(), Value::Bool(false));
    for bad in ["NULL", "True", "nul", "truee"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

/// RFC 8259 §4: names SHOULD be unique; with duplicates we behave like
/// ECMAScript JSON.parse (ECMA-262 §25.5.1 InternalizeJSONProperty via
/// CreateDataProperty): the last value wins, the first position stays.
#[test]
fn rfc8259_4_duplicate_names() {
    let v = parse(r#"{"a":1,"b":2,"a":3}"#).unwrap();
    assert_eq!(stringify(&v), r#"{"a":3,"b":2}"#);
    assert_eq!(v.as_object().unwrap().len(), 2);
}

/// ECMA-262 §10.1.11.1 OrdinaryOwnPropertyKeys: array-index keys ascending,
/// then string keys in creation order.
#[test]
fn ecma262_property_order() {
    let v =
        parse(r#"{"b":1,"4294967295":1,"4294967294":1,"1":1,"01":1,"-1":1,"0":1,"1.5":1,"a":2}"#)
            .unwrap();
    let keys: Vec<String> = v
        .as_object()
        .unwrap()
        .keys()
        .map(JsString::to_string_lossy)
        .collect();
    assert_eq!(
        keys,
        [
            "0",
            "1",
            "4294967294",
            "b",
            "4294967295",
            "01",
            "-1",
            "1.5",
            "a"
        ]
    );
    let insertion: Vec<String> = v
        .as_object()
        .unwrap()
        .iter_insertion_order()
        .map(|(k, _)| k.to_string_lossy())
        .collect();
    assert_eq!(insertion[0], "b");
}

/// RFC 8259 §5: arrays; §4: objects; trailing commas are not allowed.
#[test]
fn rfc8259_4_5_structure() {
    assert_eq!(stringify(&parse("[ ]").unwrap()), "[]");
    assert_eq!(stringify(&parse("{ }").unwrap()), "{}");
    assert_eq!(
        stringify(&parse(r#"[1, "a", [null], {"k": {}}]"#).unwrap()),
        r#"[1,"a",[null],{"k":{}}]"#
    );
    for bad in [
        "[1,]",
        "{\"a\":1,}",
        "[,1]",
        "{,}",
        "[1 2]",
        "{\"a\" 1}",
        "{1:1}",
        "['a']",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

/// RFC 8259 §6: number grammar.
#[test]
fn rfc8259_6_numbers() {
    let ok = [
        ("0", 0.0),
        ("-0", -0.0),
        ("1", 1.0),
        ("-1.5", -1.5),
        ("1e3", 1000.0),
        ("1E+3", 1000.0),
        ("25e-1", 2.5),
        ("0.5e0", 0.5),
    ];
    for (text, n) in ok {
        let v = parse(text).unwrap().as_f64().unwrap();
        assert_eq!(v.to_bits(), f64::to_bits(n), "{text}");
    }
    let bad = [
        ("+1", None),
        ("01", Some(SyntaxErrorKind::LeadingZero)),
        ("-", Some(SyntaxErrorKind::MissingIntegerDigits)),
        ("1.", Some(SyntaxErrorKind::MissingFractionDigits)),
        (".1", None),
        ("1e", Some(SyntaxErrorKind::MissingExponentDigits)),
        ("1e+", Some(SyntaxErrorKind::MissingExponentDigits)),
        ("0x1", Some(SyntaxErrorKind::TrailingCharacters)),
        ("Infinity", None),
        ("NaN", None),
    ];
    for (text, kind) in bad {
        match parse(text) {
            Err(Error::Syntax { kind: k, .. }) => {
                if let Some(kind) = kind {
                    assert_eq!(k, kind, "{text}");
                }
            }
            other => panic!("{text}: {other:?}"),
        }
    }
}

/// RFC 8259 §6: "A JSON number such as 1E400 or
/// 3.141592653589793238462643383279 may indicate potential interoperability
/// problems". Strict rejects the overflow; JSON.parse gives Infinity. The
/// long fraction rounds to the nearest double.
#[test]
fn rfc8259_6_range_and_precision() {
    assert!(matches!(
        parse("1E400"),
        Err(Error::NumberOutOfRange { .. })
    ));
    assert_eq!(json_parse("1E400").unwrap(), Value::Number(f64::INFINITY));
    assert_eq!(
        json_parse("-1E400").unwrap(),
        Value::Number(f64::NEG_INFINITY)
    );
    assert_eq!(stringify(&json_parse("1E400").unwrap()), "null");
    let pi = parse("3.141592653589793238462643383279").unwrap();
    assert_eq!(pi, Value::Number(std::f64::consts::PI));
    assert_eq!(stringify(&pi), "3.141592653589793");
    // Underflow rounds to (negative) zero.
    assert_eq!(
        parse("-1e-400").unwrap().as_f64().unwrap().to_bits(),
        (-0.0f64).to_bits()
    );
}

/// RFC 8259 §7: escapes; "\u005C" is a reverse solidus; the G clef U+1D11E
/// is "\uD834\uDD1E".
#[test]
fn rfc8259_7_strings() {
    assert_eq!(parse(r#""\u005C""#).unwrap(), Value::from("\\"));
    assert_eq!(
        parse(r#""\uD834\uDD1E""#).unwrap(),
        Value::from("\u{1D11E}")
    );
    assert_eq!(parse("\"\u{1D11E}\"").unwrap(), Value::from("\u{1D11E}"));
    assert_eq!(
        parse(r#""\"\\\/\b\f\n\r\t""#).unwrap(),
        Value::from("\"\\/\u{8}\u{c}\n\r\t")
    );
    assert_eq!(parse(r#""\u00e9\u00E9""#).unwrap(), Value::from("éé"));
    for bad in [
        "\"\\x\"",
        "\"\\u12\"",
        "\"\\u12G4\"",
        "\"\u{1}\"",
        "\"\t\"",
        "\"abc",
        "'a'",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    assert!(matches!(
        parse("\"a\nb\""),
        Err(Error::Syntax {
            kind: SyntaxErrorKind::ControlCharacter,
            ..
        })
    ));
}

/// RFC 8259 §8.1: JSON text exchanged between systems MUST be UTF-8;
/// parsers MAY ignore a byte order mark.
#[test]
fn rfc8259_8_1_encoding() {
    assert!(
        matches!(parse_bytes(b"[\"\xff\"]"), Err(Error::InvalidUnicode { position }) if position.offset == 2)
    );
    assert!(parse_bytes(b"\xEF\xBB\xBF[]").is_err());
    let lenient = ParseOptions::STRICT.allow_bom(true);
    assert_eq!(
        lenient.parse_bytes(b"\xEF\xBB\xBF[]").unwrap(),
        Value::from(Vec::<Value>::new())
    );
    assert_eq!(
        lenient.parse_utf16(&[0xFEFF, 0x31]).unwrap(),
        Value::from(1)
    );
}

/// RFC 8259 §8.2: unpaired surrogates in escapes. Accepted by default and
/// kept exactly (JS strings hold them); optionally rejected.
#[test]
fn rfc8259_8_2_lone_surrogates() {
    let v = parse(r#""\uDEAD""#).unwrap();
    assert_eq!(v.as_js_string().unwrap().as_code_units(), &[0xDEAD]);
    assert_eq!(stringify(&v), r#""\udead""#);
    let reject = ParseOptions::STRICT.reject_lone_surrogate_escapes(true);
    assert!(
        matches!(reject.parse(r#"["ab\uDEAD"]"#), Err(Error::LoneSurrogateEscape { position }) if position.offset == 4)
    );
    assert!(matches!(
        reject.parse(r#""\uD800x""#),
        Err(Error::LoneSurrogateEscape { .. })
    ));
    assert!(
        matches!(reject.parse(r#""\uD800\uD800\uDC00""#), Err(Error::LoneSurrogateEscape { position }) if position.offset == 1)
    );
    assert!(reject.parse(r#""\uD834\uDD1E""#).is_ok());
    // Raw lone surrogates in UTF-16 input: strict rejects, JSON.parse keeps.
    let raw = [0x22, 0xD800, 0x22];
    assert!(matches!(
        parse_utf16(&raw),
        Err(Error::InvalidUnicode { .. })
    ));
    let v = ParseOptions::JSON_PARSE.parse_utf16(&raw).unwrap();
    assert_eq!(v.as_js_string().unwrap().as_code_units(), &[0xD800]);
}

/// `reject_lone_surrogate_escapes` judges an escaped surrogate by the
/// decoded string, so an escape paired with an adjacent raw surrogate
/// (UTF-16 input) is well formed and accepted.
#[test]
fn reject_lone_surrogate_escapes_mixed_raw_and_escaped_pairs() {
    let reject = ParseOptions::JSON_PARSE.reject_lone_surrogate_escapes(true);
    let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    // Escaped high + raw low, raw high + escaped low: both are U+1F600.
    let mut esc_high_raw_low = u(r#""\ud83d"#);
    esc_high_raw_low.extend([0xDE00, 0x22]);
    let mut raw_high_esc_low = vec![0x22, 0xD83D];
    raw_high_esc_low.extend(u(r#"\ude00""#));
    for input in [&esc_high_raw_low, &raw_high_esc_low] {
        let v = reject.parse_utf16(input).unwrap();
        assert_eq!(v.as_js_string().unwrap().to_rust_string().unwrap(), "😀");
    }
    // An escaped low after a complete raw pair is still lone.
    let mut pair_then_low = vec![0x22, 0xD83D, 0xDE00];
    pair_then_low.extend(u(r#"\ude00""#));
    assert!(
        matches!(reject.parse_utf16(&pair_then_low), Err(Error::LoneSurrogateEscape { position }) if position.offset == 3)
    );
    // UTF-8 input: a raw supplementary character is a complete pair, so an
    // escaped low after it is lone, and an escaped high before it is too.
    assert!(matches!(
        reject.parse("\"😀\\ude00\""),
        Err(Error::LoneSurrogateEscape { .. })
    ));
    assert!(matches!(
        reject.parse("\"\\ud83d😀\""),
        Err(Error::LoneSurrogateEscape { position }) if position.offset == 1
    ));
    // A raw lone surrogate is governed by `allow_lone_surrogates`, not this
    // option: it does not make an adjacent escape lone or paired wrongly.
    let mut raw_lone_high_then_pair = vec![0x22, 0xD800];
    raw_lone_high_then_pair.extend(u(r#"\ud83d\ude00""#));
    assert!(reject.parse_utf16(&raw_lone_high_then_pair).is_ok());
}

/// RFC 8259 §8.3: "a\\b" and "a\u005Cb" are equal strings.
#[test]
fn rfc8259_8_3_string_comparison() {
    assert_eq!(parse(r#""a\\b""#).unwrap(), parse(r#""a\u005Cb""#).unwrap());
}

/// RFC 8259 §9: implementations may limit nesting depth.
#[test]
fn rfc8259_9_depth_limit() {
    let ok = "[".repeat(1024) + &"]".repeat(1024);
    assert!(parse(&ok).is_ok());
    let deep = "[".repeat(1025) + &"]".repeat(1025);
    assert!(
        matches!(parse(&deep), Err(Error::DepthLimitExceeded { limit: 1024, position }) if position.offset == 1024)
    );
    let objs = "{\"a\":".repeat(3) + "1" + &"}".repeat(3);
    assert!(ParseOptions::STRICT.max_depth(3).parse(&objs).is_ok());
    assert!(ParseOptions::STRICT.max_depth(2).parse(&objs).is_err());
    assert!(ParseOptions::STRICT.max_depth(0).parse("1").is_ok());
    assert!(ParseOptions::STRICT.max_depth(0).parse("[]").is_err());
}

/// ECMA-262 §25.5.2.3 QuoteJSONString.
#[test]
fn ecma262_quote_json_string() {
    let s = JsString::from_code_units(&[
        0x22, 0x5C, 0x08, 0x0C, 0x0A, 0x0D, 0x09, 0x00, 0x1F, 0x7F, 0x2028, 0xD834, 0xDD1E, 0xDD1E,
        0xD834, 0x2F,
    ]);
    assert_eq!(
        stringify(&Value::String(s)),
        "\"\\\"\\\\\\b\\f\\n\\r\\t\\u0000\\u001f\u{7f}\u{2028}\u{1D11E}\\udd1e\\ud834/\""
    );
}

/// ECMA-262 §25.5.2.1 JSON.stringify steps 6–9 (the `space` argument) and
/// §25.5.2.5/6 (empty containers stay `{}` / `[]`).
#[test]
fn ecma262_stringify_space() {
    let v = parse(r#"{"a":[1,{}],"b":[]}"#).unwrap();
    assert_eq!(stringify_pretty(&v, 0), r#"{"a":[1,{}],"b":[]}"#);
    assert_eq!(
        stringify_pretty(&v, 1),
        "{\n \"a\": [\n  1,\n  {}\n ],\n \"b\": []\n}"
    );
    assert_eq!(
        stringify_pretty(&v, 100).lines().nth(1).unwrap(),
        "          \"a\": ["
    );
    assert_eq!(stringify_pretty(&v, ""), stringify(&v));
    assert_eq!(stringify_pretty(&v, "--").lines().nth(2).unwrap(), "----1,");
    // A 10-unit cut through a surrogate pair leaves a lone surrogate gap.
    let indent = Indent::from("123456789\u{1F600}");
    assert_eq!(indent.gap().len(), 10);
    let exact = stringify_to_js_string(&parse("[1]").unwrap(), indent);
    assert_eq!(
        exact.as_code_units()[2..12],
        *JsString::from_code_units(&[0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0xD83D])
            .as_code_units()
    );
}

/// ECMA-262 §6.1.6.1.20 Number::toString and §25.5.2.2 step 9 (non-finite
/// numbers serialise as null).
#[test]
fn ecma262_number_to_string() {
    let cases = [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0, "1"),
        (-1.5, "-1.5"),
        (1e21, "1e+21"),
        (1e20, "100000000000000000000"),
        (1e-7, "1e-7"),
        (1e-6, "0.000001"),
        (123e-20, "1.23e-18"),
        (5e-324, "5e-324"),
        (f64::MAX, "1.7976931348623157e+308"),
        (0.1 + 0.2, "0.30000000000000004"),
        (2f64.powi(53), "9007199254740992"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
    ];
    for (n, s) in cases {
        assert_eq!(number_to_string(n), s);
    }
    let v: Value = vec![f64::NAN, f64::INFINITY, -0.0].into_iter().collect();
    assert_eq!(stringify(&v), "[null,null,0]");
}

/// ECMA-262 §7.1.17 ToString (used for property keys).
#[test]
fn ecma262_to_string() {
    assert_eq!(Value::Null.to_js_string(), "null");
    assert_eq!(Value::Bool(true).to_js_string(), "true");
    assert_eq!(Value::from(-0.0).to_js_string(), "0");
    assert_eq!(Value::from(1e-7).to_js_string(), "1e-7");
    assert_eq!(
        parse("[1,[2,[3,null]],[],\"x\"]").unwrap().to_js_string(),
        "1,2,3,,,x"
    );
    assert_eq!(
        Value::Object(Object::new()).to_js_string(),
        "[object Object]"
    );
}
