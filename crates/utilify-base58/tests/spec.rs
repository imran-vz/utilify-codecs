//! Spec vectors and strict-decoding behaviour.
//!
//! - draft-msporny-base58-03 ("The Base58 Encoding Scheme"): §2 alphabet,
//!   §3 encoding, §4 decoding, §5 test vectors.
//! - XRP Ledger documentation, "Addresses" / special addresses
//!   (ACCOUNT_ZERO, ACCOUNT_ONE) for the Ripple alphabet.

#![cfg(feature = "std")]

mod common;

use common::{decode_all, encode_all, invalid, parts};
use utilify_base58::{Alphabet, AlphabetErrorKind, DecodeErrorKind, decode, encode};

fn alphabet_err(r: Result<Alphabet, utilify_base58::AlphabetError>) -> AlphabetErrorKind {
    r.expect_err("invalid alphabet").kind()
}

fn dec_err(
    r: Result<Vec<u8>, utilify_base58::DecodeError>,
) -> (DecodeErrorKind, Option<usize>, Option<usize>) {
    parts(&r.expect_err("invalid input"))
}

/// draft-msporny-base58-03 §5.
const SECTION_5: &[(&[u8], &str)] = &[
    (b"Hello World!", "2NEpo7TZRRrLZSi2U"),
    (
        b"The quick brown fox jumps over the lazy dog.",
        "USm3fpXnKG5EUBx2ndxBDMPVciP5hGey2Jh4NDv6gmeo1LkMeiKrLJUUBk6Z",
    ),
    (&[0x00, 0x00, 0x28, 0x7f, 0xb4, 0xcd], "11233QC4"),
];

#[test]
fn section_5_test_vectors() {
    for &(bytes, text) in SECTION_5 {
        assert_eq!(encode(bytes), text);
        assert_eq!(decode(text).as_deref(), Ok(bytes));
        assert_eq!(encode_all(&Alphabet::BITCOIN, bytes), text);
        assert_eq!(
            decode_all(&Alphabet::BITCOIN, text.as_bytes()).as_deref(),
            Ok(bytes)
        );
    }
}

#[test]
fn section_2_alphabet_table() {
    // Table 1: decimal value i maps to the i-th character.
    let table = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    assert_eq!(Alphabet::BITCOIN.to_string(), table);
    for (i, c) in table.chars().enumerate() {
        assert_eq!(Alphabet::BITCOIN.digit(c), Some(i as u8));
        // A single non-zero byte below 58 encodes to its own digit.
        if i > 0 {
            assert_eq!(encode(&[i as u8]), c.to_string());
        }
    }
    for c in ['0', 'O', 'I', 'l', '+', '/', ' '] {
        assert_eq!(Alphabet::BITCOIN.digit(c), None, "{c:?} is excluded");
    }
}

#[test]
fn section_3_leading_zeros() {
    // Each leading zero byte becomes '1' ('zero_counter'), and back (§4).
    let cases: &[(&[u8], &str)] = &[
        (&[], ""),
        (&[0], "1"),
        (&[0; 5], "11111"),
        (&[0, 0, 1], "112"),
        (&[1, 0], "5R"),
    ];
    for &(bytes, text) in cases {
        assert_eq!(encode_all(&Alphabet::BITCOIN, bytes), text);
        assert_eq!(
            decode_all(&Alphabet::BITCOIN, text.as_bytes()).as_deref(),
            Ok(bytes)
        );
    }
}

#[test]
fn section_4_unmapped_characters_are_errors() {
    let a = &Alphabet::BITCOIN;
    // "If a mapping does not exist, return an error code."
    assert_eq!(
        dec_err(decode_all(a, b"2NEpo7TZRRrLZSi2U0")),
        invalid('0', 17, 17)
    );
    // No whitespace skipping, leading or trailing.
    assert_eq!(dec_err(decode_all(a, b" 2NEpo")), invalid(' ', 0, 0));
    assert_eq!(dec_err(decode_all(a, b"2NEpo\n")), invalid('\n', 5, 5));
    // Non-ASCII in an ASCII alphabet: reported at its first byte.
    assert_eq!(dec_err(decode_all(a, "2é€".as_bytes())), invalid('é', 1, 1));
    assert_eq!(
        dec_err(decode_all(a, "2NEpo€".as_bytes())),
        invalid('€', 5, 5)
    );
    // Invalid UTF-8.
    assert_eq!(
        dec_err(decode_all(a, b"2NE\xff")),
        (DecodeErrorKind::InvalidUtf8, Some(3), Some(3))
    );
    // An invalid character before the bad UTF-8 wins.
    assert_eq!(dec_err(decode_all(a, b"2N0\xff")), invalid('0', 2, 2));
}

#[test]
fn custom_unicode_alphabet_positions() {
    let symbols: String = "αβγδεζηθικλμνξοπρστυφχψω"
        .chars()
        .chain('a'..='z')
        .chain("😀😁😂😃😄😅😆😇".chars())
        .collect();
    let a = Alphabet::new(&symbols).expect("58 distinct");
    assert!(!a.is_ascii());
    assert_eq!(a.max_symbol_len(), 4);
    let text = encode_all(&a, b"\0\0Hello");
    assert!(text.starts_with("αα"));
    assert_eq!(
        decode_all(&a, text.as_bytes()).as_deref(),
        Ok(&b"\0\0Hello"[..])
    );
    // "αβ😀X": 'X' is character 3 but byte 2 + 2 + 4 = 8.
    assert_eq!(
        dec_err(decode_all(&a, "αβ😀X".as_bytes())),
        invalid('X', 3, 8)
    );
    let e = a.decode("αβ😀X").expect_err("invalid");
    assert_eq!(
        e.to_string(),
        "character 'X' at position 3 (byte 8) is not in the alphabet"
    );
    // A non-ASCII alphabet still rejects invalid UTF-8 after valid symbols:
    // character 2, byte 4.
    let mut bytes = "αβ".as_bytes().to_vec();
    bytes.push(0xC3);
    assert_eq!(
        dec_err(decode_all(&a, &bytes)),
        (DecodeErrorKind::InvalidUtf8, Some(2), Some(4))
    );
}

/// Regression: the fuzz targets' custom alphabets must construct, or their
/// non-ASCII path silently never runs. 'α'..='ω' includes final
/// sigma 'ς', so it is 25 characters, not 24.
#[test]
fn fuzz_target_alphabets_construct() {
    assert_eq!(('α'..='ω').count(), 25);
    let old: String = ('α'..='ω').chain('a'..='z').chain('0'..='7').collect();
    assert_eq!(
        alphabet_err(Alphabet::new(&old)),
        AlphabetErrorKind::WrongLength { length: 59 }
    );
    // fuzz/fuzz_targets/decode.rs
    let symbols: String = ('α'..='ω').chain('a'..='z').chain('0'..='6').collect();
    let a = Alphabet::new(&symbols).expect("58 distinct symbols");
    assert!(!a.is_ascii());
}

#[test]
fn alphabet_validation() {
    assert_eq!(
        alphabet_err(Alphabet::new("abc")),
        AlphabetErrorKind::WrongLength { length: 3 }
    );
    assert_eq!(
        alphabet_err(Alphabet::from_chars(&['a'; 3])),
        AlphabetErrorKind::WrongLength { length: 3 }
    );
    let bitcoin = Alphabet::BITCOIN.to_string();
    assert_eq!(
        alphabet_err(Alphabet::new(&format!("{bitcoin}0"))),
        AlphabetErrorKind::WrongLength { length: 59 }
    );
    let long = bitcoin.repeat(100);
    assert_eq!(
        alphabet_err(Alphabet::new(&long)),
        AlphabetErrorKind::WrongLength { length: 5800 }
    );
    let dup = format!("{}1", &bitcoin[..57]);
    let e = Alphabet::new(&dup).expect_err("duplicate");
    assert_eq!(
        e.kind(),
        AlphabetErrorKind::DuplicateSymbol {
            symbol: '1',
            first: 0,
            second: 57
        }
    );
    assert_eq!(e.index(), Some(57));
    // A non-BMP character is one symbol.
    let emoji = format!("😀{}", &bitcoin[1..]);
    assert!(Alphabet::new(&emoji).is_ok());
    assert_eq!(
        "rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz".parse(),
        Ok(Alphabet::RIPPLE)
    );
    assert_eq!(
        Alphabet::try_from("123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ"),
        Ok(Alphabet::FLICKR)
    );
    assert_eq!(Alphabet::default(), Alphabet::BITCOIN);
    // Debug escapes like a string literal.
    let quoted = format!("\"{}", &bitcoin[1..]);
    let a = Alphabet::new(&quoted).expect("valid");
    assert!(format!("{a:?}").starts_with(r#"Alphabet("\"23"#));
}

#[test]
fn buffer_sizing() {
    let a = Alphabet::BITCOIN;
    assert_eq!(a.max_encoded_len(0), 1);
    assert_eq!(a.max_decoded_len(17), 17);
    assert_eq!(a.max_encoded_len(usize::MAX), usize::MAX);
    // The bound holds for all-0xff input (the longest encoding per byte).
    for len in [1usize, 2, 10, 99, 100, 101, 255, 256, 257, 1000] {
        let text = encode(&vec![0xff; len]);
        assert!(text.len() <= a.max_encoded_len(len), "len {len}");
        let zeros = encode(&vec![0; len]);
        assert!(zeros.len() <= a.max_encoded_len(len));
    }
    let wide: String = ('😀'..).take(58).collect();
    let wide = Alphabet::new(&wide).expect("58 emoji");
    assert_eq!(wide.max_encoded_len(10), 4 * a.max_encoded_len(10));
}

#[test]
fn to_slice_buffer_too_small() {
    let mut buf = [0u8; 4];
    let e = utilify_base58::encode_to_slice(b"Hello World!", &mut buf).expect_err("small");
    assert_eq!(e.kind(), utilify_base58::EncodeErrorKind::BufferTooSmall);
    assert_eq!(e.byte_offset(), None);
    assert_eq!(e.to_string(), "output buffer is too small");
    // Leading zeros alone can overflow the buffer.
    assert!(utilify_base58::encode_to_slice(&[0; 5], &mut buf).is_err());
    assert!(utilify_base58::decode_to_slice("11111", &mut buf).is_err());
    // Invalid input is reported before the buffer size.
    let e = utilify_base58::decode_to_slice("1111110", &mut buf).expect_err("invalid");
    assert_eq!(parts(&e), invalid('0', 6, 6));
    // Empty input fits in an empty buffer.
    assert_eq!(utilify_base58::encode_to_slice(&[], &mut []), Ok(0));
    assert_eq!(utilify_base58::decode_to_slice("", &mut []), Ok(0));
}

#[test]
fn presets_are_well_formed() {
    for a in [Alphabet::BITCOIN, Alphabet::RIPPLE, Alphabet::FLICKR] {
        let rebuilt = Alphabet::new(&a.to_string()).expect("valid preset");
        assert_eq!(rebuilt, a);
        for (i, &c) in a.symbols().iter().enumerate() {
            assert_eq!(a.digit(c), Some(i as u8));
        }
    }
    assert_eq!(
        Alphabet::FLICKR.to_string(),
        "123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ"
    );
}

#[test]
fn alphabets_share_the_digit_algorithm() {
    // §2: other alphabets only change the symbol mapping.
    for &(bytes, _) in SECTION_5 {
        let bitcoin = encode(bytes);
        for a in [Alphabet::RIPPLE, Alphabet::FLICKR] {
            let mapped: String = bitcoin
                .chars()
                .map(|c| a.symbols()[usize::from(Alphabet::BITCOIN.digit(c).unwrap_or(0))])
                .collect();
            assert_eq!(a.encode(bytes), mapped);
            assert_eq!(a.decode(&mapped).as_deref(), Ok(bytes));
        }
    }
}

#[test]
fn ripple_special_addresses() {
    // XRPL ACCOUNT_ZERO and ACCOUNT_ONE: version byte 0x00, a 20-byte account
    // ID of 0 / 1, then a 4-byte checksum (not checked here).
    let zero = Alphabet::RIPPLE
        .decode("rrrrrrrrrrrrrrrrrrrrrhoLvTp")
        .expect("valid");
    assert_eq!(zero.len(), 25);
    assert!(zero[..21].iter().all(|&b| b == 0));
    let one = Alphabet::RIPPLE
        .decode("rrrrrrrrrrrrrrrrrrrrBZbvji")
        .expect("valid");
    assert_eq!(one.len(), 25);
    assert!(one[..20].iter().all(|&b| b == 0));
    assert_eq!(one[20], 1);
}

#[test]
fn error_display() {
    let e = decode("ab0").expect_err("invalid");
    assert_eq!(
        e.to_string(),
        "character '0' at position 2 is not in the alphabet"
    );
    let e = Alphabet::new("ab").expect_err("short");
    assert_eq!(e.to_string(), "alphabet must have 58 symbols, found 2");
}
