//! serde helper modules through `serde_json`.

#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)]

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct All {
    #[serde(with = "utilify_base85::serde::ascii85")]
    a: Vec<u8>,
    #[serde(with = "utilify_base85::serde::adobe")]
    b: Box<[u8]>,
    #[serde(with = "utilify_base85::serde::btoa")]
    c: Vec<u8>,
    #[serde(with = "utilify_base85::serde::z85")]
    d: [u8; 8],
    #[serde(with = "utilify_base85::serde::z85_padded")]
    e: Vec<u8>,
    #[serde(with = "utilify_base85::serde::rfc1924")]
    f: Vec<u8>,
    #[serde(with = "utilify_base85::serde::ascii85_bare::option")]
    g: Option<Vec<u8>>,
    #[serde(with = "utilify_base85::serde::z85::option", default)]
    h: Option<[u8; 4]>,
}

fn sample() -> All {
    All {
        a: b"Hello World!".to_vec(),
        b: b"\0\0\0\0x".to_vec().into_boxed_slice(),
        c: b"    four".to_vec(),
        d: [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B],
        e: b"odd".to_vec(),
        f: b"any data".to_vec(),
        g: Some(vec![0; 4]),
        h: None,
    }
}

#[test]
fn round_trip_json() {
    let v = sample();
    let json = serde_json::to_string(&v).unwrap();
    assert_eq!(
        json,
        r#"{"a":"87cURD]i,\"Ebo80~>","b":"<~zGQ~>","c":"yAoDg4","d":"HelloWorld","e":"z!9w","f":"VQzUKWMOn+","g":"z","h":null}"#
    );
    assert_eq!(serde_json::from_str::<All>(&json).unwrap(), v);
    let mut v2 = sample();
    v2.g = None;
    v2.h = Some([0; 4]);
    let json = serde_json::to_string(&v2).unwrap();
    assert!(json.contains(r#""g":null,"h":"00000""#));
    assert_eq!(serde_json::from_str::<All>(&json).unwrap(), v2);
}

#[test]
fn missing_option_defaults() {
    let json = r#"{"a":"~>","b":"<~~>","c":"","d":"0000000000","e":"","f":"","g":null}"#;
    let v: All = serde_json::from_str(json).unwrap();
    assert_eq!(v.h, None);
    assert_eq!(v.d, [0; 8]);
}

#[test]
fn errors_carry_positions() {
    #[derive(Deserialize, Debug)]
    struct One {
        #[serde(with = "utilify_base85::serde::ascii85")]
        #[allow(dead_code)]
        a: Vec<u8>,
    }
    let err = serde_json::from_str::<One>(r#"{"a":"87cUv"}"#).unwrap_err();
    assert!(
        err.to_string().contains("invalid character 'v' at index 4"),
        "{err}"
    );

    #[derive(Deserialize, Debug)]
    struct Fixed {
        #[serde(with = "utilify_base85::serde::z85")]
        #[allow(dead_code)]
        a: [u8; 4],
    }
    let err = serde_json::from_str::<Fixed>(r#"{"a":"HelloWorld"}"#).unwrap_err();
    assert!(err.to_string().contains("invalid length 8"), "{err}");
    let err = serde_json::from_str::<Fixed>(r#"{"a":5}"#).unwrap_err();
    assert!(err.to_string().contains("a base-85 string"), "{err}");

    #[derive(Serialize)]
    struct Odd {
        #[serde(with = "utilify_base85::serde::z85")]
        a: Vec<u8>,
    }
    let err = serde_json::to_string(&Odd { a: vec![1, 2, 3] }).unwrap_err();
    assert!(err.to_string().contains("not a multiple of 4"), "{err}");
}

#[test]
fn custom_options() {
    use utilify_base85::Options;
    const OPTS: Options = Options::ADOBE.line_width(10);
    fn ser<S: serde::Serializer>(v: &Vec<u8>, s: S) -> Result<S::Ok, S::Error> {
        utilify_base85::serde::serialize_with(&OPTS, v, s)
    }
    fn de<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        utilify_base85::serde::deserialize_with(&OPTS, d)
    }
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Doc {
        #[serde(serialize_with = "ser", deserialize_with = "de")]
        body: Vec<u8>,
    }
    let doc = Doc {
        body: b"Hello World!".to_vec(),
    };
    let json = serde_json::to_string(&doc).unwrap();
    assert_eq!(json, r#"{"body":"<~87cURD]i\n,\"Ebo80~>"}"#);
    assert_eq!(serde_json::from_str::<Doc>(&json).unwrap(), doc);
}

#[test]
fn bytes_input_is_accepted() {
    use serde::de::IntoDeserializer;
    use serde::de::value::{BytesDeserializer, Error};
    let d: BytesDeserializer<'_, Error> = b"z"[..].into_deserializer();
    let v: Vec<u8> = utilify_base85::serde::ascii85_bare::deserialize(d).unwrap();
    assert_eq!(v, [0; 4]);
}
