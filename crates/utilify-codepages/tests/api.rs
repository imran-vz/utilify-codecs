//! One-shot API details: borrowing, BOM handling, character references,
//! the error accessors.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use std::borrow::Cow;

use utilify_codepages::{Bom, BomHandling, CodePage, Error, ErrorKind, OnError, Options};

fn cp(n: u32) -> CodePage {
    CodePage::new(n).unwrap()
}

#[test]
fn borrowed_when_unchanged() {
    let o = Options::STRICT;
    assert!(matches!(
        cp(65001).decode("héllo".as_bytes(), &o).unwrap(),
        Cow::Borrowed("héllo")
    ));
    assert!(matches!(
        cp(65001).encode("héllo", &o).unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        cp(20127).decode(b"plain", &o).unwrap(),
        Cow::Borrowed("plain")
    ));
    assert!(matches!(
        cp(20127).encode("plain", &o).unwrap(),
        Cow::Borrowed(b"plain")
    ));
    // Not borrowed: UTF-16, an escape or shift byte, non-ASCII.
    assert!(matches!(
        cp(1200).decode(b"a\0", &o).unwrap(),
        Cow::Owned(_)
    ));
    assert!(matches!(
        cp(65000).encode("a+b", &o).unwrap(),
        Cow::Owned(_)
    ));
    #[cfg(feature = "cjk")]
    {
        assert!(matches!(
            cp(50220).decode(b"abc", &o).unwrap(),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            cp(50220).decode(b"a\x1b(Bc", &o).unwrap(),
            Cow::Owned(_)
        ));
        assert!(matches!(cp(52936).encode("a~", &o).unwrap(), Cow::Owned(_)));
        assert!(matches!(
            cp(932).decode(b"abc", &o).unwrap(),
            Cow::Borrowed(_)
        ));
    }
    #[cfg(feature = "ebcdic")]
    assert!(matches!(cp(37).decode(b"abc", &o).unwrap(), Cow::Owned(_)));
    // Borrowing never changes the result.
    for page in CodePage::all() {
        let bytes: Vec<u8> = (0u8..0x80).collect();
        let a = page.decode(&bytes, &Options::REPLACE).unwrap();
        let mut b = String::new();
        page.decoder(Options::REPLACE)
            .decode_to_string(&bytes, &mut b, true)
            .unwrap();
        assert_eq!(a, b, "{page}");
        let text: String = (0u8..0x80).map(char::from).collect();
        let a = page.encode(&text, &Options::REPLACE).unwrap();
        let mut b = Vec::new();
        page.encoder(Options::REPLACE)
            .encode_to_vec(&text, &mut b, true)
            .unwrap();
        assert_eq!(*a, *b, "{page}");
    }
}

#[test]
fn into_variants_append() {
    let mut s = String::from("> ");
    cp(65001)
        .decode_into(b"ok", &mut s, &Options::STRICT)
        .unwrap();
    assert_eq!(s, "> ok");
    let mut v = b"> ".to_vec();
    cp(1201).encode_into("A", &mut v, &Options::STRICT).unwrap();
    assert_eq!(v, b"> \0A");
}

#[test]
fn bom_handling() {
    let keep = Options::STRICT;
    let remove = keep.with_bom(BomHandling::Remove);
    let sniff = keep.with_bom(BomHandling::Sniff);
    let bom8 = b"\xEF\xBB\xBFhi";
    assert_eq!(cp(65001).decode(bom8, &keep).unwrap(), "\u{FEFF}hi");
    assert_eq!(cp(65001).decode(bom8, &remove).unwrap(), "hi");
    assert!(matches!(
        cp(65001).decode(bom8, &remove).unwrap(),
        Cow::Borrowed("hi")
    ));
    assert_eq!(cp(1200).decode(b"\xFF\xFEh\0", &remove).unwrap(), "h");
    assert_eq!(cp(1201).decode(b"\xFE\xFF\0h", &remove).unwrap(), "h");
    assert_eq!(
        cp(12000).decode(b"\xFF\xFE\0\0h\0\0\0", &remove).unwrap(),
        "h"
    );
    assert_eq!(
        cp(12001).decode(b"\0\0\xFE\xFF\0\0\0h", &remove).unwrap(),
        "h"
    );
    // Remove only removes the decoder's own BOM.
    assert_eq!(
        cp(1200).decode(b"\xFE\xFFh\0", &remove).unwrap(),
        "\u{FFFE}h"
    );
    // Sniff: a BOM selects UTF-8 / UTF-16 whatever the page.
    assert_eq!(cp(20127).decode(bom8, &sniff).unwrap(), "hi");
    assert_eq!(cp(20127).decode(b"\xFE\xFF\0h\0i", &sniff).unwrap(), "hi");
    assert_eq!(cp(65001).decode(b"\xFF\xFEh\0", &sniff).unwrap(), "h");
    assert_eq!(cp(20127).decode(b"hi", &sniff).unwrap(), "hi");
    // The decoder reports the BOM and the page it switched to; errors after
    // a BOM have stream positions that count it.
    let mut d = cp(20127).decoder(sniff);
    let mut out = String::new();
    d.decode_to_string(b"\xEF", &mut out, false).unwrap();
    d.decode_to_string(b"\xBB", &mut out, false).unwrap();
    assert_eq!(d.bom(), None);
    d.decode_to_string(b"\xBFok", &mut out, false).unwrap();
    assert_eq!(d.bom(), Some(Bom::Utf8));
    assert_eq!(d.code_page().number(), 65001);
    let e = d.decode_to_string(b"\xFF", &mut out, true).unwrap_err();
    assert_eq!(
        e,
        Error::Undecodable {
            code_page: 65001,
            position: 5,
            length: 1
        }
    );
    assert_eq!(out, "ok");
    // An incomplete BOM at the end is ordinary data.
    assert_eq!(
        cp(65001)
            .decode(b"\xEF\xBB", &remove.with_on_error(OnError::Replace))
            .unwrap(),
        "\u{FFFD}"
    );
    assert_eq!(Bom::Utf32Le.as_bytes(), b"\xFF\xFE\0\0");
}

#[test]
fn char_refs() {
    let refs = Options::new().with_on_error(OnError::CharRef);
    assert_eq!(
        &*cp(20127).encode("a€😀b", &refs).unwrap(),
        b"a&#8364;&#128512;b"
    );
    // Decoding treats CharRef as Replace.
    assert_eq!(cp(20127).decode(b"a\xFF", &refs).unwrap(), "a\u{FFFD}");
    #[cfg(feature = "cjk")]
    {
        // The reference goes through the state machine: ISO-2022-JP switches
        // back to ASCII for it.
        assert_eq!(
            &*cp(50220).encode("日\u{1F600}", &refs).unwrap(),
            b"\x1b$BF|\x1b(B&#128512;"
        );
        assert_eq!(
            &*cp(52936).encode("中\u{1F600}", &refs).unwrap(),
            b"~{VP~}&#128512;"
        );
    }
    #[cfg(feature = "ebcdic")]
    {
        // Encoded with the page: EBCDIC digits.
        let ebcdic = cp(37).encode("\u{263A}", &refs).unwrap();
        assert_eq!(cp(37).decode(&ebcdic, &Options::STRICT).unwrap(), "&#9786;");
    }
}

#[test]
fn error_accessors() {
    let e = cp(20127).encode("ab\u{e9}", &Options::STRICT).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unencodable);
    assert_eq!(e.position(), Some(2));
    assert_eq!(e.code_page(), Some(20127));
    assert_eq!(
        e.to_string(),
        "character U+00E9 at byte 2 cannot be encoded in code page 20127"
    );
    let e = cp(20127)
        .encode(
            "\u{e9}",
            &Options::new().with_on_error(OnError::ReplaceWith('\u{e8}')),
        )
        .unwrap_err();
    assert_eq!(
        e,
        Error::UnencodableReplacement {
            code_page: 20127,
            character: '\u{e8}'
        }
    );
    assert_eq!(e.position(), None);
    assert_eq!(Error::UnknownCodePage(7).kind(), ErrorKind::UnknownCodePage);
    assert_eq!(Error::UnknownName.code_page(), None);
    let io: std::io::Error = e.clone().into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(
        io.get_ref().and_then(|i| i.downcast_ref::<Error>()),
        Some(&e)
    );
    fn assert_traits<
        T: Send + Sync + Clone + std::hash::Hash + Eq + std::error::Error + 'static,
    >() {
    }
    assert_traits::<Error>();
    fn assert_send_sync<T: Send + Sync + Clone + std::fmt::Debug>() {}
    assert_send_sync::<utilify_codepages::Decoder>();
    assert_send_sync::<utilify_codepages::Encoder>();
    assert_send_sync::<CodePage>();
}

#[test]
fn page_metadata() {
    assert!(cp(65000).is_stateful());
    assert!(!cp(65001).is_stateful());
    let mut v: Vec<CodePage> = CodePage::all().collect();
    v.reverse();
    v.sort();
    assert_eq!(
        v.first().map(|c| c.number()),
        CodePage::all().next().map(|c| c.number())
    );
    assert_eq!(format!("{}", cp(65001)), "UTF-8 (65001)");
}
