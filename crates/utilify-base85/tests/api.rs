//! The slice, buffer, length and `Display` entry points, line breaking
//! (PLRM 3rd ed. §3.13.3) and error positions.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_base85::{Alphabet, Delimiters, Error, ErrorKind, Options};

const PRESETS: [Options; 7] = [
    Options::ASCII85_BARE,
    Options::ASCII85,
    Options::ADOBE,
    Options::BTOA,
    Options::Z85,
    Options::Z85_PADDED,
    Options::RFC1924,
];

#[test]
fn into_appends_and_restores_on_error() {
    let mut s = String::from("x=");
    assert_eq!(
        Options::ASCII85_BARE.encode_into(b"Hello", &mut s).unwrap(),
        7
    );
    assert_eq!(s, "x=87cURDZ");
    assert!(Options::Z85.encode_into(b"abc", &mut s).is_err());
    assert_eq!(s, "x=87cURDZ");

    let mut v = vec![1, 2];
    assert_eq!(
        Options::ASCII85_BARE
            .decode_into("87cURDZ", &mut v)
            .unwrap(),
        5
    );
    assert_eq!(v, b"\x01\x02Hello");
    let err = Options::ASCII85_BARE
        .decode_into("87cURDZv", &mut v)
        .unwrap_err();
    assert_eq!(
        err,
        Error::new(ErrorKind::InvalidByte { byte: b'v' }, Some(7))
    );
    assert_eq!(v, b"\x01\x02Hello");
}

#[test]
fn to_slice() {
    let data = b"Hello World!";
    for opts in PRESETS {
        let expected = opts.encode(data).unwrap();
        let mut buf = vec![0u8; expected.len()];
        assert_eq!(
            opts.encode_to_slice(data, &mut buf).unwrap(),
            expected.len()
        );
        assert_eq!(buf, expected.as_bytes());
        let mut short = vec![0u8; expected.len() - 1];
        assert_eq!(
            opts.encode_to_slice(data, &mut short).unwrap_err().kind(),
            ErrorKind::OutputTooSmall
        );

        let mut out = vec![0u8; opts.max_decoded_len(expected.len())];
        let n = opts.decode_to_slice(&expected, &mut out).unwrap();
        assert_eq!(&out[..n], data);
        let mut short = [0u8; 11];
        assert_eq!(
            opts.decode_to_slice(&expected, &mut short)
                .unwrap_err()
                .kind(),
            ErrorKind::OutputTooSmall
        );
    }
}

#[test]
fn lengths() {
    assert_eq!(Options::ASCII85_BARE.encoded_len([0u8; 9]).unwrap(), 4); // "zz!!"
    assert_eq!(Options::ASCII85_BARE.max_encoded_len(9), Some(12));
    assert_eq!(Options::ADOBE.encoded_len(b"").unwrap(), 4);
    assert_eq!(Options::ADOBE.max_encoded_len(0), Some(4));
    assert_eq!(
        Options::Z85.encoded_len(b"abc").unwrap_err().kind(),
        ErrorKind::InvalidInputLength { len: 3 }
    );
    assert_eq!(Options::ASCII85_BARE.max_encoded_len(usize::MAX), None);
    assert_eq!(Options::ASCII85_BARE.decoded_len("<~zz!!~>").unwrap(), 9);
    assert_eq!(Options::ASCII85_BARE.max_decoded_len(3), 12);
    assert_eq!(Options::Z85.max_decoded_len(10), 8);
    assert_eq!(Options::Z85_PADDED.max_decoded_len(7), 5);
    assert_eq!(
        Options::ASCII85_BARE.decoded_len("!!z").unwrap_err(),
        Error::new(ErrorKind::MisplacedShorthand { byte: b'z' }, Some(2))
    );
}

#[test]
fn display() {
    let data = b"\0\0\0\0Hello";
    for opts in PRESETS {
        if let Ok(s) = opts.encode(data) {
            let d = opts.display(data).unwrap();
            assert_eq!(d.to_string(), s);
            assert_eq!(d.data(), data);
            assert_eq!(d.options(), &opts);
        } else {
            assert!(opts.display(data).is_err());
        }
    }
}

/// PLRM §3.13.3: the encoder "inserts a newline in the encoded output at
/// least once every 80 characters"; decoders ignore it.
#[test]
fn line_width() {
    let data: Vec<u8> = (0..=255).collect();
    let opts = Options::ADOBE.line_width(80);
    let s = opts.encode(&data).unwrap();
    assert!(s.lines().all(|l| l.len() <= 80));
    assert!(s.lines().count() > 3);
    assert!(s.starts_with("<~") && s.ends_with("~>"));
    assert!(!s.ends_with('\n'));
    assert_eq!(opts.decode(&s).unwrap(), data);
    assert_eq!(Options::ADOBE.decode(&s).unwrap(), data);
    assert_eq!(opts.encoded_len(&data).unwrap(), s.len());

    // Delimiters are never split.
    let narrow = Options::ADOBE.line_width(3);
    let s = narrow.encode(b"Hello").unwrap();
    assert_eq!(s, "<~8\n7cU\nRDZ\n~>");
    assert_eq!(narrow.decode(&s).unwrap(), b"Hello");
    let one = Options::ADOBE.line_width(1);
    assert_eq!(one.encode(b"ab").unwrap(), "<~\n@\n:\nB\n~>");
    assert_eq!(one.encode(b"").unwrap(), "<~\n~>");
    assert_eq!(Options::ADOBE.line_width(4).encode(b"").unwrap(), "<~~>");

    // The decoder could not read it back without ignoring white space.
    assert_eq!(
        Options::Z85
            .line_width(10)
            .encode([0u8; 4])
            .unwrap_err()
            .kind(),
        ErrorKind::LineWidthWithoutWhitespace
    );
    let z85ish = Options::Z85.ignore_whitespace(true).line_width(4);
    assert_eq!(z85ish.encode([0u8; 8]).unwrap(), "0000\n0000\n00");
}

#[test]
fn line_width_lengths_match() {
    let data: Vec<u8> = (0..40u8).map(|i| if i % 9 == 0 { 0 } else { i }).collect();
    for width in 0..12 {
        for opts in [
            Options::ASCII85_BARE,
            Options::ADOBE,
            Options::BTOA,
            Options::Z85_PADDED.ignore_whitespace(true),
        ] {
            let opts = opts.line_width(width);
            for n in 0..data.len() {
                let s = opts.encode(&data[..n]).unwrap();
                assert_eq!(
                    opts.encoded_len(&data[..n]).unwrap(),
                    s.len(),
                    "{opts:?} {n}"
                );
                assert!(opts.max_encoded_len(n).unwrap() >= s.len());
                assert_eq!(opts.decode(&s).unwrap(), &data[..n]);
                if width >= 4 {
                    assert!(s.lines().all(|l| l.len() <= width), "{s:?}");
                }
            }
        }
    }
}

/// Single pass: the first problem in input order wins.
#[test]
fn first_error_in_input_order() {
    let e = |k, p| Err(Error::new(k, Some(p)));
    assert_eq!(
        Options::ASCII85_BARE.decode("<~v~x"),
        e(ErrorKind::InvalidByte { byte: b'v' }, 2)
    );
    assert_eq!(
        Options::ASCII85_BARE.decode("<~8~>x"),
        e(ErrorKind::TruncatedGroup, 2)
    );
    assert_eq!(
        Options::ASCII85_BARE.decode("<~88~>x"),
        e(ErrorKind::TrailingData, 6)
    );
    assert_eq!(
        Options::ADOBE.decode("  x"),
        e(ErrorKind::MissingStartDelimiter, 2)
    );
    assert_eq!(
        Options::ADOBE.decode("<x"),
        e(ErrorKind::MissingStartDelimiter, 0)
    );
    assert_eq!(
        Options::ADOBE.decode("<"),
        e(ErrorKind::MissingStartDelimiter, 0)
    );
    assert_eq!(
        Options::ADOBE.decode(""),
        e(ErrorKind::MissingStartDelimiter, 0)
    );
    assert_eq!(
        Options::ASCII85_BARE.decode("<~8"),
        e(ErrorKind::MissingEndDelimiter, 3)
    );
    // `<` without `~` is a symbol.
    assert_eq!(
        Options::ASCII85_BARE.decode("<"),
        e(ErrorKind::TruncatedGroup, 0)
    );
    assert_eq!(Options::ASCII85_BARE.decode(" <<").unwrap().len(), 1);
    assert_eq!(
        Options::ASCII85_BARE.decode("<<").unwrap(),
        Options::ASCII85_BARE
            .delimiters(Delimiters::None)
            .decode("<<")
            .unwrap()
    );
}

/// `<` as a shorthand would make a leading `<~` ambiguous.
#[test]
fn angle_bracket_shorthand_needs_no_delimiters() {
    let alphabet = Alphabet::Z85.as_str().replace('<', "\"");
    let alphabet: Alphabet = alphabet.parse().unwrap();
    let opts = Options::Z85_PADDED
        .alphabet(alphabet)
        .zero_group(Some(b'<'));
    assert_eq!(opts.encode([0u8; 4]).unwrap(), "<");
    assert_eq!(
        opts.delimiters(Delimiters::Optional)
            .validate()
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidShorthand { byte: b'<' }
    );
}

#[test]
fn getters_and_traits() {
    let o = Options::BTOA.line_width(72);
    assert_eq!(o.get_alphabet(), &Alphabet::ASCII85);
    assert_eq!(o.get_zero_group(), Some(b'z'));
    assert_eq!(o.get_space_group(), Some(b'y'));
    assert!(o.get_partial());
    assert_eq!(o.get_delimiters(), Delimiters::Optional);
    assert!(o.get_ignore_whitespace());
    assert!(!o.get_skip_invalid());
    assert_eq!(o.get_line_width(), 72);
    assert_eq!(Alphabet::Z85.to_string(), Alphabet::Z85.as_str());
    assert_eq!(
        Alphabet::try_from(&b"abc"[..]).unwrap_err().kind(),
        ErrorKind::AlphabetLength { len: 3 }
    );
    assert_eq!(Alphabet::RFC1924.as_ref().len(), 85);
    fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<Error>();
    assert_send_sync::<Options>();
    assert_send_sync::<utilify_base85::EncoderWriter<Vec<u8>>>();
    assert_send_sync::<utilify_base85::DecoderReader<&'static [u8]>>();
    const CUSTOM: Alphabet = match Alphabet::new(Alphabet::Z85.symbols()) {
        Ok(a) => a,
        Err(_) => Alphabet::ASCII85,
    };
    assert_eq!(CUSTOM, Alphabet::Z85);
    assert!(ErrorKind::DelimiterInAlphabet.is_config());
    assert!(!ErrorKind::Overflow.is_config());
}

#[test]
fn io_error_conversion() {
    let e = Error::new(ErrorKind::Overflow, Some(3));
    let io: std::io::Error = e.into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(Error::try_from(io).unwrap(), e);
    let io: std::io::Error = Error::new(ErrorKind::InvalidInputLength { len: 3 }, None).into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidInput);
    let other = std::io::Error::other("x");
    assert_eq!(
        Error::try_from(other).unwrap_err().kind(),
        std::io::ErrorKind::Other
    );
}

/// PLRM 3rd ed. §3.13.3 / ISO 32000-1 §7.4.3: the filter writes the `~>`
/// EOD marker and a newline at least every 80 characters; no `<~`.
#[test]
fn filter_preset_conforms() {
    let data = [b'a'; 128];
    let s = Options::ASCII85.encode(data).unwrap();
    assert!(s.ends_with("~>"));
    assert!(!s.starts_with("<~"));
    assert!(s.lines().count() >= 2);
    assert!(s.lines().all(|l| l.len() <= 80), "{s}");
    assert_eq!(Options::ASCII85.decode(&s).unwrap(), data);
    assert_eq!(utilify_base85::encode(data), s);
    assert_eq!(Options::default(), Options::ASCII85);
    // The decoder requires the EOD marker and does not treat `<~` as a
    // delimiter.
    assert_eq!(
        Options::ASCII85.decode("87cURD]i"),
        Err(Error::new(ErrorKind::MissingEndDelimiter, Some(8)))
    );
    assert_eq!(
        Options::ASCII85.decode("<~87cURD]i~>"),
        Err(Error::new(ErrorKind::InvalidEndDelimiter, Some(1)))
    );
    assert_eq!(Options::ASCII85.decode("~>").unwrap(), b"");
    assert_eq!(Options::ASCII85.encode(b"").unwrap(), "~>");

    let s = Options::ADOBE.encode(data).unwrap();
    assert!(s.starts_with("<~") && s.ends_with("~>"));
    assert!(s.lines().all(|l| l.len() <= 80));
    assert_eq!(Options::ADOBE.decode(&s).unwrap(), data);

    let bare = Options::ASCII85_BARE.encode(data).unwrap();
    assert_eq!(bare.len(), 160);
    assert!(!bare.contains(['\n', '~']));
    let custom = Options::ASCII85_BARE.delimiters(Delimiters::End);
    assert_eq!(custom.encode(b"Hello").unwrap(), "87cURDZ~>");
}

/// Owned decoding reserves at most a small first chunk before the input is
/// validated.
#[test]
fn reservation_is_capped() {
    let junk = vec![b'v'; 16 << 20];
    let mut v = Vec::new();
    assert!(Options::ASCII85_BARE.decode_into(&junk, &mut v).is_err());
    assert!(v.capacity() <= 64 * 1024, "{}", v.capacity());
    let ws = vec![b' '; 16 << 20];
    let out = Options::ASCII85_BARE.decode(&ws).unwrap();
    assert!(out.is_empty() && out.capacity() <= 64 * 1024);
}
