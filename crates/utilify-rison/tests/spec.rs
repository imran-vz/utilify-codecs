//! Vectors from the Rison specification ("Rison - Compact Data in URIs",
//! http://mjtemplate.org/examples/rison.html, also published as the README
//! of the original JavaScript implementation): the grammar, the "Examples" table, the README examples and the
//! O-Rison / A-Rison variations.

#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod common;

use common::json;
use utilify_rison::{
    DecodeOptions, EncodeOptions, ErrorKind, Expected, Form, Value, decode, decode_array,
    decode_object, encode, encode_array, encode_object, encode_uri,
};

/// The kind and offset of a decoding error.
fn err(r: &str) -> (ErrorKind, usize) {
    let e = decode(r).expect_err(r);
    (e.kind().clone(), e.offset().expect("offset"))
}

fn unexpected(found: char, expected: Expected) -> ErrorKind {
    ErrorKind::UnexpectedChar { found, expected }
}

/// The spec's "Examples" table: each Rison string, the JSON it means, and
/// the table's round-trip check (`rison.encode(rison.decode(r)) == r`).
const EXAMPLES: &[(&str, &str)] = &[
    ("(a:0,b:1)", r#"{"a":0,"b":1}"#),
    (
        "(a:0,b:foo,c:'23skidoo')",
        r#"{"a":0,"b":"foo","c":"23skidoo"}"#,
    ),
    ("!t", "true"),
    ("!f", "false"),
    ("!n", "null"),
    ("''", r#""""#),
    ("0", "0"),
    ("1.5", "1.5"),
    ("-3", "-3"),
    ("1e30", "1e30"),
    ("1e-30", "1e-30"),
    ("a", r#""a""#),
    ("'0a'", r#""0a""#),
    ("'abc def'", r#""abc def""#),
    ("()", "{}"),
    ("(a:0)", r#"{"a":0}"#),
    (
        "(id:!n,type:/common/document)",
        r#"{"id":null,"type":"/common/document"}"#,
    ),
    ("!()", "[]"),
    ("!(!t,!f,!n,'')", r#"[true,false,null,""]"#),
    ("'-h'", r#""-h""#),
    ("a-z", r#""a-z""#),
    ("'wow!!'", r#""wow!""#),
    ("domain.com", r#""domain.com""#),
    ("'user@domain.com'", r#""user@domain.com""#),
    ("'US $10'", r#""US $10""#),
    ("'can!'t'", r#""can't""#),
    ("'Control-F: \u{6}'", r#""Control-F: \u0006""#),
    ("'Unicode: \u{beb}'", r#""Unicode: ௫""#),
];

#[test]
fn examples_table_decodes() {
    for &(r, j) in EXAMPLES {
        assert_eq!(decode(r), Ok(json(j)), "{r}");
    }
}

#[test]
fn examples_table_round_trips() {
    for &(r, j) in EXAMPLES {
        assert_eq!(encode(&json(j)).unwrap(), r, "{j}");
    }
}

/// README "Quick Start": encode, encode_object, encode_array.
#[test]
fn readme_quick_start() {
    let v = json(r#"{"any": "json", "yes": true}"#);
    assert_eq!(encode(&v).unwrap(), "(any:json,yes:!t)");
    assert_eq!(decode("(any:json,yes:!t)"), Ok(v));

    let v = json(r#"{"supportsObjects": true, "ints": 435}"#);
    assert_eq!(
        encode_object(&v).as_deref(),
        Ok("ints:435,supportsObjects:!t")
    );
    assert_eq!(
        decode_object("ints:435,supportsObjects:!t"),
        Ok(json(r#"{"ints":435,"supportsObjects":true}"#))
    );
    assert_eq!(decode_object("supportsObjects:!t,ints:435"), Ok(v));

    let v = json(r#"["A", "B", {"supportsObjects": true}]"#);
    assert_eq!(encode_array(&v).as_deref(), Ok("A,B,(supportsObjects:!t)"));
    assert_eq!(decode_array("A,B,(supportsObjects:!t)"), Ok(v));
}

/// "Variations": O-Rison and A-Rison.
#[test]
fn variations() {
    let rison = decode("(q:'*',start:10,count:10)").unwrap();
    assert_eq!(decode_object("q:'*',start:10,count:10"), Ok(rison.clone()));
    assert_eq!(rison, json(r#"{"q":"*","start":10,"count":10}"#));
    assert_eq!(
        decode_array("item1,item2,item3"),
        decode("!(item1,item2,item3)")
    );
    // O-Rison translates to Rison by wrapping in parentheses.
    assert_eq!(
        encode_object(&rison).as_deref(),
        Ok("count:10,q:'*',start:10")
    );
    assert_eq!(decode_object(""), Ok(json("{}")));
    assert_eq!(decode_array(""), Ok(json("[]")));
    assert_eq!(encode_object(&json("{}")).as_deref(), Ok(""));
    assert_eq!(encode_array(&json("[]")).as_deref(), Ok(""));
    assert_eq!(
        encode_object(&json("[]")).unwrap_err().kind(),
        &ErrorKind::NotAnObject
    );
    assert_eq!(
        encode_array(&json("{}")).unwrap_err().kind(),
        &ErrorKind::NotAnArray
    );
    // The implied brackets are not part of the text.
    assert!(decode_object("(a:1)").is_err());
    assert!(decode_object("a:1)").is_err());
    assert!(decode_array("1)").is_err());
}

/// "Differences from JSON syntax": no whitespace outside strings.
#[test]
fn no_whitespace() {
    for r in [
        " 1", "1 ", "( a:1)", "(a :1)", "(a: 1)", "(a:1 )", "!( 1)", "!(1 ,2)", "a b",
    ] {
        assert!(decode(r).is_err(), "{r:?}");
    }
    assert_eq!(decode("' a b '"), Ok(json(r#"" a b ""#)));
}

/// "the e+ exponent format is forbidden", "the E, E+ and E- exponent
/// formats are removed"; the grammar's number production.
#[test]
fn numbers() {
    for (r, n) in [
        ("0", 0.0_f64),
        ("-0", -0.0),
        ("7", 7.0),
        ("-12", -12.0),
        ("10.25", 10.25),
        ("1e5", 1e5),
        ("1e-5", 1e-5),
        ("-1.5e-3", -1.5e-3),
        ("2e0", 2.0),
        ("1e007", 1e7),
        ("0.000", 0.0),
    ] {
        let v = decode(r).unwrap();
        let got = v.as_f64().unwrap();
        assert_eq!(got.to_bits(), n.to_bits(), "{r}");
    }
    for (r, pos) in [
        ("1e+5", 0),
        ("1E5", 1),
        ("1E-5", 1),
        ("01", 1),
        ("-01", 2),
        ("00", 1),
        ("1.", 0),
        ("1.e5", 0),
        ("1e", 0),
        ("1e-", 0),
        ("-", 0),
        ("-a", 0),
        ("--1", 0),
        ("-.5", 0),
        ("1x", 1),
    ] {
        let e = decode(r).unwrap_err();
        assert_eq!(e.offset(), Some(pos), "{r}: {e}");
    }
    // ".5" is not a number: "." may start an id.
    assert_eq!(decode(".5"), Ok(json(r#"".5""#)));
    assert_eq!(err("1e999"), (ErrorKind::NumberOutOfRange, 0));
    assert_eq!(decode("1e-999"), Ok(json("0")));
}

/// Encoding numbers: JavaScript's shortest round-trip form, minus `+`.
#[test]
fn encode_numbers() {
    for (j, r) in [
        ("1e21", "1e21"),
        ("1.5e300", "1.5e300"),
        ("1e-7", "1e-7"),
        ("123456789012345680000", "123456789012345680000"),
        ("0.1", "0.1"),
        ("-0", "0"),
        ("5e-324", "5e-324"),
        ("-1.7976931348623157e308", "-1.7976931348623157e308"),
    ] {
        assert_eq!(encode(&json(j)).unwrap(), r, "{j}");
    }
    // Exact integers beyond 2^53.
    assert_eq!(
        encode(&Value::from(u64::MAX)).unwrap(),
        "18446744073709551615"
    );
    assert_eq!(
        encode(&Value::from(i64::MIN)).unwrap(),
        "-9223372036854775808"
    );
    assert_eq!(
        decode("18446744073709551615").unwrap().as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(
        decode("-9223372036854775808").unwrap().as_i64(),
        Some(i64::MIN)
    );
    // Beyond 64 bits: the nearest float.
    assert_eq!(
        decode("18446744073709551616").unwrap().as_f64(),
        Some(18446744073709551616.0)
    );
    // NaN and infinities cannot be stored.
    assert_eq!(Value::from(f64::NAN), Value::Null);
    assert_eq!(Value::from(f64::INFINITY), Value::Null);
    assert!(utilify_rison::Number::from_f64(f64::NEG_INFINITY).is_none());
}

/// The id / idchar / idstart productions.
#[test]
fn ids() {
    for id in [
        "a",
        "A",
        "_",
        ".",
        "/",
        "~",
        "a-z",
        "a0",
        "/common/document",
        "é",
        "中文",
        "😀",
        "t",
        "true",
        ".5",
        "~-_./",
    ] {
        assert_eq!(decode(id), Ok(Value::from(id)), "{id}");
        assert_eq!(encode(&Value::from(id)).unwrap(), id, "{id}");
        assert!(utilify_rison::is_id(id), "{id}");
    }
    // Not ids: need quotes.
    for s in [
        "", "-a", "0a", "9", "a b", "a;b", "a&b", "a=b", "a+b", "a%b", "a?", "a#", "a\"", "a\\",
        "a\t", "a:b", "a,b", "a(b", "a*b", "a@b", "a$b", "a!b", "a'b",
    ] {
        let r = encode(&Value::from(s)).unwrap();
        assert!(r.starts_with('\''), "{s:?} -> {r}");
        assert!(!utilify_rison::is_id(s), "{s:?}");
        assert_eq!(decode(&r), Ok(Value::from(s)), "{s:?}");
    }
    // Spec idchars exclude ASCII punctuation outside `-_./~`.
    for r in ["a;b", "a&b", "a+b", "a%b", "+", ";", "a\"", "a\\b", "a?b"] {
        assert!(decode(r).is_err(), "{r:?}");
    }
}

/// The string production: `!!` and `!'` are the only escapes; every other
/// character (control characters included) stands for itself.
#[test]
fn strings() {
    assert_eq!(decode("'!!!''"), Ok(json(r#""!'""#)));
    assert_eq!(decode("'a\nb\u{0}c'"), Ok(json(r#""a\nb\u0000c""#)));
    assert_eq!(decode("'(a:!!(b))'"), Ok(json(r#""(a:!(b))""#)));
    assert_eq!(encode(&json(r#""it's!""#)).unwrap(), "'it!'s!!'");
    assert_eq!(err("'a!b'"), (ErrorKind::InvalidEscape { found: 'b' }, 2));
    assert_eq!(err("'abc"), (ErrorKind::UnterminatedString, 0));
    assert_eq!(err("'abc!'"), (ErrorKind::UnterminatedString, 0));
    assert_eq!(err("(a:'x"), (ErrorKind::UnterminatedString, 3));
}

/// Object and array productions, keys, literals.
#[test]
fn structure() {
    assert_eq!(
        decode("('a b':1,c:!(!(),()))"),
        Ok(json(r#"{"a b":1,"c":[[],{}]}"#))
    );
    assert_eq!(decode("(a:1,a:2)"), Ok(json(r#"{"a":2}"#)));
    assert_eq!(decode("('':!n)"), Ok(json(r#"{"":null}"#)));
    // key = id | string.
    assert_eq!(err("(1:2)"), (unexpected('1', Expected::Key), 1));
    assert!(decode("(!t:2)").is_err());
    assert!(decode("((a:1):2)").is_err());
    assert_eq!(err("(a)"), (unexpected(')', Expected::Colon), 2));
    assert_eq!(err("(a:1,)"), (unexpected(')', Expected::Key), 5));
    assert_eq!(err("!(1,)"), (unexpected(')', Expected::Value), 4));
    assert_eq!(err("!(,1)"), (unexpected(',', Expected::Value), 2));
    assert_eq!(
        err("!(1"),
        (
            ErrorKind::UnexpectedEnd {
                expected: Expected::CommaOrArrayEnd
            },
            3
        )
    );
    assert_eq!(
        err(""),
        (
            ErrorKind::UnexpectedEnd {
                expected: Expected::Value
            },
            0
        )
    );
    assert_eq!(err("!x"), (ErrorKind::UnknownLiteral { found: 'x' }, 0));
    assert_eq!(
        err("!"),
        (
            ErrorKind::UnexpectedEnd {
                expected: Expected::Literal
            },
            1
        )
    );
    assert_eq!(err("(a:1)x"), (ErrorKind::TrailingCharacters, 5));
    assert_eq!(err("!t!f"), (ErrorKind::TrailingCharacters, 2));
    assert_eq!(err("é:"), (ErrorKind::TrailingCharacters, 2));
    // Positions in O-Rison are into the given text.
    let e = decode_object("a:1,b").unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::UnexpectedEnd {
            expected: Expected::Colon
        }
    );
    assert_eq!(e.offset(), Some(5));
}

/// Line and column, for strings spanning lines.
#[test]
fn error_positions() {
    let e = decode("('a\nbc':!x)").unwrap_err();
    let p = e.position().unwrap();
    assert_eq!((p.offset, p.line, p.column), (8, 2, 5));
    let e = decode("'é' x").unwrap_err();
    let p = e.position().unwrap();
    assert_eq!((p.offset, p.line, p.column), (4, 1, 4));
    assert_eq!(
        e.to_string(),
        "unexpected characters after the value at line 1 column 4 (byte 4)"
    );
}

/// "object keys should be lexically sorted when encoding".
#[test]
fn sorted_keys() {
    let v = json(r#"{"b":1,"a":2,"10":3,"2":4,"é":5,"😀":6,"￿":7,"B":8}"#);
    assert_eq!(
        encode(&v).unwrap(),
        "('10':3,'2':4,B:8,a:2,b:1,é:5,😀:6,\u{ffff}:7)"
    );
    // A Map is kept in code point order; without the UTF-16 sort the
    // supplementary character comes last.
    let unsorted = EncodeOptions::SPEC.sort_keys(false);
    assert_eq!(
        unsorted.encode(&v).as_deref(),
        Ok("('10':3,'2':4,B:8,a:2,b:1,é:5,\u{ffff}:7,😀:6)")
    );
}

/// "Interaction with URI %-encoding": Rison syntax survives query encoding.
#[test]
fn uri() {
    let v = json(r#"{"q":"a b, c:d","x":["é","+%&="]}"#);
    assert_eq!(
        encode_uri(&v).unwrap(),
        "(q:'a+b,+c:d',x:!(%C3%A9,'%2B%25%26%3D'))"
    );
    assert_eq!(
        utilify_rison::uri_decode("(q:'a+b,+c:d',x:!(%C3%A9,'%2B%25%26%3D'))").unwrap(),
        encode(&v).unwrap()
    );
    // Every occurrence of the Rison syntax characters is kept.
    assert_eq!(
        utilify_rison::uri_encode("(a:b,c:d,e:'x@y$z/w')"),
        "(a:b,c:d,e:'x@y$z/w')"
    );
    assert_eq!(utilify_rison::uri_encode("a  b+c%"), "a++b%2Bc%25");
}

#[test]
fn forms_through_options() {
    let o = DecodeOptions::SPEC.form(Form::ORison);
    assert_eq!(o.decode("a:!(1,2)"), Ok(json(r#"{"a":[1,2]}"#)));
    let a = EncodeOptions::SPEC.form(Form::ARison).uri(true);
    assert_eq!(a.encode(&json(r#"["a b","c"]"#)).as_deref(), Ok("'a+b',c"));
}

/// The specification's data model is JSON's: an object is a set of
/// name/value pairs, and no name is special. `__proto__` is an ordinary key
/// whatever its value, however often it repeats and
/// at any depth (a duplicate key keeps its first position and the last
/// value).
#[test]
fn proto_is_an_ordinary_key() {
    for (rison, expected) in [
        ("(__proto__:1)", r#"{"__proto__":1}"#),
        ("('__proto__':1)", r#"{"__proto__":1}"#),
        ("(__proto__:!n)", r#"{"__proto__":null}"#),
        ("(__proto__:'x')", r#"{"__proto__":"x"}"#),
        ("(__proto__:(a:1))", r#"{"__proto__":{"a":1}}"#),
        ("(__proto__:!(1,2))", r#"{"__proto__":[1,2]}"#),
        ("(__proto__:!n,__proto__:1)", r#"{"__proto__":1}"#),
        ("(__proto__:1,__proto__:!n)", r#"{"__proto__":null}"#),
        ("(__proto__:(a:1),__proto__:2)", r#"{"__proto__":2}"#),
        ("(__proto__:1,a:2,__proto__:3)", r#"{"__proto__":3,"a":2}"#),
        (
            "(a:(__proto__:!n,__proto__:(__proto__:1)))",
            r#"{"a":{"__proto__":{"__proto__":1}}}"#,
        ),
        ("!((__proto__:1))", r#"[{"__proto__":1}]"#),
    ] {
        let v = decode(rison).unwrap_or_else(|e| panic!("{rison}: {e}"));
        assert_eq!(v, json(expected), "{rison}");
        // And back: the key survives encoding.
        assert_eq!(decode(&encode(&v).unwrap()), Ok(v), "{rison}");
    }
    assert_eq!(
        decode_object("__proto__:!n,__proto__:1"),
        Ok(json(r#"{"__proto__":1}"#))
    );
    assert_eq!(
        encode(&json(r#"{"__proto__":null,"a":1}"#)).unwrap(),
        "(__proto__:!n,a:1)"
    );
}

/// `key = id | string`: an object or other value is not a key.
#[test]
fn keys_are_ids_or_strings() {
    for (rison, position) in [
        ("((toString:1):2)", 1),
        ("((a:1):2)", 1),
        ("(!(1):2)", 1),
        ("(!t:1)", 1),
        ("(1:2)", 1),
    ] {
        let e = decode(rison).unwrap_err();
        assert!(
            matches!(
                e.kind(),
                ErrorKind::UnexpectedChar {
                    expected: Expected::Key,
                    ..
                }
            ),
            "{rison}: {e:?}"
        );
        assert_eq!(e.offset(), Some(position), "{rison}");
    }
}

/// `utilify_js_json::Value` conversions (JavaScript semantics).
#[cfg(feature = "utilify-js-json")]
#[test]
#[allow(deprecated)]
fn utilify_js_json_conversions() {
    let j =
        utilify_js_json::json_parse(r#"{"a": [1, 2.5, "x", null, true], "big": 1e21}"#).unwrap();
    let v = Value::try_from(&j).unwrap();
    assert_eq!(v.to_string(), "(a:!(1,2.5,x,!n,!t),big:1e21)");
    assert_eq!(v["a"][0].as_u64(), Some(1));
    assert_eq!(utilify_js_json::Value::from(&v), j);
    let lone = utilify_js_json::json_parse(r#"["\ud800"]"#).unwrap();
    assert_eq!(
        Value::try_from(&lone).unwrap_err().kind(),
        &ErrorKind::LoneSurrogate { code_unit: 0xD800 }
    );
    let inf = utilify_js_json::json_parse("[1e400]").unwrap();
    assert_eq!(
        Value::try_from(inf).unwrap_err().kind(),
        &ErrorKind::NonFiniteNumber
    );
}
