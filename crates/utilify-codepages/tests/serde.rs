//! serde impls and the `Encoded` helper.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
#![cfg(feature = "serde")]

use serde::{Deserialize, Serialize};
use utilify_codepages::{BomHandling, CodePage, OnError, Options};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Rec {
    page: CodePage,
    options: Options,
    #[serde(with = "utilify_codepages::serde::Encoded::<1201>")]
    text: String,
    #[serde(with = "utilify_codepages::serde::Encoded::<65001>")]
    boxed: Box<str>,
}

#[test]
fn round_trips() {
    let r = Rec {
        page: CodePage::new(65000).unwrap(),
        options: Options::new()
            .with_on_error(OnError::ReplaceWith('x'))
            .with_bom(BomHandling::Sniff),
        text: "hé😀".into(),
        boxed: "ok".into(),
    };
    let json = serde_json::to_string(&r).unwrap();
    assert_eq!(serde_json::from_str::<Rec>(&json).unwrap(), r);
    assert!(json.starts_with(r#"{"page":65000,"options":{"on_error":{"ReplaceWith":"x"},"bom":"Sniff","accept_unterminated":false},"text":[0,104,0,233,"#));
}

#[test]
fn code_page_from_names_and_numbers() {
    assert_eq!(
        serde_json::from_str::<CodePage>("1201").unwrap().number(),
        1201
    );
    assert_eq!(
        serde_json::from_str::<CodePage>(r#""utf-8""#)
            .unwrap()
            .number(),
        65001
    );
    assert_eq!(
        serde_json::from_str::<CodePage>(r#""65000""#)
            .unwrap()
            .number(),
        65000
    );
    assert!(serde_json::from_str::<CodePage>("7").is_err());
    assert!(serde_json::from_str::<CodePage>("-1").is_err());
    assert!(serde_json::from_str::<CodePage>(r#""nope""#).is_err());
    // Options fields default.
    assert_eq!(
        serde_json::from_str::<Options>("{}").unwrap(),
        Options::STRICT
    );
}

#[derive(Serialize, Deserialize, Debug)]
struct Ascii {
    #[serde(with = "utilify_codepages::serde::Encoded::<20127>")]
    t: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct Missing {
    #[serde(with = "utilify_codepages::serde::Encoded::<1>")]
    t: String,
}

#[test]
fn errors() {
    assert!(serde_json::to_string(&Ascii { t: "é".into() }).is_err());
    assert!(serde_json::from_str::<Ascii>(r#"{"t":[255]}"#).is_err());
    // serde_json hands a string to `deserialize_bytes` as its UTF-8 bytes.
    assert_eq!(
        serde_json::from_str::<Ascii>(r#"{"t":"text"}"#).unwrap().t,
        "text"
    );
    assert!(serde_json::from_str::<Ascii>(r#"{"t":5}"#).is_err());
    assert!(serde_json::to_string(&Missing { t: "x".into() }).is_err());
}
