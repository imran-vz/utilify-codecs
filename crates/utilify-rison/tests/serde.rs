//! The serde data format: every data-model shape, borrowing, forms,
//! sorting, errors with positions, and `serde_json` interop.

#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use utilify_rison::{
    DecodeOptions, EncodeOptions, ErrorKind, Expected, Form, Serializer, Value, from_str,
    from_str_array, from_str_object, from_value, to_string, to_string_array, to_string_object,
    to_string_with, to_value,
};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Unit,
    Newtype(i32),
    Tuple(u8, String),
    Struct { w: f64, h: f64 },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Unit;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Wrapper(String);

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Pair(i8, bool);

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct All {
    t: bool,
    i: i64,
    u: u64,
    big: i128,
    ubig: u128,
    f: f64,
    f32: f32,
    c: char,
    s: String,
    o: Option<u8>,
    n: Option<u8>,
    unit: (),
    unit_struct: Unit,
    wrapper: Wrapper,
    pair: Pair,
    tuple: (u8, String, ()),
    v: Vec<Shape>,
    m: BTreeMap<u32, String>,
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
}

fn all() -> All {
    All {
        t: true,
        i: -5,
        u: u64::MAX,
        big: -170141183460469231731687303715884105728,
        ubig: 340282366920938463463374607431768211455,
        f: 1e21,
        f32: 1.1,
        c: '!',
        s: "it's a b".into(),
        o: Some(3),
        n: None,
        unit: (),
        unit_struct: Unit,
        wrapper: Wrapper("w".into()),
        pair: Pair(-1, false),
        tuple: (1, "-x".into(), ()),
        v: vec![
            Shape::Unit,
            Shape::Newtype(7),
            Shape::Tuple(1, "z".into()),
            Shape::Struct { w: 0.5, h: 2.0 },
        ],
        m: BTreeMap::from([(1, "one".into()), (10, "ten".into())]),
        bytes: vec![0, 255],
    }
}

const ALL_STREAMED: &str = "(t:!t,i:-5,u:18446744073709551615,\
big:-170141183460469231731687303715884105728,\
ubig:340282366920938463463374607431768211455,f:1e21,f32:1.1,c:'!!',\
s:'it!'s a b',o:3,n:!n,unit:!n,unit_struct:!n,wrapper:w,pair:!(-1,!f),\
tuple:!(1,'-x',!n),v:!(Unit,(Newtype:7),(Tuple:!(1,z)),(Struct:(w:0.5,h:2))),\
m:('1':one,'10':ten),bytes:!(0,255))";

#[test]
fn every_shape_round_trips_streaming() {
    let opts = EncodeOptions::SPEC.sort_keys(false);
    let text = to_string_with(&all(), &opts).unwrap();
    assert_eq!(text, ALL_STREAMED);
    assert_eq!(from_str::<All>(&text).unwrap(), all());
}

#[test]
fn every_shape_round_trips_sorted() {
    // The sorted path builds a Value, which keeps 128-bit integers.
    let text = to_string(&all()).unwrap();
    assert_eq!(
        utilify_rison::decode(&text).unwrap(),
        utilify_rison::decode(ALL_STREAMED).unwrap()
    );
    assert_eq!(from_str::<All>(&text).unwrap(), all());
    let shapes = vec![Shape::Struct { w: 1.0, h: 0.25 }, Shape::Unit];
    assert_eq!(to_string(&shapes).unwrap(), "!((Struct:(h:0.25,w:1)),Unit)");
}

#[test]
fn sorted_keys_follow_the_specification() {
    #[derive(Serialize)]
    struct S {
        zeta: u8,
        alpha: u8,
        #[serde(rename = "😀")]
        emoji: u8,
        #[serde(rename = "\u{ffff}")]
        last_bmp: u8,
    }
    let s = S {
        zeta: 1,
        alpha: 2,
        emoji: 3,
        last_bmp: 4,
    };
    // UTF-16 order: U+1F600 (a surrogate pair, 0xD83D…) sorts before U+FFFF.
    assert_eq!(to_string(&s).unwrap(), "(alpha:2,zeta:1,😀:3,\u{ffff}:4)");
    let mut out = String::new();
    s.serialize(&mut Serializer::new(&mut out)).unwrap();
    assert_eq!(out, "(zeta:1,alpha:2,😀:3,\u{ffff}:4)");
    // A Value streams in its Map's code point order (fuzz regression: this
    // differs from the sorted output, and both decode to the same value).
    let v: Value = "(😀:1,\u{ffff}:2)".parse().unwrap();
    let streamed = to_string_with(&v, &EncodeOptions::SPEC.sort_keys(false)).unwrap();
    assert_eq!(streamed, "(\u{ffff}:2,😀:1)");
    assert_eq!(to_string(&v).unwrap(), "(😀:1,\u{ffff}:2)");
    assert_eq!(utilify_rison::decode(&streamed).unwrap(), v);
}

#[test]
fn borrowed_strings() {
    #[derive(Deserialize)]
    struct B<'a> {
        #[serde(borrow)]
        id: &'a str,
        #[serde(borrow)]
        quoted: &'a str,
        #[serde(borrow)]
        escaped: Cow<'a, str>,
        #[serde(borrow)]
        plain: Cow<'a, str>,
    }
    let text = "(id:/a/b,quoted:'x y',escaped:'it!'s',plain:'z')";
    let b: B = from_str(text).unwrap();
    assert_eq!((b.id, b.quoted), ("/a/b", "x y"));
    assert!(matches!(b.escaped, Cow::Owned(ref s) if s == "it's"));
    assert!(matches!(b.plain, Cow::Borrowed("z")));
    // An escaped string cannot be borrowed as &str.
    #[derive(Debug, Deserialize)]
    struct Strict<'a> {
        #[allow(dead_code)]
        s: &'a str,
    }
    assert!(from_str::<Strict>("(s:'a!!')").is_err());
}

#[test]
fn o_and_a_rison() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Page {
        q: String,
        start: u32,
        filters: Option<Vec<String>>,
    }
    let p = Page {
        q: "*".into(),
        start: 10,
        filters: None,
    };
    assert_eq!(to_string_object(&p).unwrap(), "filters:!n,q:'*',start:10");
    assert_eq!(from_str_object::<Page>("q:'*',start:10").unwrap(), {
        Page {
            q: "*".into(),
            start: 10,
            filters: None,
        }
    });
    assert_eq!(
        from_str_object::<HashMap<String, u8>>("").unwrap(),
        HashMap::new()
    );
    assert_eq!(to_string_array(&("a", 1, [true])).unwrap(), "a,1,!(!t)");
    assert_eq!(
        from_str_array::<(String, u8, Vec<bool>)>("a,1,!(!t)").unwrap(),
        ("a".into(), 1, vec![true])
    );
    assert_eq!(from_str_array::<Vec<u8>>("").unwrap(), Vec::<u8>::new());
    // An enum as O-Rison: `Variant:content`.
    assert_eq!(to_string_object(&Shape::Newtype(3)).unwrap(), "Newtype:3");
    let opts = EncodeOptions::SPEC.form(Form::ORison).sort_keys(false);
    assert_eq!(
        to_string_with(&Shape::Struct { w: 1.0, h: 2.0 }, &opts).unwrap(),
        "Struct:(w:1,h:2)"
    );
    assert_eq!(
        from_str_object::<Shape>("Struct:(w:1,h:2)").unwrap(),
        Shape::Struct { w: 1.0, h: 2.0 }
    );
    assert!(from_str_object::<Shape>("Newtype:1,Unit:!n").is_err());
    // Wrong shapes.
    assert_eq!(
        to_string_object(&[1]).unwrap_err().kind(),
        &ErrorKind::NotAnObject
    );
    assert_eq!(
        to_string_array(&p).unwrap_err().kind(),
        &ErrorKind::NotAnArray
    );
    let streaming = EncodeOptions::SPEC.form(Form::ARison).sort_keys(false);
    assert_eq!(
        to_string_with(&1, &streaming).unwrap_err().kind(),
        &ErrorKind::NotAnArray
    );
}

#[test]
fn uri_output() {
    let opts = EncodeOptions::SPEC.uri(true);
    let v = HashMap::from([("q", "a b?"), ("x", "é")]);
    assert_eq!(to_string_with(&v, &opts).unwrap(), "(q:'a+b%3F',x:%C3%A9)");
    assert_eq!(
        to_string_with(&v, &opts.sort_keys(false)).unwrap().len(),
        "(q:'a+b%3F',x:%C3%A9)".len()
    );
}

#[test]
fn enums() {
    assert_eq!(from_str::<Shape>("Unit").unwrap(), Shape::Unit);
    assert_eq!(from_str::<Shape>("'Unit'").unwrap(), Shape::Unit);
    assert_eq!(from_str::<Shape>("(Unit:!n)").unwrap(), Shape::Unit);
    assert_eq!(
        from_str::<Shape>("(Newtype:-2)").unwrap(),
        Shape::Newtype(-2)
    );
    assert_eq!(
        from_str::<Shape>("(Tuple:!(1,a))").unwrap(),
        Shape::Tuple(1, "a".into())
    );
    assert_eq!(
        from_str::<Shape>("('Struct':(h:1,w:2))").unwrap(),
        Shape::Struct { w: 2.0, h: 1.0 }
    );
    for bad in [
        "(Newtype:1,Unit:!n)",
        "()",
        "!(Unit)",
        "Nope",
        "(Nope:1)",
        "1",
    ] {
        assert!(from_str::<Shape>(bad).is_err(), "{bad}");
    }
    // Enum keys.
    #[derive(Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
    enum K {
        A,
        B,
    }
    let m = BTreeMap::from([(K::B, 1), (K::A, 2)]);
    assert_eq!(to_string(&m).unwrap(), "(A:2,B:1)");
    assert_eq!(from_str::<BTreeMap<K, u8>>("(A:2,B:1)").unwrap(), m);
}

#[test]
fn map_keys() {
    let m = BTreeMap::from([(-1i32, 'a'), (2, 'b')]);
    assert_eq!(to_string(&m).unwrap(), "('-1':a,'2':b)");
    assert_eq!(
        from_str::<BTreeMap<i32, char>>("('-1':a,'2':b)").unwrap(),
        m
    );
    assert!(from_str::<HashMap<u8, u8>>("(x:1)").is_err());
    assert!(from_str::<HashMap<u8, u8>>("('300':1)").is_err());
    let bad = BTreeMap::from([(vec![1], 1)]);
    assert_eq!(
        to_string(&bad).unwrap_err().kind(),
        &ErrorKind::KeyMustBeString
    );
    let opts = EncodeOptions::SPEC.sort_keys(false);
    assert_eq!(
        to_string_with(&bad, &opts).unwrap_err().kind(),
        &ErrorKind::KeyMustBeString
    );
    assert_eq!(
        to_string(&HashMap::from([(true, 1)])).unwrap_err().kind(),
        &ErrorKind::KeyMustBeString
    );
}

#[test]
fn numbers() {
    assert_eq!(
        to_string(&f64::NAN).unwrap_err().kind(),
        &ErrorKind::NonFiniteNumber
    );
    assert_eq!(
        to_string_with(&f32::INFINITY, &EncodeOptions::SPEC.sort_keys(false))
            .unwrap_err()
            .kind(),
        &ErrorKind::NonFiniteNumber
    );
    assert_eq!(to_string(&-0.0).unwrap(), "0");
    assert_eq!(to_string(&1e-7).unwrap(), "1e-7");
    assert_eq!(to_string(&0.1f32).unwrap(), "0.1");
    assert_eq!(from_str::<u8>("255").unwrap(), 255);
    assert!(from_str::<u8>("256").is_err());
    assert!(from_str::<u8>("-1").is_err());
    assert!(from_str::<u32>("1.5").is_err());
    assert_eq!(from_str::<f32>("1.5").unwrap(), 1.5);
    assert_eq!(from_str::<f64>("7").unwrap(), 7.0);
    assert_eq!(from_str::<i128>("-1").unwrap(), -1);
    assert_eq!(from_str::<u128>("1e2").unwrap_or(0), 0); // floats are not u128
    assert_eq!(
        from_str::<u128>("999999999999999999999999999999999999999")
            .unwrap_err()
            .kind(),
        &ErrorKind::NumberOutOfRange
    );
    assert_eq!(
        from_str::<f64>("1e999").unwrap_err().kind(),
        &ErrorKind::NumberOutOfRange
    );
}

#[test]
fn errors_have_positions() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct S {
        a: u8,
        b: String,
    }
    let e = from_str::<S>("(a:1)").unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Message(m) if m.contains("missing field `b`")));
    assert_eq!(e.offset(), Some(5));
    let e = from_str::<S>("(a:x,b:y)").unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Message(_)), "{e:?}");
    assert_eq!(e.offset(), Some(4));
    let e = from_str::<S>("(a:1,b:y").unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::UnexpectedEnd {
            expected: Expected::CommaOrObjectEnd
        }
    );
    let e = from_str::<S>("(a:1,b:y)!").unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::TrailingCharacters);
    assert_eq!(e.offset(), Some(9));
    let e = from_str::<(u8, u8)>("!(1,2,3)").unwrap_err();
    assert_eq!(e.offset(), Some(5));
    assert!(from_str::<(u8, u8)>("!(1)").is_err());
    let e = from_str::<Value>("(a b)").unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::UnexpectedChar {
            found: ' ',
            expected: Expected::Colon
        }
    );
    let e = utilify_rison::from_slice::<Value>(b"'a\xff'").unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::InvalidUtf8, Some(2)));
}

#[test]
fn values_through_serde() {
    let v: Value = "(a:!(1,-2,0.5,'x y',!n,!t),b:())".parse().unwrap();
    assert_eq!(to_value(&v).unwrap(), v);
    assert_eq!(from_value::<Value>(&v).unwrap(), v);
    let j: serde_json::Value = from_value(&v).unwrap();
    assert_eq!(
        j,
        serde_json::json!({"a": [1, -2, 0.5, "x y", null, true], "b": {}})
    );
    let s = serde_json::to_string(&v).unwrap();
    assert_eq!(s, r#"{"a":[1,-2,0.5,"x y",null,true],"b":{}}"#);
    let back: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(back, v);
    // from_value: typed, borrowed, with enums.
    let shapes: Value = "!(Unit,(Newtype:1),(Tuple:!(2,b)),(Struct:(h:1,w:2)))"
        .parse()
        .unwrap();
    let got: Vec<Shape> = from_value(&shapes).unwrap();
    assert_eq!(got[3], Shape::Struct { w: 2.0, h: 1.0 });
    assert_eq!(to_value(&got).unwrap(), shapes);
    let keyed: Value = "('1':a)".parse().unwrap();
    let m: HashMap<u8, &str> = from_value(&keyed).unwrap();
    assert_eq!(m[&1], "a");
}

#[test]
fn readers_and_writers() {
    let mut out = Vec::new();
    utilify_rison::to_writer(&mut out, &(1, "a b")).unwrap();
    assert_eq!(out, b"!(1,'a b')");
    let v: (u8, String) = utilify_rison::from_reader(&out[..]).unwrap();
    assert_eq!(v, (1, "a b".into()));
    let opts = DecodeOptions::SPEC.max_input_len(4);
    let e = utilify_rison::from_reader_with::<_, Value>(&out[..], &opts).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InputTooLarge { limit: 4 });
    assert_eq!(
        utilify_rison::decode_reader(&b"(a:1)"[..]).unwrap()["a"].as_u64(),
        Some(1)
    );
    assert!(
        DecodeOptions::SPEC
            .max_input_len(4)
            .decode_reader(&b"(a:1)"[..])
            .is_err()
    );
    // I/O errors keep their source.
    struct Failing;
    impl std::io::Write for Failing {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let e = utilify_rison::to_writer(Failing, &1).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Io(std::io::ErrorKind::Other));
    assert_eq!(
        std::error::Error::source(&e).unwrap().to_string(),
        "disk full"
    );
    let io: std::io::Error = e.into();
    assert_eq!(io.to_string(), "disk full");
    let e = utilify_rison::encode_to_writer(Failing, &Value::Null).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Io(std::io::ErrorKind::Other));
}

#[test]
fn serde_json_value_round_trip() {
    let j = serde_json::json!({"q": "a b", "n": [1, -1, 1.5, 1e21, null], "o": {"": true}});
    let text = to_string(&j).unwrap();
    assert_eq!(text, "(n:!(1,-1,1.5,1e21,!n),o:('':!t),q:'a b')");
    assert_eq!(from_str::<serde_json::Value>(&text).unwrap(), j);
}

#[test]
fn wide_integers_and_serde_json() {
    // Exact for types that hold them; an error, not rounding, for
    // serde_json::Value, which holds 64-bit integers only.
    let v: Value = from_str("340282366920938463463374607431768211455").unwrap();
    assert_eq!(v.as_number().unwrap().as_u128(), Some(u128::MAX));
    let e = from_str::<serde_json::Value>("!(1,18446744073709551616)").unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Message(m) if m.contains("out of range")));
    assert_eq!(e.offset(), Some(4));
}

#[cfg(feature = "serde_json")]
#[test]
fn serde_json_from_conversions() {
    let j = serde_json::json!({"a": [u64::MAX, i64::MIN, 0.5, "s"], "b": {"c": null}});
    let v = Value::from(j.clone());
    assert_eq!(
        v.to_string(),
        "(a:!(18446744073709551615,-9223372036854775808,0.5,s),b:(c:!n))"
    );
    assert_eq!(serde_json::Value::try_from(v).unwrap(), j);
}

#[test]
fn error_traits() {
    fn assert_traits<T: Send + Sync + Clone + PartialEq + std::error::Error + 'static>() {}
    assert_traits::<utilify_rison::Error>();
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Value>();
    send_sync::<DecodeOptions>();
    send_sync::<utilify_rison::Deserializer<'static>>();
    send_sync::<Serializer<String>>();
}
