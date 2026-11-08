//! `UnicodeAlphabet` / `UnicodeOptions`: alphabets of any 85 distinct
//! Unicode scalar values, error positions (byte offset and character
//! index), validation, and agreement with the ASCII `Options` codec.

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use proptest::prelude::*;
use utilify_base85::{
    Alphabet, Delimiters, Error, ErrorKind, Options, UnicodeAlphabet, UnicodeOptions,
};

/// 85 emoji, U+1F600..=U+1F654 (4 UTF-8 bytes each).
fn emoji() -> UnicodeAlphabet {
    ('\u{1F600}'..='\u{1F654}')
        .collect::<String>()
        .parse()
        .unwrap()
}

/// U+0100..=U+0154 (2 UTF-8 bytes each).
fn latin_ext() -> UnicodeAlphabet {
    ('\u{100}'..='\u{154}').collect::<String>().parse().unwrap()
}

fn err(kind: ErrorKind, byte: u64, ch: u64) -> Error {
    Error::new(kind, Some(byte)).with_char_index(Some(ch))
}

/// PLRM 3rd ed. §3.13.3 groups with the Ascii85 alphabet: the same text as
/// the byte codec.
#[test]
fn ascii85_alphabet_matches_spec_vectors() {
    let opts = UnicodeOptions::new(UnicodeAlphabet::ASCII85).zero_group(Some('z'));
    assert_eq!(opts.encode(b"Hello World!").unwrap(), "87cURD]i,\"Ebo80");
    assert_eq!(opts.encode([0u8; 4]).unwrap(), "z");
    // `z` never stands for a partial group.
    assert_eq!(opts.encode([0u8; 3]).unwrap(), "!!!!");
    assert_eq!(opts.decode("87cURD]i,\"Ebo80").unwrap(), b"Hello World!");
    assert_eq!(opts.decode("zz").unwrap(), [0u8; 8]);
}

/// ZMQ RFC 32 test case through the Unicode codec.
#[test]
fn z85_test_case() {
    let opts = UnicodeOptions::new(UnicodeAlphabet::Z85).partial(false);
    let frame = [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B];
    assert_eq!(opts.encode(frame).unwrap(), "HelloWorld");
    assert_eq!(opts.decode("HelloWorld").unwrap(), frame);
    assert_eq!(
        opts.encode(b"abc").unwrap_err(),
        Error::new(ErrorKind::InvalidInputLength { len: 3 }, None)
    );
    assert_eq!(
        opts.decode("HelloWor").unwrap_err(),
        err(ErrorKind::IncompleteGroup, 5, 5)
    );
}

#[test]
fn emoji_alphabet_with_non_ascii_shorthand() {
    let opts = UnicodeOptions::new(emoji()).zero_group(Some('\u{2205}'));
    let data = [0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 1];
    let text = opts.encode(data).unwrap();
    // 0xFFFFFFFF = digits 82 23 54 12 0 (PLRM: "s8W-!").
    assert_eq!(
        text,
        "\u{2205}\u{1F652}\u{1F617}\u{1F636}\u{1F60C}\u{1F600}\u{1F600}\u{1F61B}"
    );
    assert_eq!(text.chars().count(), 8);
    assert_eq!(opts.encoded_len(data).unwrap(), text.len());
    assert_eq!(opts.decode(&text).unwrap(), data);
    assert_eq!(opts.decoded_len(&text).unwrap(), data.len());
}

#[test]
fn error_positions_are_bytes_and_chars() {
    let opts = UnicodeOptions::new(latin_ext()).zero_group(Some('\u{1F4A4}'));
    // Invalid character after two 2-byte symbols.
    assert_eq!(
        opts.decode("ĀĀv").unwrap_err(),
        err(ErrorKind::InvalidChar { ch: 'v' }, 4, 2)
    );
    // Shorthand inside a group.
    assert_eq!(
        opts.decode("\u{1F4A4}Ā\u{1F4A4}").unwrap_err(),
        err(ErrorKind::MisplacedShorthandChar { ch: '\u{1F4A4}' }, 6, 2)
    );
    // Overflow and truncation report the group's first symbol.
    let max = opts.encode([0xFF; 4]).unwrap();
    let over: String = max
        .chars()
        .take(4)
        .chain(core::iter::once(latin_ext().symbols()[1]))
        .collect();
    let text = format!("\u{1F4A4}{over}");
    assert_eq!(
        opts.decode(&text).unwrap_err(),
        err(ErrorKind::Overflow, 4, 1)
    );
    assert_eq!(
        opts.decode("\u{1F4A4}Ā").unwrap_err(),
        err(ErrorKind::TruncatedGroup, 4, 1)
    );
    assert_eq!(
        opts.decode("ĀĀv").unwrap_err().to_string(),
        "invalid character 'v' at byte 4 (character 2)"
    );
}

#[test]
fn alphabet_validation() {
    // Length counts characters, not bytes.
    let s: String = ('\u{1F600}'..='\u{1F655}').collect();
    assert_eq!(
        s.parse::<UnicodeAlphabet>().unwrap_err(),
        Error::new(ErrorKind::AlphabetLength { len: 86 }, None)
    );
    assert_eq!(
        "".parse::<UnicodeAlphabet>().unwrap_err().kind(),
        ErrorKind::AlphabetLength { len: 0 }
    );
    let mut v: Vec<char> = ('\u{1F600}'..='\u{1F654}').collect();
    v[40] = '\u{1F610}';
    assert_eq!(
        UnicodeAlphabet::new(&v).unwrap_err().kind(),
        ErrorKind::DuplicateChar { ch: '\u{1F610}' }
    );
    assert!(UnicodeAlphabet::new(&v).unwrap_err().kind().is_config());
    assert!(UnicodeAlphabet::try_from(&v[..]).is_err());

    let opts = UnicodeOptions::new(emoji()).zero_group(Some('\u{1F600}'));
    for e in [
        opts.validate().unwrap_err(),
        opts.encode(b"x").unwrap_err(),
        opts.decode("").unwrap_err(),
    ] {
        assert_eq!(
            e,
            Error::new(ErrorKind::ShorthandCharInAlphabet { ch: '\u{1F600}' }, None)
        );
        assert!(e.kind().is_config());
    }

    // White space is fine as a symbol or shorthand unless it is ignored.
    let mut v: Vec<char> = ('\u{1F600}'..='\u{1F654}').collect();
    v[0] = ' ';
    let spacey = UnicodeAlphabet::new(&v).unwrap();
    let opts = UnicodeOptions::new(spacey);
    assert_eq!(
        opts.decode(&opts.encode([0u8; 4]).unwrap()).unwrap(),
        [0u8; 4]
    );
    assert_eq!(
        opts.ignore_whitespace(true).validate().unwrap_err().kind(),
        ErrorKind::WhitespaceInAlphabet { byte: b' ' }
    );
    let opts = UnicodeOptions::new(emoji()).zero_group(Some('\n'));
    assert!(opts.validate().is_ok());
    assert_eq!(
        opts.ignore_whitespace(true).validate().unwrap_err().kind(),
        ErrorKind::InvalidShorthand { byte: b'\n' }
    );
}

#[test]
fn whitespace_and_skip_invalid() {
    let opts = UnicodeOptions::new(emoji()).zero_group(Some('\u{2205}'));
    let text = opts.encode(b"Hello, world").unwrap();
    let wrapped: String = text
        .chars()
        .enumerate()
        .flat_map(|(i, c)| (i % 4 == 3).then_some('\n').into_iter().chain([c]))
        .collect();
    assert_eq!(
        opts.decode(&wrapped).unwrap_err().kind(),
        ErrorKind::InvalidChar { ch: '\n' }
    );
    assert_eq!(
        opts.ignore_whitespace(true).decode(&wrapped).unwrap(),
        b"Hello, world"
    );
    // Only PostScript white space is ignored, not U+3000.
    let ideographic = text.replace('\u{1F600}', "\u{1F600}\u{3000}");
    assert!(
        opts.ignore_whitespace(true)
            .decode(&format!("\u{3000}{ideographic}"))
            .is_err()
    );
    let noisy = format!("«{}»", wrapped.replace('\n', "→ "));
    assert_eq!(
        opts.skip_invalid(true).decode(&noisy).unwrap(),
        b"Hello, world"
    );
}

#[test]
fn buffers_and_display() {
    let opts = UnicodeOptions::new(emoji());
    let mut s = String::from("k=");
    let n = opts.encode_into(b"Hi", &mut s).unwrap();
    assert_eq!(n, 12);
    assert_eq!(&s[2..], opts.encode(b"Hi").unwrap());
    assert_eq!(opts.display(b"Hi").unwrap().to_string(), &s[2..]);
    assert!(opts.partial(false).encode_into(b"Hi", &mut s).is_err());
    assert!(opts.partial(false).display(b"Hi").is_err());
    assert_eq!(s.len(), 14);

    let mut v = vec![7u8];
    assert_eq!(opts.decode_into(&s[2..], &mut v).unwrap(), 2);
    assert_eq!(v, b"\x07Hi");
    assert!(opts.decode_into("\u{1F600}x", &mut v).is_err());
    assert_eq!(v, b"\x07Hi");

    let mut out = [0u8; 2];
    assert_eq!(opts.decode_to_slice(&s[2..], &mut out).unwrap(), 2);
    assert_eq!(&out, b"Hi");
    assert_eq!(
        opts.decode_to_slice(&s[2..], &mut out[..1]).unwrap_err(),
        Error::new(ErrorKind::OutputTooSmall, None)
    );
}

#[test]
fn alphabet_api() {
    let a = emoji();
    assert_eq!(a.value('\u{1F600}'), Some(0));
    assert_eq!(a.value('\u{1F654}'), Some(84));
    assert_eq!(a.value('\u{1F655}'), None);
    assert!(!a.contains('a'));
    assert!(!a.is_ascii());
    assert_eq!(a.to_ascii(), None);
    assert_eq!(a.to_string().parse::<UnicodeAlphabet>().unwrap(), a);
    assert_eq!(a.as_ref().len(), 85);
    assert!(format!("{a:?}").starts_with("UnicodeAlphabet(\"\u{1F600}"));

    for ascii in [Alphabet::ASCII85, Alphabet::Z85, Alphabet::RFC1924] {
        let u = UnicodeAlphabet::from(ascii);
        assert!(u.is_ascii());
        assert_eq!(u.to_ascii(), Some(ascii));
        assert_eq!(u.to_string(), ascii.to_string());
        for (i, &b) in ascii.symbols().iter().enumerate() {
            assert_eq!(u.value(char::from(b)), Some(i as u8));
        }
    }
    assert_eq!(UnicodeAlphabet::default(), UnicodeAlphabet::ASCII85);
    assert_eq!(
        UnicodeOptions::default(),
        UnicodeOptions::new(UnicodeAlphabet::ASCII85)
    );
    // Mixed widths: lookup by binary search must find every symbol.
    let mixed: Vec<char> = ('a'..='z')
        .chain('\u{3B1}'..='\u{3C9}')
        .chain('\u{4E00}'..'\u{4E14}')
        .chain('\u{1F600}'..'\u{1F60E}')
        .collect();
    let m = UnicodeAlphabet::new(&mixed).unwrap();
    for (i, &c) in mixed.iter().enumerate() {
        assert_eq!(m.value(c), Some(i as u8));
    }
    assert_eq!(UnicodeOptions::new(m).max_encoded_len(4), Some(20));
}

#[test]
fn send_sync() {
    fn check<T: Send + Sync + 'static>() {}
    check::<UnicodeAlphabet>();
    check::<UnicodeOptions>();
    check::<utilify_base85::UnicodeDisplay<'static>>();
}

/// 85 distinct characters drawn from 1- to 4-byte UTF-8 ranges.
fn unicode_alphabet() -> impl Strategy<Value = UnicodeAlphabet> {
    proptest::collection::btree_set(
        prop_oneof![
            (0x21u32..0x7F),
            (0x80u32..0x800),
            (0x800u32..0xD800),
            (0x1_0000u32..0x11_0000),
        ]
        .prop_filter_map("scalar value", char::from_u32),
        85,
    )
    .prop_flat_map(|set| Just(set.into_iter().collect::<Vec<char>>()).prop_shuffle())
    .prop_map(|v| UnicodeAlphabet::new(&v).unwrap())
}

fn ascii_alphabet() -> impl Strategy<Value = Alphabet> {
    Just((0x21u8..0x7F).collect::<Vec<u8>>())
        .prop_shuffle()
        .prop_map(|v| Alphabet::new(&v[..85]).unwrap())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn round_trip(
        alphabet in unicode_alphabet(),
        zero in proptest::option::of(any::<char>()),
        data in proptest::collection::vec(prop_oneof![Just(0u8), any::<u8>()], 0..100),
    ) {
        let opts = UnicodeOptions::new(alphabet).zero_group(zero.filter(|&z| !alphabet.contains(z)));
        let text = opts.encode(&data).unwrap();
        prop_assert_eq!(opts.encoded_len(&data).unwrap(), text.len());
        prop_assert!(opts.max_encoded_len(data.len()).unwrap() >= text.len());
        prop_assert_eq!(opts.display(&data).unwrap().to_string(), text.clone());
        prop_assert!(opts.max_decoded_len(text.len()) >= data.len());
        prop_assert_eq!(opts.decode(&text).unwrap(), data);
    }

    #[test]
    fn decoders_never_panic_and_agree(
        alphabet in unicode_alphabet(),
        input in prop_oneof![any::<String>(), "[!-~ \n]{0,60}"],
        flags in 0u8..16,
        zero: char,
    ) {
        let opts = UnicodeOptions::new(alphabet)
            .zero_group(if flags & 1 != 0 { Some(zero) } else { None })
            .partial(flags & 2 != 0)
            .ignore_whitespace(flags & 4 != 0)
            .skip_invalid(flags & 8 != 0);
        let owned = opts.decode(&input);
        prop_assert_eq!(opts.decoded_len(&input), owned.as_ref().map(Vec::len).map_err(|e| *e));
        let mut out = vec![0u8; opts.max_decoded_len(input.len())];
        match opts.decode_to_slice(&input, &mut out) {
            Ok(n) => prop_assert_eq!(Ok(out[..n].to_vec()), owned.clone()),
            Err(e) => prop_assert_eq!(Err(e), owned.clone()),
        }
        if let Err(e) = owned {
            if let (Some(b), Some(c)) = (e.position(), e.char_index()) {
                let b = usize::try_from(b).unwrap();
                prop_assert!(input.is_char_boundary(b));
                prop_assert_eq!(input[..b].chars().count() as u64, c);
            }
        }
    }

    /// With an ASCII alphabet the Unicode codec agrees with `Options`
    /// (without delimiters), Ok or Err, at the same byte position.
    #[test]
    fn agrees_with_ascii_codec(
        alphabet in ascii_alphabet(),
        input in prop_oneof![
            "[!-~ \n]{0,60}",
            proptest::collection::vec(0x21u8..0x7F, 0..60).prop_map(|v| String::from_utf8(v).unwrap()),
        ],
        data in proptest::collection::vec(prop_oneof![Just(0u8), any::<u8>()], 0..60),
        zero in prop_oneof![Just(None), (0x21u8..0x7F).prop_map(Some)],
        flags in 0u8..8,
    ) {
        let zero = zero.filter(|&z| !alphabet.contains(z) && z != b'~');
        let ascii = Options::ASCII85_BARE
            .alphabet(alphabet)
            .delimiters(Delimiters::None)
            .zero_group(zero)
            .partial(flags & 1 != 0)
            .ignore_whitespace(flags & 2 != 0)
            .skip_invalid(flags & 4 != 0);
        let uni = UnicodeOptions::new(alphabet.into())
            .zero_group(zero.map(char::from))
            .partial(flags & 1 != 0)
            .ignore_whitespace(flags & 2 != 0)
            .skip_invalid(flags & 4 != 0);
        prop_assert_eq!(ascii.encode(&data).ok(), uni.encode(&data).ok());
        match (ascii.decode(input.as_bytes()), uni.decode(&input)) {
            (Ok(a), Ok(u)) => prop_assert_eq!(a, u),
            (Err(a), Err(u)) => {
                prop_assert_eq!(a.position(), u.position());
                prop_assert_eq!(u.char_index(), u.position());
            }
            (a, u) => prop_assert!(false, "{:?} vs {:?}", a, u),
        }
    }
}
