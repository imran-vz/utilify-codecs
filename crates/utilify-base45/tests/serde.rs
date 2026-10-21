//! `serde` helper modules.
#![cfg(feature = "serde")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Doc {
    #[serde(with = "utilify_base45::serde")]
    data: Vec<u8>,
    #[serde(with = "utilify_base45::serde")]
    fixed: [u8; 2],
    #[serde(with = "utilify_base45::serde")]
    boxed: Box<[u8]>,
    #[serde(with = "utilify_base45::serde::option", default)]
    maybe: Option<Vec<u8>>,
}

fn doc() -> Doc {
    Doc {
        data: b"Hello!!".to_vec(),
        fixed: *b"AB",
        boxed: b"ietf!".to_vec().into_boxed_slice(),
        maybe: Some(vec![0, 255]),
    }
}

#[test]
fn json_round_trip() {
    let json = serde_json::to_string(&doc()).unwrap();
    assert_eq!(
        json,
        r#"{"data":"%69 VD92EX0","fixed":"BB8","boxed":"QED8WEX0","maybe":"00FGW"}"#
            .replace("00FGW", &utilify_base45::encode(&[0, 255]))
    );
    assert_eq!(serde_json::from_str::<Doc>(&json).unwrap(), doc());
    // From a reader (owned strings rather than borrowed).
    assert_eq!(
        serde_json::from_reader::<_, Doc>(json.as_bytes()).unwrap(),
        doc()
    );
    // Through a `Value` (owned `String`s).
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(serde_json::from_value::<Doc>(v).unwrap(), doc());
}

#[test]
fn options_none_and_missing() {
    let mut d = doc();
    d.maybe = None;
    let json = serde_json::to_string(&d).unwrap();
    assert!(json.ends_with(r#""maybe":null}"#));
    assert_eq!(serde_json::from_str::<Doc>(&json).unwrap(), d);
    let missing = r#"{"data":"","fixed":"BB8","boxed":""}"#;
    let parsed: Doc = serde_json::from_str(missing).unwrap();
    assert_eq!(parsed.maybe, None);
    assert!(parsed.data.is_empty());
}

#[test]
fn errors() {
    let bad = r#"{"data":"BB8GGW","fixed":"BB8","boxed":""}"#;
    let e = serde_json::from_str::<Doc>(bad).unwrap_err().to_string();
    assert!(e.contains("65536") && e.contains("byte 3"), "{e}");
    let wrong_len = r#"{"data":"","fixed":"QED8WEX0","boxed":""}"#;
    let e = serde_json::from_str::<Doc>(wrong_len)
        .unwrap_err()
        .to_string();
    assert!(e.contains("invalid length 5"), "{e}");
    let not_str = r#"{"data":12,"fixed":"BB8","boxed":""}"#;
    let e = serde_json::from_str::<Doc>(not_str)
        .unwrap_err()
        .to_string();
    assert!(e.contains("Base45"), "{e}");
    let bad_opt = r#"{"data":"","fixed":"BB8","boxed":"","maybe":"a"}"#;
    assert!(serde_json::from_str::<Doc>(bad_opt).is_err());
}

#[test]
fn byte_strings_hold_the_text() {
    use serde::de::IntoDeserializer;
    use serde::de::value::{BytesDeserializer, Error};
    let d: BytesDeserializer<'_, Error> = b"BB8"[..].into_deserializer();
    let v: Vec<u8> = utilify_base45::serde::deserialize(d).unwrap();
    assert_eq!(v, b"AB");
}
