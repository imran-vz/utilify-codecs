//! RFC 2045 §6.7 vectors and rules. Section and rule numbers refer to
//! <https://www.rfc-editor.org/rfc/rfc2045#section-6.7>.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use utilify_quoted_printable::{
    DecodeOptions, EncodeOptions, Error, LineEnding, Mode, decode, decode_with, encode, encode_with,
};

fn lenient(input: &[u8]) -> Vec<u8> {
    decode_with(input, &DecodeOptions::LENIENT).expect("lenient never fails")
}

/// §6.7 rule 5 example: the RFC's encoding decodes to the raw line.
#[test]
fn rule5_example_decodes() {
    let raw = b"Now's the time for all folk to come to the aid of their country.";
    let encoded = b"Now's the time =\r\nfor all folk to come=\r\n to the aid of their country.";
    assert_eq!(decode(encoded).unwrap(), raw);
    assert_eq!(lenient(encoded), raw);
    // Our encoder needs no soft break: the line is under 76 characters.
    assert_eq!(encode(raw), std::str::from_utf8(raw).unwrap());
}

/// §6.7 rule 1 examples: form feed is "=0C", equal sign is "=3D".
#[test]
fn rule1_examples() {
    assert_eq!(encode(b"\x0C"), "=0C");
    assert_eq!(encode(b"="), "=3D");
    assert_eq!(decode(b"=0C=3D").unwrap(), b"\x0C=");
    // Uppercase is required; lowercase is rejected when strict (NOTE 1).
    assert_eq!(encode(b"\xAB\xCD\xEF"), "=AB=CD=EF");
    assert_eq!(decode(b"=0c"), Err(Error::InvalidEscape { position: 0 }));
}

/// §6.7 rule 2: 33..=60 and 62..=126 are literal; everything else not.
#[test]
fn rule2_literal_range() {
    for b in (0u8..=255).filter(|&b| b != b'\n') {
        let out = encode(&[b, b'x']);
        let literal = matches!(b, 33..=60 | 62..=126 | b' ' | b'\t');
        if literal {
            assert_eq!(out.as_bytes(), [b, b'x'], "byte {b:#04x}");
        } else {
            assert_eq!(out, format!("={b:02X}x"));
        }
    }
}

/// §6.7 rule 3: TAB/SPACE never at the end of an encoded line; trailing
/// white space is deleted when decoding.
#[test]
fn rule3_white_space() {
    assert_eq!(encode(b"a b"), "a b");
    assert_eq!(encode(b"a "), "a=20");
    assert_eq!(encode(b"a\t"), "a=09");
    assert_eq!(encode(b"a  \r\nb\t\r\n"), "a =20\r\nb=09\r\n");
    assert_eq!(decode(b"a  \t\r\nb \t").unwrap(), b"a\r\nb");
    assert_eq!(decode(b"a=20  \r\n").unwrap(), b"a \r\n");
    // A soft line break may follow white space (rule 3), and transport
    // padding after the "=" is ignored (grammar: transport-padding).
    assert_eq!(decode(b"a =\r\nb").unwrap(), b"a b");
    assert_eq!(decode(b"a = \t\r\nb").unwrap(), b"a b");
}

/// §6.7 rule 4: hard line breaks in text; "=0D", "=0A", "=0A=0D" and
/// "=0D=0A" in binary data.
#[test]
fn rule4_line_breaks() {
    assert_eq!(encode(b"a\r\nb\r\n"), "a\r\nb\r\n");
    assert_eq!(encode(b"a\nb"), "a\r\nb");
    assert_eq!(encode(b"a\rb"), "a=0Db");
    let binary = EncodeOptions::RFC2045.mode(Mode::Binary);
    assert_eq!(encode_with(b"\r\n\n\r", &binary), "=0D=0A=0A=0D");
    assert_eq!(decode(b"=0D=0A=0A=0D").unwrap(), b"\r\n\n\r");
    assert_eq!(decode(b"a\r\nb").unwrap(), b"a\r\nb");
    let lf = DecodeOptions::STRICT.line_ending(LineEnding::Lf);
    assert_eq!(decode_with(b"a\r\nb\r\n", &lf).unwrap(), b"a\nb\n");
    let lf_out = EncodeOptions::RFC2045.line_ending(LineEnding::Lf);
    assert_eq!(encode_with(b"a\r\nb", &lf_out), "a\nb");
}

/// §6.7 rule 5: at most 76 characters, counting the "=" but not CRLF.
#[test]
fn rule5_line_length() {
    assert_eq!(encode(&[b'a'; 76]), "a".repeat(76));
    assert_eq!(encode(&[b'a'; 77]), format!("{}=\r\naa", "a".repeat(75)));
    // An escape is never split; the line holds as much as fits.
    let input = [&[b'a'; 73][..], b"=bc"].concat();
    assert_eq!(encode(&input), format!("{}=\r\n=3Dbc", "a".repeat(73)));
    let input = [&[b'a'; 72][..], b"=bc"].concat();
    assert_eq!(encode(&input), format!("{}=3D=\r\nbc", "a".repeat(72)));
    // The last line of a paragraph may use all 76 columns.
    let input = [&[b'a'; 73][..], b"="].concat();
    assert_eq!(encode(&input), format!("{}=3D", "a".repeat(73)));
    let input = [&[b'a'; 74][..], b"="].concat();
    assert_eq!(encode(&input), format!("{}=\r\n=3D", "a".repeat(74)));
    // Trailing-space escape counts too.
    let input = [&[b'a'; 74][..], b" "].concat();
    assert_eq!(encode(&input), format!("{}=\r\n=20", "a".repeat(74)));
    // Custom line length.
    let short = EncodeOptions::RFC2045.line_length(10);
    assert_eq!(
        encode_with(b"abcdefghijklmnop", &short),
        "abcdefghi=\r\njklmnop"
    );
    assert_eq!(EncodeOptions::RFC2045.line_length(1).get_line_length(), 4);
    let tiny = EncodeOptions::RFC2045.line_length(4);
    assert_eq!(encode_with(b"\xFF\xFFa", &tiny), "=FF=\r\n=FFa");
    // Decoding: 76 is fine, 77 is rejected when strict (NOTE 5).
    assert!(decode(&[b'a'; 76]).is_ok());
    let long = [b'a'; 77];
    assert_eq!(
        decode(&long),
        Err(Error::LineTooLong {
            position: 0,
            length: 77
        })
    );
    assert_eq!(lenient(&long), long);
    let second = [&b"ok\r\n"[..], &[b'b'; 80]].concat();
    assert_eq!(
        decode(&second),
        Err(Error::LineTooLong {
            position: 4,
            length: 80
        })
    );
    // Transport padding does not count towards the length.
    let padded = [&[b'a'; 76][..], b"   "].concat();
    assert_eq!(decode(&padded).unwrap(), [b'a'; 76]);
}

/// §6.7 NOTE on illegal substrings, items 1–5, strict and lenient.
#[test]
fn note_illegal_substrings() {
    // (1) lowercase hex.
    assert_eq!(decode(b"x=3d"), Err(Error::InvalidEscape { position: 1 }));
    assert_eq!(lenient(b"x=3d=Ab"), b"x=\xAB");
    // (2) "=" followed by a non-hex character: keep both unchanged.
    assert_eq!(
        decode(b"50% =off"),
        Err(Error::InvalidEscape { position: 4 })
    );
    assert_eq!(lenient(b"50% =off"), b"50% =off");
    assert_eq!(lenient(b"==41"), b"==41");
    assert_eq!(lenient(b"=4x"), b"=4x");
    // (3) "=" as the ultimate or penultimate character.
    assert_eq!(decode(b"ab="), Err(Error::EqualsAtEnd { position: 2 }));
    assert_eq!(decode(b"ab= "), Err(Error::EqualsAtEnd { position: 2 }));
    assert_eq!(decode(b"ab=4"), Err(Error::InvalidEscape { position: 2 }));
    assert_eq!(lenient(b"ab=4"), b"ab=4");
    assert_eq!(lenient(b"ab="), b"ab"); // treated as a soft line break
    assert_eq!(decode(b"ab=\r\n").unwrap(), b"ab"); // legal: soft break, empty last line
    // (4) control characters and octets > 126; bare CR / LF.
    assert_eq!(
        decode(b"a\x00"),
        Err(Error::InvalidCharacter {
            position: 1,
            byte: 0
        })
    );
    assert_eq!(
        decode(b"a\xE9"),
        Err(Error::InvalidCharacter {
            position: 1,
            byte: 0xE9
        })
    );
    assert_eq!(
        decode(b"a\x7F"),
        Err(Error::InvalidCharacter {
            position: 1,
            byte: 0x7F
        })
    );
    assert_eq!(lenient(b"a\x00\xE9\x7F"), b"a\x00\xE9\x7F");
    assert_eq!(decode(b"a\nb"), Err(Error::BareLineBreak { position: 1 }));
    assert_eq!(decode(b"a\rb"), Err(Error::BareLineBreak { position: 1 }));
    assert_eq!(lenient(b"a\nb=\nc\rd"), b"a\r\nbc\rd");
    // (5) overlong lines: see rule5_line_length.
}

#[test]
fn empty_and_trivial() {
    assert_eq!(encode(b""), "");
    assert_eq!(decode(b"").unwrap(), b"");
    assert_eq!(decode(b"\r\n").unwrap(), b"\r\n");
    assert_eq!(encode(b"\r\n\r\n"), "\r\n\r\n");
    assert_eq!(decode(b"=\r\n").unwrap(), b"");
}

#[test]
fn errors_display() {
    let errors = [
        Error::InvalidEscape { position: 3 },
        Error::EqualsAtEnd { position: 1 },
        Error::InvalidCharacter {
            position: 0,
            byte: 0x80,
        },
        Error::BareLineBreak { position: 9 },
        Error::LineTooLong {
            position: 0,
            length: 80,
        },
    ];
    for e in errors {
        let text = e.to_string();
        assert!(!text.is_empty());
        let _: &dyn std::error::Error = &e;
    }
    assert!(
        Error::InvalidCharacter {
            position: 0,
            byte: 0x80
        }
        .to_string()
        .contains("0x80")
    );
}

/// Inputs are large in Utilify; decoding runs on 512 KiB threads. There is
/// no recursion, so just check big inputs work there in linear time.
#[test]
fn large_input_on_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let data: Vec<u8> = (0..4_000_000u32)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
                .collect();
            for options in [
                EncodeOptions::RFC2045,
                EncodeOptions::RFC2045.mode(Mode::Binary),
            ] {
                let encoded = encode_with(&data, &options);
                let strict = decode(encoded.as_bytes()).expect("encoder output is valid");
                assert!(strict.len() >= data.len() / 2);
                let lenient = decode_with(encoded.as_bytes(), &DecodeOptions::LENIENT).unwrap();
                assert_eq!(lenient, strict);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn error_accessors() {
    use utilify_quoted_printable::ErrorKind;
    let cases = [
        (&b"=zz"[..], ErrorKind::InvalidEscape, 0),
        (b"ab=", ErrorKind::EqualsAtEnd, 2),
        (b"a\x01", ErrorKind::InvalidCharacter, 1),
        (b"a\nb", ErrorKind::BareLineBreak, 1),
        (&[b'x'; 80], ErrorKind::LineTooLong, 0),
    ];
    for (input, kind, position) in cases {
        let error = decode(input).unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(error.position(), position);
        assert!(!kind.to_string().is_empty());
        let io: std::io::Error = error.into();
        assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    }
    let input = b"line one\r\nline two\r\nbad \x01";
    let error = decode(input).unwrap_err();
    assert_eq!(error.line_column(input), (3, 5));
    assert_eq!(error.line_column(b""), (1, 1));
    fn assert_traits<T: Send + Sync + Copy + Eq + std::hash::Hash + std::error::Error + 'static>() {
    }
    assert_traits::<Error>();
}

/// The first error in input order is reported; an overlong line is
/// reported once its end is seen, with its full length.
#[test]
fn error_order() {
    assert_eq!(decode(b"=zz\n"), Err(Error::InvalidEscape { position: 0 }));
    // A pending escape or overlong line comes before the bare LF after it.
    assert_eq!(decode(b"=A\n"), Err(Error::InvalidEscape { position: 0 }));
    let mut input = vec![b'a'; 77];
    input.push(b'\n');
    assert_eq!(
        decode(&input),
        Err(Error::LineTooLong {
            position: 0,
            length: 77
        })
    );
    assert_eq!(decode(b"a= \n"), Err(Error::BareLineBreak { position: 3 }));
    let mut input = vec![b'a'; 80];
    input.extend_from_slice(b"=zz\r\n");
    assert_eq!(
        decode(&input),
        Err(Error::LineTooLong {
            position: 0,
            length: 83
        })
    );
    let mut input = b"=zz".to_vec();
    input.extend_from_slice(&[b'a'; 80]);
    assert_eq!(decode(&input), Err(Error::InvalidEscape { position: 0 }));
}

#[test]
fn into_and_fmt_variants() {
    use utilify_quoted_printable::{decode_into, encode_into, encode_to_fmt};
    let data: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    for options in [
        EncodeOptions::RFC2045,
        EncodeOptions::RFC2045.mode(Mode::Binary),
    ] {
        let mut into = String::from(">");
        encode_into(&data, &options, &mut into);
        let mut fmt = String::from(">");
        encode_to_fmt(&data, &options, &mut fmt).unwrap();
        assert_eq!(into, fmt);
        assert_eq!(&into[1..], encode_with(&data, &options));
        let mut out = vec![1];
        decode_into(&into.as_bytes()[1..], &DecodeOptions::STRICT, &mut out).unwrap();
        assert_eq!(out[1..], decode(&into.as_bytes()[1..]).unwrap()[..]);
    }
}

#[test]
fn defaults() {
    assert_eq!(EncodeOptions::default(), EncodeOptions::RFC2045);
    assert_eq!(DecodeOptions::default(), DecodeOptions::STRICT);
    assert_eq!(Mode::default(), Mode::Text);
    assert_eq!(LineEnding::default(), LineEnding::CrLf);
    assert_eq!(LineEnding::Lf.as_str(), "\n");
    assert_eq!(
        utilify_quoted_printable::Strictness::default(),
        utilify_quoted_printable::Strictness::Strict
    );
    assert_eq!(DecodeOptions::STRICT.get_max_whitespace_segments(), 1024);
}
