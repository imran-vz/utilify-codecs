//! The serde field helpers.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used)]

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Record {
    #[serde(with = "utilify_hexdump::serde::hex")]
    digest: [u8; 4],
    #[serde(with = "utilify_hexdump::serde::colon")]
    mac: Vec<u8>,
    #[serde(with = "utilify_hexdump::serde::hex")]
    boxed: Box<[u8]>,
}

fn sample() -> Record {
    Record {
        digest: [0xde, 0xad, 0xbe, 0xef],
        mac: vec![0x00, 0x1b, 0x63, 0x84, 0x45, 0xe6],
        boxed: Box::new([]),
    }
}

#[test]
fn round_trip() {
    let json = serde_json::to_string(&sample()).unwrap();
    assert_eq!(
        json,
        r#"{"digest":"deadbeef","mac":"00:1b:63:84:45:e6","boxed":""}"#
    );
    assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), sample());
    // Either case.
    let upper = json.replace("deadbeef", "DEADBEEF").replace("1b", "1B");
    assert_eq!(serde_json::from_str::<Record>(&upper).unwrap(), sample());
    // From a borrowed reader too.
    let v: Record = serde_json::from_reader(json.as_bytes()).unwrap();
    assert_eq!(v, sample());
}

#[test]
fn errors() {
    let bad = r#"{"digest":"deadbeeg","mac":"00","boxed":""}"#;
    let e = serde_json::from_str::<Record>(bad).unwrap_err().to_string();
    assert!(
        e.contains("line 1, column 8: expected a hex digit, found 'g'"),
        "{e}"
    );
    let short = r#"{"digest":"dead","mac":"00","boxed":""}"#;
    let e = serde_json::from_str::<Record>(short)
        .unwrap_err()
        .to_string();
    assert!(e.contains("invalid length 2"), "{e}");
    // The module's delimiter only.
    let wrong = r#"{"digest":"deadbeef","mac":"00 1b","boxed":""}"#;
    assert!(serde_json::from_str::<Record>(wrong).is_err());
    let not_str = r#"{"digest":[1,2,3,4],"mac":"00","boxed":""}"#;
    let e = serde_json::from_str::<Record>(not_str)
        .unwrap_err()
        .to_string();
    assert!(e.contains("a hex string (none delimiter)"), "{e}");
}
