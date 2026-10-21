//! The items utilify-rfc2047 uses keep their signatures and behaviour.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use utilify_codepages::{CodePage, Error, OnError, Options};

#[test]
fn rfc2047_surface() {
    // Free functions with owned results.
    let s: Result<String, Error> = utilify_codepages::decode(65001, b"ok", &Options::STRICT);
    assert_eq!(s.unwrap(), "ok");
    let b: Result<Vec<u8>, Error> = utilify_codepages::encode(65001, "ok", &Options::new());
    assert_eq!(b.unwrap(), b"ok");
    // Options presets and builder.
    const STRICT: Options = Options::STRICT;
    let o = Options::new().with_on_error(OnError::Replace);
    assert_eq!(o.on_error, OnError::Replace);
    assert_eq!(STRICT, Options::new());
    // Error variants constructed and matched by field.
    let e = Error::Undecodable {
        code_page: 932,
        position: 1,
        length: 2,
    };
    match e {
        Error::Undecodable {
            code_page,
            position,
            length,
        } => assert_eq!((code_page, position, length), (932, 1, 2)),
        _ => panic!(),
    }
    match utilify_codepages::encode(20127, "aé", &Options::STRICT) {
        Err(Error::Unencodable {
            character,
            position,
            ..
        }) => assert_eq!((character, position), ('é', 1)),
        r => panic!("{r:?}"),
    }
    assert_eq!(
        utilify_codepages::decode(1, b"", &Options::STRICT),
        Err(Error::UnknownCodePage(1))
    );
    // OnError is matched with a wildcard arm (it is non_exhaustive).
    let r = match OnError::ReplaceWith('x') {
        OnError::Fail => 0,
        OnError::ReplaceWith(_) => 1,
        _ => 2,
    };
    assert_eq!(r, 1);
    assert!(CodePage::new(65001).is_some());
    // Used as an error source.
    let _: &(dyn std::error::Error + Send + Sync + 'static) = &e;
    let _ = e.clone();
}

#[cfg(feature = "cjk")]
#[test]
fn rfc2047_charsets_behave_the_same() {
    let o = Options::STRICT;
    assert_eq!(
        utilify_codepages::decode(50220, b"\x1b$B$\"\x1b(B", &o).unwrap(),
        "あ"
    );
    assert_eq!(
        utilify_codepages::encode(50225, "한", &o).unwrap(),
        b"\x1b$)C\x0eGQ\x0f"
    );
    assert_eq!(
        utilify_codepages::encode(52936, "~中", &o).unwrap(),
        b"~~~{VP~}"
    );
    assert_eq!(
        utilify_codepages::encode(65000, "\u{263A}", &o).unwrap(),
        b"+Jjo-"
    );
    assert_eq!(
        utilify_codepages::decode(936, b"\x81", &o),
        Err(Error::Undecodable {
            code_page: 936,
            position: 0,
            length: 1
        })
    );
}
