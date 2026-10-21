//! serde helpers, through serde_json.
#![cfg(feature = "serde")]

use serde::{Deserialize, Serialize};
use utilify_base58::{Alphabet, Limits};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    #[serde(with = "utilify_base58::serde")]
    bytes: Vec<u8>,
    #[serde(with = "utilify_base58::serde")]
    fixed: [u8; 3],
    #[serde(with = "utilify_base58::serde")]
    boxed: Box<[u8]>,
    #[serde(with = "utilify_base58::serde::option", default)]
    maybe: Option<Vec<u8>>,
}

fn record() -> Record {
    Record {
        bytes: b"Hello World!".to_vec(),
        fixed: [0, 0, 1],
        boxed: Box::new([1, 0]),
        maybe: Some(vec![0x28, 0x7f, 0xb4, 0xcd]),
    }
}

#[test]
fn round_trip() {
    let json = serde_json::to_string(&record()).expect("serialize");
    assert_eq!(
        json,
        r#"{"bytes":"2NEpo7TZRRrLZSi2U","fixed":"112","boxed":"5R","maybe":"233QC4"}"#
    );
    assert_eq!(
        serde_json::from_str::<Record>(&json).expect("deserialize"),
        record()
    );

    let none = Record {
        maybe: None,
        ..record()
    };
    let json = serde_json::to_string(&none).expect("serialize");
    assert!(json.ends_with(r#""maybe":null}"#));
    assert_eq!(
        serde_json::from_str::<Record>(&json).expect("deserialize"),
        none
    );
    // A missing optional field with `default`.
    let json = r#"{"bytes":"","fixed":"112","boxed":""}"#;
    let r: Record = serde_json::from_str(json).expect("deserialize");
    assert_eq!((r.bytes.len(), r.maybe), (0, None));
}

#[test]
fn value_round_trip() {
    let v = serde_json::to_value(record()).expect("to_value");
    assert_eq!(
        serde_json::from_value::<Record>(v).expect("from_value"),
        record()
    );
}

#[test]
fn errors() {
    let bad = r#"{"bytes":"2NE0","fixed":"112","boxed":""}"#;
    let e = serde_json::from_str::<Record>(bad).expect_err("invalid");
    assert!(
        e.to_string()
            .starts_with("character '0' at position 3 is not in the alphabet"),
        "{e}"
    );
    // Wrong length for a fixed array.
    let bad = r#"{"bytes":"","fixed":"11","boxed":""}"#;
    let e = serde_json::from_str::<Record>(bad).expect_err("length");
    assert!(e.to_string().contains("invalid length 2"), "{e}");
    // Not a string.
    let bad = r#"{"bytes":5,"fixed":"112","boxed":""}"#;
    let e = serde_json::from_str::<Record>(bad).expect_err("type");
    assert!(e.to_string().contains("a Base58 string"), "{e}");
}

#[test]
fn default_limit_applies() {
    let limit = Limits::DEFAULT.max_input_len();
    let ok = format!(
        r#"{{"bytes":"{}","fixed":"112","boxed":""}}"#,
        "1".repeat(limit)
    );
    let r: Record = serde_json::from_str(&ok).expect("at the limit");
    assert_eq!(r.bytes.len(), limit);
    let long = format!(
        r#"{{"bytes":"{}","fixed":"112","boxed":""}}"#,
        "1".repeat(limit + 1)
    );
    let e = serde_json::from_str::<Record>(&long).expect_err("over the limit");
    assert!(e.to_string().contains("limit of 1048576 bytes"), "{e}");
}

mod ripple_short {
    use utilify_base58::{Alphabet, Limits};

    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        utilify_base58::serde::serialize_with_alphabet(&Alphabet::RIPPLE, v, s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let limits = Limits::new().with_max_input_len(8);
        utilify_base58::serde::deserialize_with_alphabet(&Alphabet::RIPPLE, limits, d)
    }
}

mod flickr_opt {
    use utilify_base58::{Alphabet, Limits};

    pub fn serialize<S: serde::Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        utilify_base58::serde::option::serialize_with_alphabet(&Alphabet::FLICKR, v, s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<u8>>, D::Error> {
        utilify_base58::serde::option::deserialize_with_alphabet(
            &Alphabet::FLICKR,
            Limits::DEFAULT,
            d,
        )
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Custom {
    #[serde(with = "ripple_short")]
    account: Vec<u8>,
    #[serde(with = "flickr_opt")]
    photo: Option<Vec<u8>>,
}

#[test]
fn custom_alphabet_and_limits() {
    let c = Custom {
        account: vec![0, 0, 1],
        photo: Some(vec![0, 0xff]),
    };
    let json = serde_json::to_string(&c).expect("serialize");
    let expected = format!(
        r#"{{"account":"{}","photo":"{}"}}"#,
        Alphabet::RIPPLE.encode(&[0, 0, 1]),
        Alphabet::FLICKR.encode(&[0, 0xff])
    );
    assert_eq!(json, expected);
    assert_eq!(
        serde_json::from_str::<Custom>(&json).expect("deserialize"),
        c
    );
    let long = r#"{"account":"rrrrrrrrr","photo":null}"#;
    assert!(serde_json::from_str::<Custom>(long).is_err());
}

#[cfg(feature = "check")]
#[test]
fn check_helpers() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Address {
        #[serde(with = "utilify_base58::serde::check")]
        p2pkh: Vec<u8>,
        #[serde(with = "utilify_base58::serde::check::option")]
        change: Option<Vec<u8>>,
    }
    let payload = vec![0x00; 21];
    let a = Address {
        p2pkh: payload.clone(),
        change: None,
    };
    let json = serde_json::to_string(&a).expect("serialize");
    assert_eq!(
        json,
        format!(
            r#"{{"p2pkh":"{}","change":null}}"#,
            utilify_base58::encode_check(&payload)
        )
    );
    assert_eq!(
        serde_json::from_str::<Address>(&json).expect("deserialize"),
        a
    );
    let some = Address {
        change: Some(vec![5, 6]),
        ..a
    };
    let json = serde_json::to_string(&some).expect("serialize");
    assert_eq!(
        serde_json::from_str::<Address>(&json).expect("deserialize"),
        some
    );

    let bad = r#"{"p2pkh":"1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNb","change":null}"#;
    let e = serde_json::from_str::<Address>(bad).expect_err("checksum");
    assert!(e.to_string().contains("checksum mismatch"), "{e}");
}
