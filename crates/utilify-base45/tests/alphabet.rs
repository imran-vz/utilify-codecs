//! Custom alphabets.
#![cfg(feature = "std")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

mod common;

use common::{decode_all, ek, encode_all};
use utilify_base45::{Alphabet, AlphabetError, ErrorKind, Options};

fn encode_with(input: &[u8], opts: &Options) -> String {
    encode_all(input, opts)
}

fn decode_with(input: impl AsRef<[u8]>, opts: &Options) -> Result<Vec<u8>, utilify_base45::Error> {
    decode_all(input.as_ref(), opts)
}

const GREEK: &str = "αβγδεζηθικλμνξοπρστυφχψωABCDEFGHIJKLMNOPQRSTU";

#[test]
fn validation() {
    assert_eq!(
        Alphabet::new("abc"),
        Err(AlphabetError::WrongLength { length: 3 })
    );
    assert_eq!(
        Alphabet::new(&"x".repeat(46)),
        Err(AlphabetError::WrongLength { length: 46 })
    );
    // Length counts characters, not bytes.
    assert!(Alphabet::new(GREEK).is_ok());
    let dup = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./0";
    assert_eq!(
        Alphabet::new(dup),
        Err(AlphabetError::DuplicateSymbol {
            symbol: '0',
            first: 0,
            second: 44
        })
    );
    assert!(
        AlphabetError::WrongLength { length: 3 }
            .to_string()
            .contains('3')
    );
}

#[test]
fn unicode_alphabet() {
    let opts = Options::rfc9285().with_alphabet(Alphabet::new(GREEK).unwrap());
    // Same digits as RFC 9285's "%69 VD92EX0".
    assert_eq!(encode_with(b"Hello!!", &opts), "OηκMHξκγοJα");
    assert_eq!(decode_with("OηκMHξκγοJα", &opts).unwrap(), b"Hello!!");
    assert_eq!(
        ek(decode_with("Oηκ!", &opts)),
        (
            ErrorKind::InvalidCharacter {
                character: Some('!')
            },
            5
        )
    );
    // The position of a group is its first symbol's byte offset.
    assert_eq!(
        ek(decode_with("OηκUUU", &opts)),
        (
            ErrorKind::TripletOutOfRange {
                value: 44 * (1 + 45 + 2025)
            },
            5
        )
    );
    // Invalid UTF-8.
    assert_eq!(
        ek(decode_with(b"O\xff", &opts)),
        (ErrorKind::InvalidCharacter { character: None }, 1)
    );
    // A multi-byte symbol split across reads, and an incomplete one at the end.
    assert_eq!(
        ek(decode_with(b"O\xce", &opts)),
        (ErrorKind::InvalidCharacter { character: None }, 1)
    );
    // Astral characters are ordinary symbols here.
    let emoji: String = (0x1F600..0x1F600 + 45).filter_map(char::from_u32).collect();
    let opts = Options::rfc9285().with_alphabet(Alphabet::new(&emoji).unwrap());
    let e = encode_with(&[1, 2, 3], &opts);
    assert_eq!(decode_with(&e, &opts).unwrap(), [1, 2, 3]);
}

#[test]
fn rfc_alphabet_from_string() {
    assert_eq!(
        Alphabet::new("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:").unwrap(),
        Alphabet::RFC9285
    );
    assert_eq!(Alphabet::default(), Alphabet::RFC9285);
    assert_eq!(
        Alphabet::RFC9285.to_string().parse::<Alphabet>(),
        Ok(Alphabet::RFC9285)
    );
}

/// Every base-45 digit, including leading zeros, is written with the
/// alphabet's own symbol for that digit (RFC 9285, Section 4).
#[test]
fn custom_alphabet_writes_zero_digits_with_its_zero_symbol() {
    let x = Alphabet::new("#123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:").unwrap();
    let opts = Options::rfc9285().with_alphabet(x);
    assert_eq!(encode_with(&[0, 1], &opts), "1##");
    assert_eq!(encode_with(&[0, 0], &opts), "###");
    assert_eq!(encode_with(&[0], &opts), "##");
    assert_eq!(decode_with("1##", &opts).unwrap(), [0, 1]);
    // `0` is not in this alphabet.
    assert_eq!(
        ek(decode_with("100", &opts)),
        (
            ErrorKind::InvalidCharacter {
                character: Some('0')
            },
            1
        )
    );
}

#[test]
fn custom_alphabet_tail_checks() {
    let opts = Options::rfc9285().with_alphabet(Alphabet::new(GREEK).unwrap());
    // Two symbols worth 44 + 45 * 44 > 255.
    assert!(matches!(
        ek(decode_with("UU", &opts)),
        (ErrorKind::PairOutOfRange { .. }, 0)
    ));
    assert_eq!(
        ek(decode_with("Oηκβ", &opts)),
        (ErrorKind::DanglingSymbol, 5)
    );
}

/// Alphabets can be built and validated in `const` context.
#[test]
fn const_alphabets() {
    const GREEK_A: Alphabet = match Alphabet::new(GREEK) {
        Ok(a) => a,
        Err(_) => panic!("invalid"),
    };
    const BAD: Result<Alphabet, AlphabetError> = Alphabet::new("aa");
    const DUP: Result<Alphabet, AlphabetError> =
        Alphabet::new("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./0");
    const OPTS: Options = Options::RFC9285.with_alphabet(GREEK_A);
    assert_eq!(GREEK_A, Alphabet::new(GREEK).unwrap());
    assert_eq!(BAD, Err(AlphabetError::WrongLength { length: 2 }));
    assert!(matches!(
        DUP,
        Err(AlphabetError::DuplicateSymbol {
            first: 0,
            second: 44,
            ..
        })
    ));
    assert_eq!(OPTS.encode(b"Hello!!"), "OηκMHξκγοJα");
    assert_eq!(Alphabet::try_from(GREEK), Ok(GREEK_A));
    assert_eq!(Options::from(GREEK_A), OPTS);
    // Mixed widths: 1, 2, 3 and 4 bytes.
    let mixed: String = "aé日😀"
        .chars()
        .chain("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+".chars())
        .collect();
    let a = Alphabet::new(&mixed).unwrap();
    assert_eq!(a.to_string(), mixed);
    let opts = Options::RFC9285.with_alphabet(a);
    for data in [&b""[..], b"\0", b"\0\0", b"\x01\x02\x03", b"Hello, world"] {
        let s = encode_with(data, &opts);
        assert_eq!(decode_with(&s, &opts).unwrap(), data);
    }
    assert!(format!("{a:?}").starts_with("Alphabet(\"aé日😀0"));
}
