//! The `serde` helper modules.

#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)]

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Record {
    #[serde(with = "utilify_base92::serde")]
    data: Vec<u8>,
    #[serde(with = "utilify_base92::serde")]
    tag: [u8; 2],
    #[serde(with = "utilify_base92::serde")]
    boxed: Box<[u8]>,
    #[serde(with = "utilify_base92::serde::option", default)]
    extra: Option<Vec<u8>>,
}

#[test]
fn json_round_trip() {
    let r = Record {
        data: b"hello world".to_vec(),
        tag: *b"ok",
        boxed: Box::from(&b""[..]),
        extra: Some(vec![0x61, 0xf2, 0x05, 0x99, 0x42]),
    };
    let json = serde_json::to_string(&r).unwrap();
    assert_eq!(
        json,
        r#"{"data":"Fc_$aOTdKnsM*k","tag":"I2:","boxed":"~","extra":"DJ8gER!"}"#
    );
    assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), r);

    let none = Record { extra: None, ..r };
    let json = serde_json::to_string(&none).unwrap();
    assert!(json.ends_with(r#""extra":null}"#));
    assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), none);
    // A missing optional field reads as None.
    let json = r#"{"data":"","tag":"I2:","boxed":"~"}"#;
    let r: Record = serde_json::from_str(json).unwrap();
    assert_eq!((r.data, r.extra), (Vec::new(), None));
}

#[test]
fn owned_and_escaped_strings() {
    // An escape forces serde_json to hand over an owned string.
    let json = r#"{"data":"Fc_$aOTdKnsM*k","tag":"I2:","boxed":"D,"}"#;
    let r: Record = serde_json::from_str(json).unwrap();
    assert_eq!(r.data, b"hello world");
    assert_eq!(&*r.boxed, b"a");
    let from_value: Record = serde_json::from_value(serde_json::json!({
        "data": "D,", "tag": "I2:", "boxed": "~", "extra": "D,"
    }))
    .unwrap();
    assert_eq!(from_value.extra.as_deref(), Some(&b"a"[..]));
}

#[test]
fn errors() {
    let bad = r#"{"data":"D-","tag":"I2:","boxed":"~"}"#;
    let e = serde_json::from_str::<Record>(bad).unwrap_err().to_string();
    assert!(
        e.starts_with("invalid base92: base92 group at position 0 has non-zero padding bits"),
        "{e}"
    );
    let wrong_size = r#"{"data":"","tag":"D,","boxed":"~"}"#;
    let e = serde_json::from_str::<Record>(wrong_size)
        .unwrap_err()
        .to_string();
    assert!(
        e.starts_with("invalid length 1, expected a base92 string"),
        "{e}"
    );
    let not_a_string = r#"{"data":5,"tag":"I2:","boxed":"~"}"#;
    let e = serde_json::from_str::<Record>(not_a_string)
        .unwrap_err()
        .to_string();
    assert!(e.contains("expected a base92 string"), "{e}");
    let bad_option = r#"{"data":"","tag":"I2:","boxed":"~","extra":"}}"}"#;
    assert!(serde_json::from_str::<Record>(bad_option).is_err());
}

#[test]
fn byte_strings_are_read_as_text() {
    use serde::de::IntoDeserializer;
    use serde::de::value::{BytesDeserializer, Error};
    let d: BytesDeserializer<'_, Error> = BytesDeserializer::new(b"D,");
    let v: Vec<u8> = utilify_base92::serde::deserialize(d).unwrap();
    assert_eq!(v, b"a");
    let d = IntoDeserializer::<Error>::into_deserializer("Fc_$aOTdKnsM*k");
    let v: Vec<u8> = utilify_base92::serde::deserialize(d).unwrap();
    assert_eq!(v, b"hello world");
}
