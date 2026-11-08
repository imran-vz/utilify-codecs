//! Property tests: no panics on arbitrary input, round trips.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
// Needs every code page (the default features).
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

use proptest::prelude::*;
use utilify_codepages::{CodePage, OnError, Options};

fn page() -> impl Strategy<Value = CodePage> {
    let all: Vec<CodePage> = CodePage::all().collect();
    (0..all.len()).prop_map(move |i| all[i])
}

fn options() -> impl Strategy<Value = Options> {
    prop_oneof![
        Just(OnError::Fail),
        Just(OnError::Replace),
        Just(OnError::ReplaceWith('\u{2603}'))
    ]
    .prop_map(|e| Options::new().with_on_error(e))
}

/// Replacement characters that exercise state changes: ASCII, newline,
/// a control, and characters from several scripts.
fn replacement() -> impl Strategy<Value = char> {
    prop_oneof![
        Just('?'),
        Just('\n'),
        Just('\r'),
        Just('\u{1b}'),
        Just('~'),
        Just('+'),
        Just('\\'),
        Just('한'),
        Just('日'),
        Just('中'),
        Just('ｱ'),
        Just('अ'),
        Just('অ'),
        Just('é'),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    #[test]
    fn decode_never_panics(cp in page(), opts in options(), bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = cp.decode(&bytes, &opts);
    }

    #[test]
    fn encode_never_panics(cp in page(), opts in options(), text in "\\PC{0,24}") {
        let _ = cp.encode(&text, &opts);
    }

    /// With a replacement policy the strict decoder never fails.
    #[test]
    fn replace_never_fails(cp in page(), bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let opts = Options::new().with_on_error(OnError::Replace);
        prop_assert!(cp.decode(&bytes, &opts).is_ok());
        let text = String::from_utf8_lossy(&bytes);
        prop_assert!(cp.encode(&text, &opts).is_ok(), "{} {:?}", cp, text);
    }

    /// Text made of characters the page can decode round-trips (strict).
    #[test]
    fn decoded_text_round_trips(cp in page(), bytes in proptest::collection::vec(any::<u8>(), 0..48)) {
        let opts = Options::new().with_on_error(OnError::Replace);
        let text: String = cp.decode(&bytes, &opts).unwrap().chars().filter(|&c| c != '\u{FFFD}').collect();
        if let Ok(enc) = cp.encode(&text, &Options::STRICT) {
            let back = cp.decode(&enc, &Options::STRICT).unwrap();
            prop_assert_eq!(&*back, text.as_str());
        }
    }

    /// Unicode pages round-trip any text.
    #[test]
    fn unicode_pages_round_trip(text in "\\PC{0,32}", n in prop_oneof![Just(65001u32), Just(65000), Just(1200), Just(1201), Just(12000), Just(12001)]) {
        let cp = CodePage::new(n).unwrap();
        let enc = cp.encode(&text, &Options::STRICT).unwrap();
        prop_assert_eq!(&*cp.decode(&enc, &Options::STRICT).unwrap(), text.as_str());
    }

    /// UTF-7 (RFC 2152 Rule 2): a surrogate pair split between two shifted
    /// sequences, each unit with zero padding, decodes to the character.
    #[test]
    fn utf7_split_surrogate_pair(c in proptest::char::range('\u{10000}', '\u{10FFFF}'), before in "[a-z]{0,3}", after in "[a-z]{0,3}") {
        const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bytes = before.clone().into_bytes();
        let mut units = [0u16; 2];
        for &u in c.encode_utf16(&mut units).iter() {
            let v = u32::from(u) << 2;
            bytes.push(b'+');
            for shift in [12, 6, 0] {
                bytes.push(B64[((v >> shift) & 63) as usize]);
            }
            bytes.push(b'-');
        }
        bytes.extend_from_slice(after.as_bytes());
        let cp = CodePage::new(65000).unwrap();
        let want = format!("{before}{c}{after}");
        prop_assert_eq!(&*cp.decode(&bytes, &Options::STRICT).unwrap(), want.as_str());
    }

    /// Whatever the error policy and replacement character, the encoders
    /// only write output their own strict decoder accepts (stateful pages
    /// must designate and shift for replacement characters too).
    #[test]
    fn encoder_output_is_strictly_decodable(
        cp in page(),
        r in replacement(),
        text in "[a-z\n\r\u{1b}\u{e}\u{f}~+\\\\\u{0}한日ｱ中अঅé☃😀]{0,16}",
    ) {
        let opts = Options::new().with_on_error(OnError::ReplaceWith(r));
        if let Ok(enc) = cp.encode(&text, &opts) {
            prop_assert!(cp.decode(&enc, &Options::STRICT).is_ok(), "{} {:?} {:?} -> {:02X?}", cp, text, r, enc);
        }
    }

    /// ISCII: sequences of characters whose codes would join into one of
    /// the two-byte codes (OM, explicit / soft halant, nukta forms) keep
    /// their own codes, in every script and with any replacement.
    #[test]
    fn iscii_characters_keep_their_codes(
        n in 57002u32..=57011,
        r in prop_oneof![Just('?'), Just('\u{93C}'), Just('\u{94D}'), Just('\u{901}'), Just('\n')],
        text in "[\u{901}\u{907}\u{908}\u{90B}\u{90C}\u{960}\u{961}\u{93D}\u{943}\u{944}\u{950}\u{93C}\u{94D}\u{200C}\u{200D}\u{964}\u{915}\u{962}\u{981}\u{98B}\u{9BC}\u{9CD}\u{A81}\u{ABC}\u{ACD}a\n😀]{0,16}",
    ) {
        let cp = CodePage::new(n).unwrap();
        if let Ok(enc) = cp.encode(&text, &Options::STRICT) {
            prop_assert_eq!(cp.decode(&enc, &Options::STRICT).unwrap(), text.clone());
        }
        let opts = Options::new().with_on_error(OnError::ReplaceWith(r));
        if let Ok(enc) = cp.encode(&text, &opts) {
            let expected: String = text
                .chars()
                .map(|c| if cp.encode(&c.to_string(), &Options::STRICT).is_ok() { c } else { r })
                .collect();
            let back = cp.decode(&enc, &Options::STRICT).unwrap();
            // ZWNJ / ZWJ are only encodable after a virama.
            if !text.contains(['\u{200C}', '\u{200D}']) {
                prop_assert_eq!(back, expected, "{:?} -> {:02X?}", text, enc);
            }
        }
    }
}
