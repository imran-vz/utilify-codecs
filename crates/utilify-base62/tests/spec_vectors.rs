//! Vectors derived from the definitions this crate implements.
//!
//! Base62 has no standard test vectors. These follow from:
//! - positional notation (Knuth, TAOCP Vol. 2, 4.4 "Radix Conversion"):
//!   bytes are a big-endian base-256 number, the text the same number in
//!   base 62;
//! - the GMP digit order for bases 37..62 (GMP manual, 5.4 "Conversion
//!   Functions"): `0-9A-Za-z`;
//! - the Base58 leading-zero rule (draft-msporny-base58-03, section 3) for
//!   `LeadingZeros::Preserve`.

//! - fixed width (`LeadingZeros::FixedWidth`): `w(n) = min { w : 62^w ≥ 256^n }`
//!   symbols for `n` bytes, the layout of KSUID identifiers (published
//!   examples in the KSUID README, github.com/segmentio/ksuid).

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_base62::{Alphabet, Error, ErrorKind, InvalidSymbols, Options};

fn err(kind: ErrorKind, position: Option<usize>) -> (ErrorKind, Option<usize>) {
    (kind, position)
}

fn parts(e: Error) -> (ErrorKind, Option<usize>) {
    (e.kind(), e.position())
}

fn integer() -> Options {
    Options::INTEGER
}

/// Knuth 4.4: single and multi-digit values at the digit boundaries.
#[test]
fn positional_notation() {
    let cases: &[(&[u8], &str)] = &[
        (&[1], "1"),
        (&[9], "9"),
        (&[10], "A"),
        (&[35], "Z"),
        (&[36], "a"),
        (&[61], "z"),
        (&[62], "10"),
        (&[63], "11"),
        (&[255], "47"),               // 4 * 62 + 7
        (&[1, 0], "48"),              // 256 = 4 * 62 + 8
        (&[0x0f, 0x03], "zz"),        // 62^2 - 1 = 3843
        (&[0x0f, 0x04], "100"),       // 62^2
        (&[0x03, 0xa2, 0xf7], "zzz"), // 62^3 - 1
        (b"Hello", "5TP3P3v"),
    ];
    for &(bytes, text) in cases {
        for opts in [Options::new(), integer()] {
            assert_eq!(opts.encode(bytes), text, "{bytes:?}");
            assert_eq!(opts.decode(text).unwrap(), bytes, "{text}");
        }
    }
}

/// Knuth 4.4, checked against plain `u128` arithmetic.
#[test]
fn matches_u128_arithmetic() {
    fn reference(mut n: u128) -> String {
        let digits = Alphabet::GMP.symbols();
        let mut out = Vec::new();
        loop {
            out.push(digits[(n % 62) as usize]);
            n /= 62;
            if n == 0 {
                break;
            }
        }
        out.iter().rev().collect()
    }
    let mut n: u128 = 1;
    let mut state = 0x1234_5678_9abc_def0u64;
    for _ in 0..2000 {
        let bytes = n.to_be_bytes();
        let first = bytes.iter().position(|&b| b != 0).unwrap();
        assert_eq!(integer().encode(&bytes[first..]), reference(n));
        assert_eq!(integer().encode(&bytes), reference(n));
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        n = (u128::from(state) << (state % 64)) | 1;
    }
    assert_eq!(
        integer().encode(&u128::MAX.to_be_bytes()),
        reference(u128::MAX)
    );
}

/// GMP digit order versus the inverted preset; case is significant.
#[test]
fn alphabets_and_case() {
    assert_eq!(utilify_base62::decode("A").unwrap(), [10]);
    assert_eq!(utilify_base62::decode("a").unwrap(), [36]);
    let inv = Options::new().with_alphabet(Alphabet::INVERTED);
    assert_eq!(inv.decode("a").unwrap(), [10]);
    assert_eq!(inv.decode("A").unwrap(), [36]);
    assert_eq!(inv.encode(b"Hello"), "5tp3p3V");
    assert_eq!(Alphabet::GMP.digit('z'), Some(61));
    assert_eq!(Alphabet::GMP.symbol(62), None);
}

/// draft-msporny-base58-03 section 3: one zero symbol per leading zero byte.
#[test]
fn leading_zeros_preserved() {
    let cases: &[(&[u8], &str)] = &[
        (&[], ""),
        (&[0], "0"),
        (&[0, 0, 0], "000"),
        (&[0, 1], "01"),
        (&[0, 0, 61], "00z"),
        (b"\0Hello", "05TP3P3v"),
    ];
    for &(bytes, text) in cases {
        assert_eq!(utilify_base62::encode(bytes), text);
        assert_eq!(utilify_base62::decode(text).unwrap(), bytes);
    }
}

/// Pure integer conversion: leading zeros carry no information.
#[test]
fn leading_zeros_integer() {
    let opts = integer();
    assert_eq!(opts.encode(&[]), "");
    assert_eq!(opts.encode(&[0]), "0");
    assert_eq!(opts.encode(&[0, 0, 0]), "0");
    assert_eq!(opts.encode(&[0, 0, 1]), "1");
    assert_eq!(opts.decode("").unwrap(), b"");
    assert_eq!(opts.decode("0").unwrap(), [0]);
    assert_eq!(opts.decode("000").unwrap(), [0]);
    assert_eq!(opts.decode("001").unwrap(), [1]);
}

#[test]
fn strict_errors_carry_positions() {
    let e = utilify_base62::decode("ab!c").unwrap_err();
    assert_eq!(parts(e), err(ErrorKind::InvalidSymbol('!'), Some(2)));
    let e = utilify_base62::decode("aé1").unwrap_err();
    assert_eq!(parts(e), err(ErrorKind::InvalidSymbol('é'), Some(1)));
    let e = utilify_base62::decode("5TP3P3v\n").unwrap_err();
    assert_eq!(parts(e), err(ErrorKind::InvalidSymbol('\n'), Some(7)));
    let skip = Options::new().with_invalid_symbols(InvalidSymbols::Skip);
    assert_eq!(skip.decode(" 0 5TP3P3v\n").unwrap(), b"\0Hello");
    assert_eq!(skip.decode("!").unwrap(), b"");
    let e = utilify_base62::decode("-").unwrap_err();
    assert_eq!(e.to_string(), "invalid Base62 symbol '-' at byte 0");
}

#[test]
fn alphabet_validation() {
    let d = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    assert_eq!(
        parts(Alphabet::new(&d[..61]).unwrap_err()),
        err(ErrorKind::AlphabetLength { len: 61 }, None)
    );
    assert_eq!(
        parts(Alphabet::new(&format!("{d}_")).unwrap_err()),
        err(ErrorKind::AlphabetLength { len: 63 }, None)
    );
    assert_eq!(
        parts(Alphabet::new(&format!("{}0", &d[..61])).unwrap_err()),
        err(ErrorKind::DuplicateSymbol('0'), Some(61))
    );
    // Any 62 distinct characters work, including non-ASCII ones.
    let custom = format!("{}é€", &d[..60]);
    let alphabet = Alphabet::new(&custom).unwrap();
    assert!(!alphabet.is_ascii());
    assert_eq!(alphabet.max_symbol_len(), 3);
    assert_eq!(alphabet.to_string(), custom);
    assert_eq!(custom.parse::<Alphabet>(), Ok(alphabet.clone()));
    let opts = Options::new().with_alphabet(alphabet);
    assert_eq!(opts.encode(&[61]), "€");
    assert_eq!(opts.encode(&[60]), "é");
    assert_eq!(opts.decode("1€").unwrap(), [123]);
    assert_eq!(
        parts(opts.decode("z").unwrap_err()),
        err(ErrorKind::InvalidSymbol('z'), Some(0))
    );
    assert_eq!(opts.max_encoded_len(1), Some(6));
    assert_eq!(opts.encode_u64(61), "€");
    assert_eq!(opts.decode_u64("1€"), Ok(123));
}

/// Lenient decoding combined with integer conversion: foreign characters
/// are dropped before the digits are read; no digits at all is empty.
#[test]
fn skip_with_integer() {
    let opts = integer().with_invalid_symbols(InvalidSymbols::Skip);
    assert_eq!(opts.decode("").unwrap(), b"");
    assert_eq!(opts.decode("!").unwrap(), b"");
    assert_eq!(opts.decode(" \n").unwrap(), b"");
    assert_eq!(opts.decode("0 0").unwrap(), [0]);
    assert_eq!(opts.decode("-1.5").unwrap(), [0x43]); // "15" = 67
    assert_eq!(opts.decode("5TP 3P3v\r\n").unwrap(), b"Hello");
}

/// Decoders take arbitrary bytes; malformed UTF-8 (RFC 3629, section 3) is
/// reported with its byte offset in every mode.
#[test]
fn byte_input() {
    let utf8 = |p| err(ErrorKind::InvalidUtf8, Some(p));
    assert_eq!(utilify_base62::decode(b"05TP3P3v").unwrap(), b"\0Hello");
    assert_eq!(utilify_base62::decode(b"").unwrap(), b"");
    assert_eq!(
        parts(utilify_base62::decode([0xffu8]).unwrap_err()),
        utf8(0)
    );
    // Truncated two-byte sequence after valid text.
    assert_eq!(
        parts(utilify_base62::decode(b"5TP\xc3").unwrap_err()),
        utf8(3)
    );
    // A UTF-8 encoded surrogate (ED A0 80) is malformed.
    assert_eq!(
        parts(utilify_base62::decode(b"1\xed\xa0\x80").unwrap_err()),
        utf8(1)
    );
    // An invalid symbol before the malformed bytes is reported first.
    assert_eq!(
        parts(utilify_base62::decode(b"1!\xff").unwrap_err()),
        err(ErrorKind::InvalidSymbol('!'), Some(1))
    );
    // Skipping applies to characters, not to malformed bytes.
    for opts in [
        Options::new().with_invalid_symbols(InvalidSymbols::Skip),
        integer().with_invalid_symbols(InvalidSymbols::Skip),
        Options::FIXED_WIDTH.with_invalid_symbols(InvalidSymbols::Skip),
    ] {
        assert_eq!(parts(opts.decode(b"1 !\x80").unwrap_err()), utf8(3));
        assert_eq!(parts(opts.decode_u64(b"1 !\x80").unwrap_err()), utf8(3));
    }
    // Non-ASCII alphabet symbols decode from their UTF-8 bytes.
    let d = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let custom = Alphabet::new(&format!("{}é€", &d[..60])).unwrap();
    let opts = Options::new().with_alphabet(custom);
    assert_eq!(opts.decode("1€".as_bytes()).unwrap(), [123]);
    assert_eq!(
        parts(opts.decode(&"1€".as_bytes()[..3]).unwrap_err()),
        utf8(1)
    );
    let e = utilify_base62::decode([b'1', 0xfe]).unwrap_err();
    assert_eq!(e.to_string(), "invalid UTF-8 at byte 1");
}

/// Fixed width: `w(n)` symbols for `n` bytes, zero-padded; lossless.
#[test]
fn fixed_width() {
    let fixed = Options::FIXED_WIDTH;
    let cases: &[(&[u8], &str)] = &[
        (&[], ""),
        (&[0], "00"),
        (&[1], "01"),
        (&[255], "47"),
        (&[0, 0], "000"),
        (&[0xff, 0xff], "H31"), // 65535 = 17·62² + 3·62 + 1
        (&[0, 0, 1], "00001"),
        (b"\0Hello", "005TP3P3v"),
    ];
    for &(bytes, text) in cases {
        assert_eq!(fixed.encode(bytes), text, "{bytes:?}");
        assert_eq!(fixed.decode(text).unwrap(), bytes, "{text}");
    }
    // Lengths that are no byte length's width.
    for text in ["0", "0000", "00000000"] {
        assert_eq!(
            parts(fixed.decode(text).unwrap_err()),
            err(ErrorKind::InvalidLength { len: text.len() }, None)
        );
    }
    // Two symbols hold 0..3843, one byte only 0..255.
    assert_eq!(fixed.decode("47").unwrap(), [255]);
    assert_eq!(
        parts(fixed.decode("48").unwrap_err()),
        err(ErrorKind::Overflow, None)
    );
    assert_eq!(
        parts(fixed.decode("zz").unwrap_err()),
        err(ErrorKind::Overflow, None)
    );
    // Skipped characters do not count towards the width.
    let lenient = fixed.with_invalid_symbols(InvalidSymbols::Skip);
    assert_eq!(lenient.decode("000-01").unwrap(), [0, 0, 1]);
}

/// The KSUID README's examples: 20 bytes ↔ 27 symbols, GMP alphabet.
#[test]
fn ksuid_examples() {
    let fixed = Options::FIXED_WIDTH;
    let raw: Vec<u8> = (0..20)
        .map(|i| {
            u8::from_str_radix(
                &"0669F7EFB5A1CD34B5F99D1154FB6853345C9735"[2 * i..2 * i + 2],
                16,
            )
            .unwrap()
        })
        .collect();
    assert_eq!(fixed.encode(&raw), "0ujtsYcgvSTl8PAuAdqWYSMnLOv");
    assert_eq!(fixed.decode("0ujtsYcgvSTl8PAuAdqWYSMnLOv").unwrap(), raw);
    assert_eq!(fixed.encode(&[0; 20]), "000000000000000000000000000");
    assert_eq!(fixed.encode(&[0xff; 20]), "aWgEPTl1tmebfsQzFP4bxwgy80V");
    // One above the largest 20-byte value.
    assert_eq!(
        parts(fixed.decode("aWgEPTl1tmebfsQzFP4bxwgy80W").unwrap_err()),
        err(ErrorKind::Overflow, None)
    );
}

/// Fixed-width text in code-point order sorts like the bytes.
#[test]
fn fixed_width_sorts() {
    let fixed = Options::FIXED_WIDTH;
    let mut values: Vec<[u8; 5]> = (0..500u32)
        .map(|i| {
            let x = i.wrapping_mul(2_654_435_761);
            [
                (x >> 24) as u8,
                (x >> 16) as u8,
                (x >> 8) as u8,
                x as u8,
                i as u8,
            ]
        })
        .collect();
    values.sort_unstable();
    let texts: Vec<String> = values.iter().map(|v| fixed.encode(v)).collect();
    assert!(texts.windows(2).all(|w| w[0] < w[1]));
}

/// Positional notation on machine integers.
#[test]
fn integers() {
    let cases: &[(u128, &str)] = &[
        (0, "0"),
        (9, "9"),
        (10, "A"),
        (61, "z"),
        (62, "10"),
        (3843, "zz"),
        (3844, "100"),
        (u128::from(u64::MAX), "LygHa16AHYF"),
        (u128::MAX, "7n42DGM5Tflk9n8mt7Fhc7"),
    ];
    for &(value, text) in cases {
        assert_eq!(utilify_base62::encode_u128(value), text);
        assert_eq!(utilify_base62::decode_u128(text), Ok(value));
        if let Ok(v) = u64::try_from(value) {
            assert_eq!(utilify_base62::encode_u64(v), text);
            assert_eq!(utilify_base62::decode_u64(text), Ok(v));
        }
    }
    // Leading zero symbols carry no weight.
    assert_eq!(utilify_base62::decode_u64("000zz"), Ok(3843));
    // Out of range, empty, and fixed width.
    assert_eq!(
        parts(utilify_base62::decode_u64("LygHa16AHYG").unwrap_err()),
        err(ErrorKind::Overflow, None)
    );
    assert_eq!(
        parts(utilify_base62::decode_u128("7n42DGM5Tflk9n8mt7Fhc8").unwrap_err()),
        err(ErrorKind::Overflow, None)
    );
    assert_eq!(
        parts(utilify_base62::decode_u64("").unwrap_err()),
        err(ErrorKind::InvalidLength { len: 0 }, None)
    );
    let fixed = Options::FIXED_WIDTH;
    assert_eq!(fixed.encode_u64(0), "00000000000");
    assert_eq!(fixed.encode_u128(0), "0000000000000000000000");
    assert_eq!(fixed.decode_u64("0000000000z"), Ok(61));
    assert_eq!(
        parts(fixed.decode_u64("z").unwrap_err()),
        err(ErrorKind::InvalidLength { len: 1 }, None)
    );
    // The inverted alphabet swaps the cases.
    let inv = Options::new().with_alphabet(Alphabet::INVERTED);
    assert_eq!(inv.encode_u64(10), "a");
    assert_eq!(inv.decode_u64("A"), Ok(36));
}

/// Errors come in a fixed order: limit, syntax, length, range.
#[test]
fn error_order() {
    let opts = Options::new().with_max_input_len(4);
    assert_eq!(
        parts(opts.decode("12345").unwrap_err()),
        err(ErrorKind::InputTooLong { limit: 4 }, Some(4))
    );
    assert_eq!(
        parts(opts.decode_u64("!!!!!").unwrap_err()),
        err(ErrorKind::InputTooLong { limit: 4 }, Some(4))
    );
    // A symbol error after an overflowing prefix is still reported.
    assert_eq!(
        parts(utilify_base62::decode_u64("zzzzzzzzzzzzz!").unwrap_err()),
        err(ErrorKind::InvalidSymbol('!'), Some(13))
    );
    // Wrong width before range.
    assert_eq!(
        parts(Options::FIXED_WIDTH.decode_u64("zzzzzzzzzzzz").unwrap_err()),
        err(ErrorKind::InvalidLength { len: 12 }, None)
    );
    assert_eq!(
        parts(Options::FIXED_WIDTH.decode_u64("zzzzzzzzzzz").unwrap_err()),
        err(ErrorKind::Overflow, None)
    );
}

/// Review round 1: the closest approach of n·log_62(256) to an integer
/// below 2^64 used to send `max_encoded_len` into big-integer powers. It is
/// now constant time; the neighbours sweep the boundary.
#[test]
fn width_at_the_hardest_lengths() {
    let q: u64 = 5_795_314_259_739_611_067;
    let w: u64 = 7_786_527_628_764_808_736;
    let Ok(q) = usize::try_from(q) else {
        return; // 32-bit targets cannot express the length.
    };
    let opts = Options::new();
    assert_eq!(opts.max_encoded_len(q), usize::try_from(w).ok());
    assert_eq!(
        Options::new()
            .with_alphabet(
                Alphabet::new(&format!(
                    "{}é€",
                    &"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"[..60]
                ))
                .unwrap()
            )
            .max_encoded_len(q),
        None // 3 bytes per symbol overflows usize
    );
    let mut previous = opts.max_encoded_len(q - 50).unwrap();
    for n in q - 49..q + 50 {
        let next = opts.max_encoded_len(n).unwrap();
        // Each byte adds one or two symbols (log_62 256 = 1.34…).
        assert!(next == previous + 1 || next == previous + 2, "n = {n}");
        previous = next;
    }
    assert!(opts.max_encoded_len(usize::MAX).is_none());
}

#[test]
fn limits() {
    assert_eq!(Options::new().max_input_len(), 64 * 1024);
    let at_limit = "1".repeat(64 * 1024);
    assert!(utilify_base62::decode(&at_limit).is_ok());
    let over = "1".repeat(64 * 1024 + 1);
    assert_eq!(
        parts(utilify_base62::decode(&over).unwrap_err()),
        err(ErrorKind::InputTooLong { limit: 65536 }, Some(65536))
    );
    // The limit counts input bytes, skipped ones included.
    let skip = Options::new()
        .with_invalid_symbols(InvalidSymbols::Skip)
        .with_max_input_len(3);
    assert!(skip.decode("  1").is_ok());
    assert!(skip.decode("   1").is_err());
}

#[test]
fn buffers_and_display() {
    let opts = Options::new();
    let mut s = String::from("id:");
    opts.encode_into(b"Hello", &mut s);
    assert_eq!(s, "id:5TP3P3v");
    let mut buf = [0u8; 7];
    assert_eq!(opts.encode_to_slice(b"Hello", &mut buf), Ok(7));
    assert_eq!(&buf, b"5TP3P3v");
    let mut small = [0u8; 6];
    assert_eq!(
        parts(opts.encode_to_slice(b"Hello", &mut small).unwrap_err()),
        err(ErrorKind::BufferTooSmall { needed: 7 }, None)
    );
    assert_eq!(small, [0; 6]);

    let mut v = vec![9];
    assert_eq!(opts.decode_into("05TP3P3v", &mut v), Ok(6));
    assert_eq!(v, b"\x09\0Hello");
    assert!(opts.decode_into("5T!", &mut v).is_err());
    assert_eq!(v, b"\x09\0Hello");
    let mut out = [0u8; 6];
    assert_eq!(opts.decode_to_slice("05TP3P3v", &mut out), Ok(6));
    assert_eq!(&out, b"\0Hello");
    assert_eq!(
        parts(opts.decode_to_slice("05TP3P3v", &mut out[..5]).unwrap_err()),
        err(ErrorKind::BufferTooSmall { needed: 6 }, None)
    );

    let mut text = String::new();
    opts.encode_to_fmt(b"Hello", &mut text).unwrap();
    assert_eq!(text, "5TP3P3v");
    assert_eq!(format!("{}", utilify_base62::display(b"Hello")), "5TP3P3v");
    assert_eq!(format!("[{:>9}]", opts.display(b"Hello")), "[  5TP3P3v]");
    assert_eq!(
        format!("[{:-<9}]", utilify_base62::encode_u64(62)),
        "[10-------]"
    );
}

/// 100 KB in both directions (the benchmark size), with the limit lifted.
#[test]
fn large_input_round_trip() {
    let data: Vec<u8> = (0..100 * 1024u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let opts = Options::new().with_max_input_len(usize::MAX);
    let text = opts.encode(&data);
    assert_eq!(opts.decode(&text).unwrap(), data);
    let fixed = Options::FIXED_WIDTH.with_max_input_len(usize::MAX);
    assert_eq!(fixed.decode(fixed.encode(&data)).unwrap(), data);
}
