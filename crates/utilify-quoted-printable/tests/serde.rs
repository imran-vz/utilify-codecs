//! serde helper modules.
#![cfg(feature = "serde")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

use proptest::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Record {
    #[serde(with = "utilify_quoted_printable::serde")]
    strict: Vec<u8>,
    #[serde(with = "utilify_quoted_printable::serde::lenient")]
    lenient: Box<[u8]>,
    #[serde(with = "utilify_quoted_printable::serde::q")]
    q: Vec<u8>,
}

#[test]
fn json_round_trip() {
    let record = Record {
        strict: b"caf\xE9 = 3 \r\nend".to_vec(),
        lenient: b"\x00\xFF".to_vec().into_boxed_slice(),
        q: b"Andr\xE9 M?".to_vec(),
    };
    let json = serde_json::to_string(&record).unwrap();
    assert_eq!(
        json,
        r#"{"strict":"caf=E9 =3D 3 =0D=0Aend","lenient":"=00=FF","q":"Andr=E9_M=3F"}"#
    );
    assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), record);
}

/// Review case: CR and LF in bytes are data, not line breaks.
#[test]
fn line_breaks_in_bytes_round_trip() {
    for bytes in [&b"a\nb"[..], b"a\r\nb", b"\r", b"x \n"] {
        let record = Record {
            strict: bytes.to_vec(),
            lenient: bytes.to_vec().into_boxed_slice(),
            q: bytes.to_vec(),
        };
        let json = serde_json::to_string(&record).unwrap();
        assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), record);
    }
}

#[test]
fn invalid_input() {
    let error = serde_json::from_str::<Record>(r#"{"strict":"=zz","lenient":"","q":""}"#)
        .unwrap_err()
        .to_string();
    assert!(error.contains("invalid escape at byte 0"), "{error}");
    let record: Record =
        serde_json::from_str(r#"{"strict":"","lenient":"=zz=3d","q":"a"}"#).unwrap();
    assert_eq!(&*record.lenient, b"=zz=");
    let error = serde_json::from_str::<Record>(r#"{"strict":"","lenient":"","q":"a b"}"#)
        .unwrap_err()
        .to_string();
    assert!(error.contains("must be encoded"), "{error}");
    assert!(serde_json::from_str::<Record>(r#"{"strict":1,"lenient":"","q":""}"#).is_err());
}

#[test]
fn accepts_bytes() {
    // serde_json hands byte arrays to visit_seq, not visit_bytes, so drive
    // the visitor with a bytes deserializer directly.
    use serde::de::IntoDeserializer;
    use serde::de::value::{BytesDeserializer, Error as ValueError};
    let d: BytesDeserializer<'_, ValueError> = b"a=3D".as_slice().into_deserializer();
    let bytes: Vec<u8> = utilify_quoted_printable::serde::deserialize(d).unwrap();
    assert_eq!(bytes, b"a=");
}

proptest! {
    #[test]
    fn round_trip(strict in prop::collection::vec(prop_oneof![any::<u8>(), Just(b'\n'), Just(b'\r'), Just(b' ')], 0..200),
                  q in prop::collection::vec(any::<u8>(), 0..50)) {
        let record = Record { lenient: strict.clone().into_boxed_slice(), strict, q };
        let json = serde_json::to_string(&record).unwrap();
        let back: Record = serde_json::from_str(&json).unwrap();
        // Binary mode: every byte string round-trips exactly.
        prop_assert_eq!(back, record);
    }
}
