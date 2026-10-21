//! Spec vectors and rules.
//!
//! - PLRM: PostScript Language Reference, 3rd ed., §3.13.3 (ASCII85Encode /
//!   ASCII85Decode) and §3.2.2 (ASCII base-85 strings); same rules in
//!   ISO 32000-1 §7.4.3.
//! - ZMQ RFC 32/Z85 (<https://rfc.zeromq.org/spec/32/>).
//! - RFC 1924 (<https://www.rfc-editor.org/rfc/rfc1924>).

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::net::Ipv6Addr;

use utilify_base85::{Alphabet, Delimiters, Error, ErrorKind, Options, rfc1924};

/// The bare Ascii85 groups (no EOD marker, no line breaks).
fn encode(data: impl AsRef<[u8]>) -> String {
    Options::ASCII85_BARE.encode(data).unwrap()
}

fn decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>, Error> {
    Options::ASCII85_BARE.decode(input)
}

// ---------- ZMQ RFC 32/Z85 ----------

const Z85_FRAME: [u8; 8] = [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B];

/// RFC 32 "Test Case": the 8-byte frame SHALL encode as "HelloWorld".
#[test]
fn z85_test_case() {
    assert_eq!(Options::Z85.encode(Z85_FRAME).unwrap(), "HelloWorld");
    assert_eq!(Options::Z85.decode(b"HelloWorld").unwrap(), Z85_FRAME);
}

/// RFC 32 "Formal Specification": the value table.
#[test]
fn z85_alphabet_table() {
    let table =
        "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";
    assert_eq!(Alphabet::Z85.symbols().as_slice(), table.as_bytes());
    assert_eq!(Alphabet::Z85.value(b'0'), Some(0));
    assert_eq!(Alphabet::Z85.value(b'#'), Some(84));
    // "binary zero strings should be easily visible": zero maps to '0'.
    assert_eq!(Options::Z85.encode([0; 8]).unwrap(), "0000000000");
}

/// RFC 32: binary frame length divisible by 4, string length by 5.
#[test]
fn z85_length_rules() {
    assert_eq!(
        Options::Z85.encode(b"abc"),
        Err(Error::new(ErrorKind::InvalidInputLength { len: 3 }, None))
    );
    assert_eq!(Options::Z85.encode(b"").unwrap(), "");
    assert_eq!(
        Options::Z85.decode(b"HelloWor"),
        Err(Error::new(ErrorKind::IncompleteGroup, Some(5)))
    );
    assert_eq!(
        Options::Z85.decode(b"Hello World"),
        Err(Error::new(ErrorKind::InvalidByte { byte: b' ' }, Some(5)))
    );
    // 85^5 - 1 > 2^32 - 1: "#####" is not a 32-bit value.
    assert_eq!(
        Options::Z85.decode(b"Hello#####"),
        Err(Error::new(ErrorKind::Overflow, Some(5)))
    );
    // The largest 32-bit value.
    let max = Options::Z85.encode([0xFF; 4]).unwrap();
    assert_eq!(max, "%nSc0");
    assert_eq!(Options::Z85.decode(max.as_bytes()).unwrap(), [0xFF; 4]);
}

#[test]
fn z85_padded() {
    for n in 0..12 {
        let data: Vec<u8> = (0..n).map(|i| (i * 37 + 5) as u8).collect();
        let s = Options::Z85_PADDED.encode(&data).unwrap();
        assert_eq!(s.len(), n / 4 * 5 + if n % 4 == 0 { 0 } else { n % 4 + 1 });
        assert_eq!(Options::Z85_PADDED.decode(s.as_bytes()).unwrap(), data);
    }
    assert_eq!(Options::Z85_PADDED.encode(Z85_FRAME).unwrap(), "HelloWorld");
    assert_eq!(
        Options::Z85_PADDED.decode(b"Hello0"),
        Err(Error::new(ErrorKind::TruncatedGroup, Some(5)))
    );
}

// ---------- RFC 1924 ----------

/// RFC 1924 §5 worked example.
#[test]
fn rfc1924_example() {
    let addr: Ipv6Addr = "1080:0:0:0:8:800:200C:417A".parse().unwrap();
    assert_eq!(u128::from(addr), 21932261930451111902915077091070067066);
    let s = rfc1924::encode(addr);
    assert_eq!(s, "4)+k&C#VzJ4br>0wv%Yp");
    // Digits 4-68-70-46-66-12-63-31-61-19-4-37-53-75-0-58-57-65-34-51.
    let digits: Vec<u8> = s
        .bytes()
        .map(|b| Alphabet::RFC1924.value(b).unwrap())
        .collect();
    assert_eq!(
        digits,
        [
            4, 68, 70, 46, 66, 12, 63, 31, 61, 19, 4, 37, 53, 75, 0, 58, 57, 65, 34, 51
        ]
    );
    assert_eq!(rfc1924::decode(s.as_bytes()).unwrap(), addr);
}

/// RFC 1924 §4.2 character set and §6 fixed length.
#[test]
fn rfc1924_rules() {
    let set =
        "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";
    assert_eq!(Alphabet::RFC1924.symbols().as_slice(), set.as_bytes());
    // §4.2: the nine omitted characters.
    for b in *b"\"',./:[]\\" {
        assert!(!Alphabet::RFC1924.contains(b));
    }
    assert_eq!(
        rfc1924::encode(Ipv6Addr::UNSPECIFIED),
        "00000000000000000000"
    );
    let max = Ipv6Addr::from(u128::MAX);
    let s = rfc1924::encode(max);
    assert_eq!(s, "=r54lj&NUUO~Hi%c2ym0");
    assert_eq!(rfc1924::decode(s.as_bytes()).unwrap(), max);
    // §4.1: 85^20 > 2^128, so some 20-digit strings are not addresses.
    assert_eq!(
        rfc1924::decode(b"~~~~~~~~~~~~~~~~~~~~"),
        Err(Error::new(ErrorKind::Overflow, Some(0)))
    );
    assert_eq!(
        rfc1924::decode(b"=r54lj&NUUO~Hi%c2ym1"),
        Err(Error::new(ErrorKind::Overflow, Some(0)))
    );
    assert_eq!(
        rfc1924::decode(b"0000"),
        Err(Error::new(ErrorKind::InvalidAddressLength { len: 4 }, None))
    );
    assert_eq!(
        rfc1924::decode(b"0000000000000000000."),
        Err(Error::new(ErrorKind::InvalidByte { byte: b'.' }, Some(19)))
    );
}

#[test]
fn rfc1924_alphabet_for_data() {
    let data = b"any data at all";
    let s = Options::RFC1924.encode(data).unwrap();
    assert!(s.bytes().all(|b| Alphabet::RFC1924.contains(b)));
    assert_eq!(Options::RFC1924.decode(s.as_bytes()).unwrap(), data);
    // '~' is a symbol, so delimiters can't be combined with this alphabet.
    assert_eq!(
        Options::RFC1924
            .delimiters(Delimiters::Optional)
            .encode(b"x"),
        Err(Error::new(ErrorKind::DelimiterInAlphabet, None))
    );
}

// ---------- Adobe Ascii85 (PLRM §3.13.3) ----------

#[test]
fn ascii85_groups() {
    assert_eq!(encode(b"Hello World!"), "87cURD]i,\"Ebo80");
    assert_eq!(decode(b"87cURD]i,\"Ebo80").unwrap(), b"Hello World!");
    // Four bytes become five characters ! (0x21) .. u (0x75), base-85 digits
    // b1 b2 b3 b4 b5 with value b1*85^4 + ... + b5, plus 33 each.
    assert_eq!(encode([0, 0, 0, 1]), "!!!!\"");
    assert_eq!(encode([0xFF; 4]), "s8W-!");
    assert_eq!(decode(b"s8W-!").unwrap(), [0xFF; 4]);
}

/// "If all four binary bytes are 0, they are encoded as z" — only for a
/// full group.
#[test]
fn ascii85_zero_group() {
    assert_eq!(encode([0; 4]), "z");
    assert_eq!(encode([0; 8]), "zz");
    assert_eq!(encode([0; 5]), "z!!");
    assert_eq!(encode([0]), "!!");
    assert_eq!(decode(b"z").unwrap(), [0; 4]);
    assert_eq!(decode(b"!!!!!").unwrap(), [0; 4]);
    assert_eq!(decode(b"zz!!").unwrap(), [0; 9]);
    // z is valid only between groups.
    assert_eq!(
        decode(b"!!z!!!"),
        Err(Error::new(
            ErrorKind::MisplacedShorthand { byte: b'z' },
            Some(2)
        ))
    );
}

/// "Given n (1, 2, or 3) bytes of binary data, the encoder first appends
/// 4 - n zero bytes ... writes only the first n + 1 characters"; a final
/// partial group of one character is an error.
#[test]
fn ascii85_partial_group() {
    assert_eq!(encode(b"Hello "), "87cURD]f");
    assert_eq!(decode(b"87cURD]f").unwrap(), b"Hello ");
    // The decoder pads with u (digit 84), so other final digits also work.
    assert_eq!(decode(b"87cURD]i").unwrap(), b"Hello ");
    assert_eq!(encode(b"a"), "@/");
    assert_eq!(encode(b"ab"), "@:B");
    assert_eq!(encode(b"abc"), "@:E^");
    assert_eq!(decode(b"@:E^").unwrap(), b"abc");
    assert_eq!(
        decode(b"87cUR8"),
        Err(Error::new(ErrorKind::TruncatedGroup, Some(5)))
    );
    // A partial group padded with u's that still exceeds 2^32 - 1.
    assert_eq!(decode(b"uu"), Err(Error::new(ErrorKind::Overflow, Some(0))));
}

/// "Impossible combinations" are errors: groups above 2^32 - 1.
#[test]
fn ascii85_overflow() {
    assert_eq!(
        decode(b"s8W-\""),
        Err(Error::new(ErrorKind::Overflow, Some(0)))
    );
    assert_eq!(
        decode(b"zuuuuu"),
        Err(Error::new(ErrorKind::Overflow, Some(1)))
    );
}

/// White space (PLRM Table 3.1) is ignored; other characters are errors.
#[test]
fn ascii85_whitespace_and_bad_characters() {
    assert_eq!(
        decode(b" 87cU\tRD]i,\n\r\"Eb\x0co80\0 ").unwrap(),
        b"Hello World!"
    );
    assert_eq!(
        decode(b"87cUv"),
        Err(Error::new(ErrorKind::InvalidByte { byte: b'v' }, Some(4)))
    );
    assert_eq!(
        decode(b"87\xFFcU"),
        Err(Error::new(ErrorKind::InvalidByte { byte: 0xFF }, Some(2)))
    );
    assert_eq!(
        Options::ASCII85_BARE
            .ignore_whitespace(false)
            .decode(b"87 cU"),
        Err(Error::new(ErrorKind::InvalidByte { byte: b' ' }, Some(2)))
    );
    assert_eq!(
        Options::ASCII85_BARE
            .skip_invalid(true)
            .decode(b"87|cU{RD]i")
            .unwrap(),
        b"Hello "
    );
}

/// `~>` is the end-of-data marker; `<~` opens an ASCII base-85 string
/// (§3.2.2).
#[test]
fn ascii85_delimiters() {
    assert_eq!(decode(b"<~87cURD]i,\"Ebo80~>").unwrap(), b"Hello World!");
    assert_eq!(decode(b"  <~87cURD]i~>\n").unwrap(), b"Hello ");
    assert_eq!(decode(b"87cURD]i~>").unwrap(), b"Hello ");
    assert_eq!(decode(b"<~~>").unwrap(), b"");
    assert_eq!(decode(b"~>").unwrap(), b"");
    assert_eq!(
        decode(b"<~87cURD]i"),
        Err(Error::new(ErrorKind::MissingEndDelimiter, Some(10)))
    );
    assert_eq!(
        decode(b"<~87cU~RD]i~>"),
        Err(Error::new(ErrorKind::InvalidEndDelimiter, Some(6)))
    );
    assert_eq!(
        decode(b"<~87cURD]i~>x"),
        Err(Error::new(ErrorKind::TrailingData, Some(12)))
    );
    assert_eq!(
        decode(b"<~87cURD]i~"),
        Err(Error::new(ErrorKind::InvalidEndDelimiter, Some(10)))
    );
    let none = Options::ASCII85_BARE.delimiters(Delimiters::None);
    assert_eq!(
        none.decode(b"87cURD]i~>"),
        Err(Error::new(ErrorKind::InvalidByte { byte: b'~' }, Some(8)))
    );
}

#[test]
fn adobe_strings() {
    assert_eq!(
        Options::ADOBE.encode(b"Hello World!").unwrap(),
        "<~87cURD]i,\"Ebo80~>"
    );
    assert_eq!(Options::ADOBE.encode(b"").unwrap(), "<~~>");
    assert_eq!(
        Options::ADOBE.decode(b"<~87cURD]i,\"Ebo80~>").unwrap(),
        b"Hello World!"
    );
    assert_eq!(
        Options::ADOBE.decode(b"87cURD]i~>"),
        Err(Error::new(ErrorKind::MissingStartDelimiter, Some(0)))
    );
    assert_eq!(
        Options::ADOBE.decode(b"<~87cURD]i"),
        Err(Error::new(ErrorKind::MissingEndDelimiter, Some(10)))
    );
}

/// btoa 4.2: `y` stands for four spaces.
#[test]
fn btoa_y() {
    assert_eq!(encode(b"    "), "+<VdL");
    assert_eq!(Options::BTOA.encode(b"        \0\0\0\0").unwrap(), "yyz");
    assert_eq!(Options::BTOA.encode(b"   ").unwrap(), "+<Vd");
    assert_eq!(Options::BTOA.decode(b"yyz").unwrap(), b"        \0\0\0\0");
    assert_eq!(
        Options::BTOA.decode(b"+<y"),
        Err(Error::new(
            ErrorKind::MisplacedShorthand { byte: b'y' },
            Some(2)
        ))
    );
    // Without the option, y is just an invalid character.
    assert_eq!(
        decode(b"y"),
        Err(Error::new(ErrorKind::InvalidByte { byte: b'y' }, Some(0)))
    );
}

// ---------- Custom alphabets and options ----------

#[test]
fn custom_alphabet() {
    let symbols: Vec<u8> = Alphabet::ASCII85.symbols().iter().rev().copied().collect();
    let alphabet = Alphabet::new(&symbols).unwrap();
    let opts = Options::ASCII85_BARE
        .alphabet(alphabet)
        .zero_group(Some(b'~'))
        .delimiters(Delimiters::None);
    let data = b"\0\0\0\0custom alphabet\0";
    let s = opts.encode(data).unwrap();
    assert!(s.starts_with('~'));
    assert_eq!(opts.decode(s.as_bytes()).unwrap(), data);
    assert_eq!(opts.encode([0xFF; 4]).unwrap(), "#^?iu");
}

#[test]
fn alphabet_validation() {
    assert_eq!(
        Alphabet::new(b"abc"),
        Err(Error::new(ErrorKind::AlphabetLength { len: 3 }, None))
    );
    let mut dup = *Alphabet::ASCII85.symbols();
    dup[1] = b'!';
    assert_eq!(
        Alphabet::new(&dup),
        Err(Error::new(ErrorKind::DuplicateSymbol { byte: b'!' }, None))
    );
    let mut high = *Alphabet::ASCII85.symbols();
    high[0] = 0xE9;
    assert_eq!(
        Alphabet::new(&high),
        Err(Error::new(ErrorKind::NonAscii { byte: 0xE9 }, None))
    );
    assert_eq!(Alphabet::new(Alphabet::Z85.symbols()), Ok(Alphabet::Z85));
    assert_eq!(Alphabet::default(), Alphabet::ASCII85);
    assert!(format!("{:?}", Alphabet::Z85).contains("0123456789abc"));
}

#[test]
fn options_validation() {
    let o = Options::ASCII85_BARE.zero_group(Some(b'a'));
    assert_eq!(
        o.encode(b""),
        Err(Error::new(
            ErrorKind::ShorthandInAlphabet { byte: b'a' },
            None
        ))
    );
    assert_eq!(
        o.decode(b""),
        Err(Error::new(
            ErrorKind::ShorthandInAlphabet { byte: b'a' },
            None
        ))
    );
    let o = Options::ASCII85_BARE.zero_group(Some(b' '));
    assert_eq!(
        o.encode(b""),
        Err(Error::new(ErrorKind::InvalidShorthand { byte: b' ' }, None))
    );
    let o = Options::ASCII85_BARE.zero_group(Some(b'~'));
    assert_eq!(
        o.encode(b""),
        Err(Error::new(ErrorKind::InvalidShorthand { byte: b'~' }, None))
    );
    let o = Options::BTOA.space_group(Some(b'z'));
    assert_eq!(
        o.encode(b""),
        Err(Error::new(ErrorKind::InvalidShorthand { byte: b'z' }, None))
    );
    let o = Options::ASCII85_BARE.zero_group(Some(0xC0));
    assert_eq!(
        o.encode(b""),
        Err(Error::new(ErrorKind::NonAscii { byte: 0xC0 }, None))
    );
    assert_eq!(Options::default(), Options::ASCII85);
}

/// The preset alphabets are the ones printed in PLRM §3.13.3, RFC 32 and
/// RFC 1924 §4.2.
#[test]
fn preset_alphabets() {
    let ascii85: Vec<u8> = (b'!'..=b'u').collect();
    assert_eq!(Alphabet::ASCII85.symbols().as_slice(), ascii85.as_slice());
    assert_eq!(
        Alphabet::Z85.symbols(),
        b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#"
    );
    assert_eq!(
        Alphabet::RFC1924.symbols(),
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~"
    );
    assert_eq!(
        Options::Z85_PADDED.zero_group(Some(b'z')).encode(b""),
        Err(Error::new(
            ErrorKind::ShorthandInAlphabet { byte: b'z' },
            None
        ))
    );
}

#[test]
fn errors_display() {
    let errors = [
        Error::new(ErrorKind::InvalidByte { byte: b'\n' }, Some(3)),
        Error::new(ErrorKind::MisplacedShorthand { byte: b'z' }, Some(1)),
        Error::new(ErrorKind::Overflow, Some(0)),
        Error::new(ErrorKind::TruncatedGroup, Some(5)),
        Error::new(ErrorKind::IncompleteGroup, Some(5)),
        Error::new(ErrorKind::InvalidInputLength { len: 3 }, None),
        Error::new(ErrorKind::MissingStartDelimiter, None),
        Error::new(ErrorKind::MissingEndDelimiter, None),
        Error::new(ErrorKind::InvalidEndDelimiter, Some(2)),
        Error::new(ErrorKind::TrailingData, Some(9)),
        Error::new(ErrorKind::InvalidAddressLength { len: 4 }, None),
        Error::new(ErrorKind::AlphabetLength { len: 3 }, None),
        Error::new(ErrorKind::DuplicateSymbol { byte: b'!' }, None),
        Error::new(ErrorKind::NonAscii { byte: 0xFF }, None),
        Error::new(ErrorKind::ShorthandInAlphabet { byte: b'z' }, None),
        Error::new(ErrorKind::InvalidShorthand { byte: b' ' }, None),
        Error::new(ErrorKind::DelimiterInAlphabet, None),
    ];
    for e in errors {
        let msg = e.to_string();
        assert!(!msg.is_empty());
        let _: &dyn std::error::Error = &e;
        assert!(!e.kind().to_string().is_empty());
    }
    assert_eq!(
        Error::new(ErrorKind::InvalidByte { byte: b'\n' }, Some(3)).to_string(),
        "invalid character '\\n' at index 3"
    );
}

/// No recursion: large inputs decode on a 512 KiB thread (Utilify's decoder
/// stack size).
#[test]
fn large_input_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let data: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
            for opts in [Options::ASCII85_BARE, Options::Z85_PADDED, Options::BTOA] {
                let s = opts.encode(&data).unwrap();
                assert_eq!(opts.decode(s.as_bytes()).unwrap(), data);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Regression: a white-space alphabet symbol conflicts with ignoring white
/// space (the decoder would read layout as data), so validation rejects it;
/// with white space not ignored the symbol works.
#[test]
fn whitespace_symbol_requires_whitespace_to_be_significant() {
    let mut symbols = *utilify_base85::Alphabet::ASCII85.symbols();
    symbols[0] = b' ';
    let alphabet = utilify_base85::Alphabet::new(&symbols).expect("85 distinct symbols");
    let ignoring = utilify_base85::Options::ASCII85_BARE.alphabet(alphabet);
    assert_eq!(
        ignoring.validate(),
        Err(utilify_base85::Error::new(
            ErrorKind::WhitespaceInAlphabet { byte: b' ' },
            None
        ))
    );
    assert!(ignoring.decode(b"     ").is_err());
    let significant = ignoring.ignore_whitespace(false);
    assert_eq!(significant.validate(), Ok(()));
    let encoded = significant.encode([0, 0, 0, 0]).expect("encodes");
    assert_eq!(
        significant.decode(encoded.as_bytes()).expect("decodes"),
        [0, 0, 0, 0]
    );
}
