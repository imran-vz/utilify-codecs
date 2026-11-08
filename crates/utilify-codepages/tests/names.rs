//! Name lookup: Windows names, IANA names and aliases, the cpN forms.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
#![cfg(all(
    feature = "windows",
    feature = "oem",
    feature = "iso8859",
    feature = "ebcdic",
    feature = "mac",
    feature = "cjk",
    feature = "iscii",
    feature = "misc"
))]

use std::collections::HashMap;

use utilify_codepages::{CodePage, Error, Options};

fn n(name: &str) -> Option<u16> {
    CodePage::from_name(name).map(CodePage::number)
}

#[test]
fn windows_names() {
    // Microsoft "Code Page Identifiers", .NET name column.
    for (name, cp) in [
        ("IBM037", 37),
        ("IBM437", 437),
        ("ASMO-708", 708),
        ("DOS-720", 720),
        ("ibm737", 737),
        ("IBM00858", 858),
        ("cp866", 866),
        ("windows-874", 874),
        ("shift_jis", 932),
        ("gb2312", 936),
        ("ks_c_5601-1987", 949),
        ("big5", 950),
        ("IBM01047", 1047),
        ("IBM01140", 1140),
        ("utf-16", 1200),
        ("unicodeFFFE", 1201),
        ("windows-1252", 1252),
        ("Johab", 1361),
        ("macintosh", 10000),
        ("x-mac-japanese", 10001),
        ("x-mac-ce", 10029),
        ("utf-32", 12000),
        ("utf-32BE", 12001),
        ("x-Chinese_CNS", 20000),
        ("x_Chinese-Eten", 20002),
        ("x-IA5", 20105),
        ("us-ascii", 20127),
        ("x-cp20261", 20261),
        ("IBM273", 20273),
        ("x-EBCDIC-KoreanExtended", 20833),
        ("IBM-Thai", 20838),
        ("koi8-r", 20866),
        ("IBM00924", 20924),
        ("x-cp20936", 20936),
        ("cp1025", 21025),
        ("koi8-u", 21866),
        ("iso-8859-1", 28591),
        ("iso-8859-15", 28605),
        ("iso-8859-8-i", 38598),
        ("iso-2022-jp", 50220),
        ("csISO2022JP", 50221),
        ("iso-2022-kr", 50225),
        ("x-cp50227", 50227),
        ("euc-jp", 51932),
        ("EUC-CN", 51936),
        ("euc-kr", 51949),
        ("hz-gb-2312", 52936),
        ("GB18030", 54936),
        ("x-iscii-de", 57002),
        ("x-iscii-pa", 57011),
        ("utf-7", 65000),
        ("utf-8", 65001),
    ] {
        assert_eq!(n(name), Some(cp), "{name}");
        assert_eq!(n(&name.to_ascii_uppercase()), Some(cp), "{name}");
    }
}

#[test]
fn iana_names_and_aliases() {
    for (name, cp) in [
        ("latin1", 28591),
        ("l1", 28591),
        ("IBM819", 28591),
        ("csISOLatin1", 28591),
        ("ISO_8859-1:1987", 28591),
        ("ISO-8859-10", 28600),
        ("latin6", 28600),
        ("TIS-620", 28601),
        ("ISO-8859-11", 28601),
        ("ISO-8859-16", 28606),
        ("csASCII", 20127),
        ("ANSI_X3.4-1968", 20127),
        ("cp367", 20127),
        ("MS_Kanji", 932),
        ("Windows-31J", 932),
        ("csEUCPkdFmtJapanese", 51932),
        ("CP51932", 51932),
        ("KSC_5601", 949),
        ("korean", 949),
        ("csEUCKR", 51949),
        ("GBK", 936),
        ("CP936", 936),
        ("csGB18030", 54936),
        ("csBig5", 950),
        ("ebcdic-cp-us", 37),
        ("CP273", 20273),
        ("ebcdic-cp-fr", 20297),
        ("cp850", 850),
        ("850", 850),
        ("csPC8CodePage437", 437),
        ("cp-is", 861),
        ("csIBM866", 866),
        ("csKOI8R", 20866),
        ("csKOI8U", 21866),
        ("csUTF7", 65000),
        ("csUTF16LE", 1200),
        ("UTF-16BE", 1201),
        ("UTF-32LE", 12000),
        ("csISO2022KR", 50225),
        ("ISO-2022-CN", 50227),
        ("T.61", 20261),
        ("ebcdic-us-37+euro", 1140),
        ("IBM-1047", 1047),
        ("csIBM00924", 20924),
    ] {
        assert_eq!(n(name), Some(cp), "{name}");
    }
    // Windows names win over IANA aliases: ASMO-708 is an IANA alias of
    // ISO-8859-6 but Windows' name of 708; csISO2022JP likewise of 50221.
    assert_eq!(n("ASMO-708"), Some(708));
    assert_eq!(n("ISO-8859-6"), Some(28596));
}

#[test]
fn number_forms() {
    assert_eq!(n("cp1252"), Some(1252));
    assert_eq!(n("CP037"), Some(37));
    assert_eq!(n("windows-1251"), Some(1251));
    assert_eq!(n("x-cp20949"), Some(20949));
    assert_eq!(n("ibm500"), Some(500));
    assert_eq!(n("IBM-1026"), Some(1026));
    assert_eq!(n("ibm1252"), None, "ibmN is for OEM and EBCDIC pages");
    assert_eq!(n("ibm-1133"), Some(1133));
    assert_eq!(n("IBM895"), Some(895));
    assert_eq!(n("ibm20866"), None);
    assert_eq!(n("ISO646-JP"), Some(895));
    assert_eq!(n("csISO14JISC6220ro"), Some(895));
    assert_eq!(n("cp99999"), None);
    assert_eq!(n("cp"), None);
    assert_eq!(n("  utf-8\t"), Some(65001));
    assert_eq!(n(""), None);
    assert_eq!(n("unknown"), None);
    assert_eq!("1252".parse::<CodePage>().map(CodePage::number), Ok(1252));
    assert_eq!("99".parse::<CodePage>(), Err(Error::UnknownCodePage(99)));
    assert_eq!("nope".parse::<CodePage>(), Err(Error::UnknownName));
    assert_eq!(CodePage::try_from(1252u32).map(u16::from), Ok(1252));
}

#[test]
fn every_alias_resolves_to_its_page_and_names_are_unique() {
    let mut seen: HashMap<String, u16> = HashMap::new();
    for cp in CodePage::all() {
        for &name in cp.aliases() {
            assert_eq!(n(name), Some(cp.number()), "{name}");
            if let Some(other) = seen.insert(name.to_ascii_lowercase(), cp.number()) {
                panic!("{name} names {other} and {}", cp.number());
            }
        }
        assert_eq!(cp.preferred_name(), cp.aliases().first().copied());
    }
    assert!(seen.len() > 400);
    assert_eq!(
        CodePage::new(1252).unwrap().preferred_name(),
        Some("windows-1252")
    );
    assert_eq!(
        CodePage::new(28600).unwrap().preferred_name(),
        Some("ISO-8859-10")
    );
    assert_eq!(CodePage::new(47451).unwrap().preferred_name(), None);
}

/// A number means the page itself, not a web encoding of a similar name
/// (unlike, for example, the `codepage` crate's mapping to encoding_rs,
/// which folds these numbers into windows-125x and WHATWG encodings).
#[test]
fn numbers_mean_their_own_tables() {
    let o = Options::STRICT;
    let d = |cp: u32, b: &[u8]| utilify_codepages::decode(cp, b, &o);
    // 28591 is ISO 8859-1: 0x80 is U+0080, not the euro sign of windows-1252.
    assert_eq!(d(28591, b"\x80").unwrap(), "\u{80}");
    assert_eq!(d(1252, b"\x80").unwrap(), "€");
    // 28599 is ISO 8859-9 (0x80 = U+0080), not windows-1254 (0x80 = €).
    assert_eq!(d(28599, b"\x80").unwrap(), "\u{80}");
    // 28601 is ISO 8859-11 (no 0x80-0x9F graphic characters), not windows-874.
    assert_eq!(d(28601, b"\x80").unwrap(), "\u{80}");
    assert_eq!(d(874, b"\x80").unwrap(), "€");
    // 20936 is Windows' GB 2312 (EUC-CN) table: no GBK extension pairs.
    assert_ne!(d(20936, b"\x81\x40").ok().as_deref(), Some("丂"));
    assert_eq!(d(936, b"\x81\x40").unwrap(), "丂");
    // 20949 is Windows' KS X 1001 table (Wansung), without UHC's extension.
    assert_ne!(d(20949, b"\x81\x41").ok().as_deref(), Some("갂"));
    assert_eq!(d(949, b"\x81\x41").unwrap(), "갂");
    // 20932 carries JIS X 0212 in Windows' two-byte layout; 51932 (EUC-JP
    // as Windows implements it) has no JIS X 0212, unlike WHATWG EUC-JP's
    // 0x8F triples.
    assert_eq!(d(20932, b"\xB0\x21").unwrap(), "丂");
    assert!(d(51932, b"\x8F\xB0\xA1").is_err());
}
