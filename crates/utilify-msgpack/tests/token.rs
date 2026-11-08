//! The wire-level API: `TokenReader` reports every object's format,
//! `TokenWriter` writes caller-chosen formats. Vectors follow the
//! MessagePack specification (<https://github.com/msgpack/msgpack/blob/master/spec.md>,
//! last modified 2017-08-09), section "Formats".
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use proptest::prelude::*;
use utilify_msgpack::{
    DecodeError, DecodeErrorKind, DecodeOptions, EncodeErrorKind, EncodeOptions, Extension, Format,
    Integer, Map, Str, Timestamp, Token, TokenReader, TokenWriter, Value, decode, encode,
};

const ALL_FORMATS: [Format; 36] = [
    Format::PositiveFixint,
    Format::FixMap,
    Format::FixArray,
    Format::FixStr,
    Format::Nil,
    Format::False,
    Format::True,
    Format::Bin8,
    Format::Bin16,
    Format::Bin32,
    Format::Ext8,
    Format::Ext16,
    Format::Ext32,
    Format::Float32,
    Format::Float64,
    Format::Uint8,
    Format::Uint16,
    Format::Uint32,
    Format::Uint64,
    Format::Int8,
    Format::Int16,
    Format::Int32,
    Format::Int64,
    Format::FixExt1,
    Format::FixExt2,
    Format::FixExt4,
    Format::FixExt8,
    Format::FixExt16,
    Format::Str8,
    Format::Str16,
    Format::Str32,
    Format::Array16,
    Format::Array32,
    Format::Map16,
    Format::Map32,
    Format::NegativeFixint,
];

fn int(n: i128) -> Token<'static> {
    Token::Integer(Integer::try_from(n).unwrap())
}

fn read_all(bytes: &[u8]) -> Vec<(Format, Token<'_>)> {
    TokenReader::new(bytes).collect::<Result<_, _>>().unwrap()
}

fn write_all(tokens: &[(Format, Token<'_>)]) -> Vec<u8> {
    let mut w = TokenWriter::new(Vec::new());
    for &(f, t) in tokens {
        w.write_as(f, t).unwrap();
    }
    w.finish().unwrap()
}

/// One object in a given format, both ways: the reader reports the format
/// and token, the writer reproduces the bytes, and the value decoder
/// accepts them.
fn vector(format: Format, token: Token<'_>, bytes: &[u8]) {
    let tail_len = match token {
        Token::Array(n) => n as usize,
        Token::Map(n) => 2 * n as usize,
        _ => 0,
    };
    let mut input = bytes.to_vec();
    input.extend(std::iter::repeat_n(0xc0, tail_len)); // nil elements
    let mut r = TokenReader::new(&input);
    assert_eq!(
        r.next_token().unwrap(),
        Some((format, token)),
        "{bytes:02x?}"
    );
    assert_eq!(r.position(), bytes.len());
    let mut w = TokenWriter::new(Vec::new());
    w.write_as(format, token).unwrap();
    assert_eq!(w.get_ref()[..], bytes[..], "{format}");
    assert!(decode(&input).is_ok());
    assert_eq!(Format::from_marker(bytes[0]), Some(format));
}

// ------------------------------------------------------------ spec vectors

/// "int format family", including forms larger than the value needs.
#[test]
fn int_formats() {
    vector(Format::PositiveFixint, int(0), &[0x00]);
    vector(Format::PositiveFixint, int(127), &[0x7f]);
    vector(Format::NegativeFixint, int(-1), &[0xff]);
    vector(Format::NegativeFixint, int(-32), &[0xe0]);
    vector(Format::Uint8, int(5), &[0xcc, 5]);
    vector(Format::Uint16, int(5), &[0xcd, 0, 5]);
    vector(Format::Uint32, int(5), &[0xce, 0, 0, 0, 5]);
    vector(Format::Uint64, int(5), &[0xcf, 0, 0, 0, 0, 0, 0, 0, 5]);
    vector(
        Format::Uint64,
        int(u64::MAX.into()),
        &[0xcf, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
    );
    vector(Format::Int8, int(5), &[0xd0, 5]);
    vector(Format::Int8, int(-128), &[0xd0, 0x80]);
    vector(Format::Int16, int(-2), &[0xd1, 0xff, 0xfe]);
    vector(Format::Int32, int(5), &[0xd2, 0, 0, 0, 5]);
    vector(Format::Int64, int(5), &[0xd3, 0, 0, 0, 0, 0, 0, 0, 5]);
    vector(
        Format::Int64,
        int(i64::MIN.into()),
        &[0xd3, 0x80, 0, 0, 0, 0, 0, 0, 0],
    );
}

/// "nil format", "bool format family", "float format family".
#[test]
fn scalar_formats() {
    vector(Format::Nil, Token::Nil, &[0xc0]);
    vector(Format::False, Token::Bool(false), &[0xc2]);
    vector(Format::True, Token::Bool(true), &[0xc3]);
    vector(
        Format::Float32,
        Token::Float32(1.5),
        &[0xca, 0x3f, 0xc0, 0, 0],
    );
    vector(
        Format::Float64,
        Token::Float64(1.5),
        &[0xcb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0],
    );
}

/// "str format family", "bin format family".
#[test]
fn str_and_bin_formats() {
    vector(Format::FixStr, Token::Str(b"ab"), b"\xa2ab");
    vector(Format::Str8, Token::Str(b"ab"), b"\xd9\x02ab");
    vector(Format::Str16, Token::Str(b"ab"), b"\xda\x00\x02ab");
    vector(Format::Str32, Token::Str(b"ab"), b"\xdb\x00\x00\x00\x02ab");
    vector(Format::Str8, Token::Str(b""), b"\xd9\x00");
    vector(Format::Bin8, Token::Bin(&[7]), &[0xc4, 1, 7]);
    vector(Format::Bin16, Token::Bin(&[7]), &[0xc5, 0, 1, 7]);
    vector(Format::Bin32, Token::Bin(&[7]), &[0xc6, 0, 0, 0, 1, 7]);
    let long = [b'x'; 300];
    let mut bytes = vec![0xda, 0x01, 0x2c];
    bytes.extend_from_slice(&long);
    vector(Format::Str16, Token::Str(&long), &bytes);
}

/// "array format family", "map format family": a 3-element array as
/// array 16 or array 32.
#[test]
fn container_formats() {
    vector(Format::FixArray, Token::Array(3), &[0x93]);
    vector(Format::Array16, Token::Array(3), &[0xdc, 0, 3]);
    vector(Format::Array32, Token::Array(3), &[0xdd, 0, 0, 0, 3]);
    vector(Format::FixMap, Token::Map(2), &[0x82]);
    vector(Format::Map16, Token::Map(2), &[0xde, 0, 2]);
    vector(Format::Map32, Token::Map(0), &[0xdf, 0, 0, 0, 0]);
    let bytes = write_all(&[
        (Format::Array16, Token::Array(3)),
        (Format::Nil, Token::Nil),
        (Format::Nil, Token::Nil),
        (Format::Nil, Token::Nil),
    ]);
    assert_eq!(decode(&bytes).unwrap(), Value::from(vec![Value::Nil; 3]));
}

/// "ext format family": the same type and payload as fixext or as ext
/// 8/16/32 are told apart by the reader; the value decoder sees one value.
#[test]
fn ext_formats() {
    let ext = |data: &'static [u8]| Token::Ext { type_id: 5, data };
    vector(Format::FixExt1, ext(&[1]), &[0xd4, 5, 1]);
    vector(Format::FixExt2, ext(&[1, 2]), &[0xd5, 5, 1, 2]);
    vector(Format::FixExt4, ext(&[1, 2, 3, 4]), &[0xd6, 5, 1, 2, 3, 4]);
    vector(
        Format::FixExt8,
        ext(&[0; 8]),
        &[0xd7, 5, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    let mut b16 = vec![0xd8, 5];
    b16.extend([0; 16]);
    vector(Format::FixExt16, ext(&[0; 16]), &b16);
    vector(Format::Ext8, ext(&[1, 2, 3, 4]), &[0xc7, 4, 5, 1, 2, 3, 4]);
    vector(
        Format::Ext16,
        ext(&[1, 2, 3, 4]),
        &[0xc8, 0, 4, 5, 1, 2, 3, 4],
    );
    vector(
        Format::Ext32,
        ext(&[1, 2, 3, 4]),
        &[0xc9, 0, 0, 0, 4, 5, 1, 2, 3, 4],
    );
    vector(Format::Ext8, ext(&[]), &[0xc7, 0, 5]);
    vector(
        Format::Ext8,
        Token::Ext {
            type_id: -128,
            data: &[9],
        },
        &[0xc7, 1, 0x80, 9],
    );

    let fix = [0xd6, 5, 1, 2, 3, 4];
    let wide = [0xc7, 4, 5, 1, 2, 3, 4];
    assert_eq!(read_all(&fix)[0].1, read_all(&wide)[0].1);
    assert_ne!(read_all(&fix)[0].0, read_all(&wide)[0].0);
    assert_eq!(decode(&fix).unwrap(), decode(&wide).unwrap());
}

/// "Timestamp extension type": timestamp 32 written as ext 8 instead of
/// fixext 4 is still a timestamp to the value decoder.
#[test]
fn timestamp_in_a_wider_ext_format() {
    let data = 1_514_862_245u32.to_be_bytes();
    let bytes = write_all(&[(
        Format::Ext8,
        Token::Ext {
            type_id: -1,
            data: &data,
        },
    )]);
    assert_eq!(bytes, [0xc7, 4, 0xff, 0x5a, 0x4a, 0xf6, 0xa5]);
    assert_eq!(
        decode(&bytes).unwrap(),
        Value::Timestamp(Timestamp::from_seconds(1_514_862_245))
    );
    let (f, t) = read_all(&bytes)[0];
    assert_eq!(f, Format::Ext8);
    let Token::Ext { type_id: -1, data } = t else {
        panic!()
    };
    assert_eq!(
        Extension::new(-1, data.to_vec())
            .to_typed::<Timestamp>()
            .unwrap()
            .seconds(),
        1_514_862_245
    );
}

/// "Formats / Overview": every first byte has the format of the table.
#[test]
fn overview_first_bytes() {
    let expect = |b: u8| -> Option<Format> {
        Some(match b {
            0x00..=0x7f => Format::PositiveFixint,
            0x80..=0x8f => Format::FixMap,
            0x90..=0x9f => Format::FixArray,
            0xa0..=0xbf => Format::FixStr,
            0xc1 => return None,
            0xe0..=0xff => Format::NegativeFixint,
            _ => {
                ALL_FORMATS[ALL_FORMATS.iter().position(|f| {
                    let names = [
                        (0xc0, "nil"),
                        (0xc2, "false"),
                        (0xc3, "true"),
                        (0xc4, "bin 8"),
                        (0xc5, "bin 16"),
                        (0xc6, "bin 32"),
                        (0xc7, "ext 8"),
                        (0xc8, "ext 16"),
                        (0xc9, "ext 32"),
                        (0xca, "float 32"),
                        (0xcb, "float 64"),
                        (0xcc, "uint 8"),
                        (0xcd, "uint 16"),
                        (0xce, "uint 32"),
                        (0xcf, "uint 64"),
                        (0xd0, "int 8"),
                        (0xd1, "int 16"),
                        (0xd2, "int 32"),
                        (0xd3, "int 64"),
                        (0xd4, "fixext 1"),
                        (0xd5, "fixext 2"),
                        (0xd6, "fixext 4"),
                        (0xd7, "fixext 8"),
                        (0xd8, "fixext 16"),
                        (0xd9, "str 8"),
                        (0xda, "str 16"),
                        (0xdb, "str 32"),
                        (0xdc, "array 16"),
                        (0xdd, "array 32"),
                        (0xde, "map 16"),
                        (0xdf, "map 32"),
                    ];
                    names.iter().any(|&(m, n)| m == b && n == f.name())
                })?]
            }
        })
    };
    for b in 0u8..=255 {
        assert_eq!(Format::from_marker(b), expect(b), "{b:#04x}");
        let mut input = [0u8; 64];
        input[0] = b;
        let got = TokenReader::with_options(&input, &DecodeOptions::new().timestamps(false))
            .next_token()
            .map(|t| t.map(|(f, _)| f));
        match expect(b) {
            Some(f) => assert_eq!(got, Ok(Some(f))),
            None => assert_eq!(
                got,
                Err(DecodeError::new(DecodeErrorKind::ReservedMarker, 0))
            ),
        }
    }
}

// ---------------------------------------------------------------- writer

/// The spec's range of each format, written independently of the crate:
/// whether `token` may be written as `format`.
fn allowed(format: Format, token: &Token<'_>) -> bool {
    use Format as F;
    let in_range = |n: usize, max: usize| n <= max;
    match *token {
        Token::Nil => format == F::Nil,
        Token::Bool(b) => format == if b { F::True } else { F::False },
        Token::Float32(_) => format == F::Float32,
        Token::Float64(_) => format == F::Float64,
        Token::Integer(i) => {
            let v = i.as_i128();
            let (lo, hi): (i128, i128) = match format {
                F::PositiveFixint => (0, 127),
                F::NegativeFixint => (-32, -1),
                F::Uint8 => (0, 255),
                F::Uint16 => (0, 65535),
                F::Uint32 => (0, 4_294_967_295),
                F::Uint64 => (0, 18_446_744_073_709_551_615),
                F::Int8 => (-128, 127),
                F::Int16 => (-32768, 32767),
                F::Int32 => (-2_147_483_648, 2_147_483_647),
                F::Int64 => (-9_223_372_036_854_775_808, 9_223_372_036_854_775_807),
                _ => return false,
            };
            lo <= v && v <= hi
        }
        Token::Str(s) => match format {
            F::FixStr => in_range(s.len(), 31),
            F::Str8 => in_range(s.len(), 255),
            F::Str16 => in_range(s.len(), 65535),
            F::Str32 => true,
            _ => false,
        },
        Token::Bin(b) => match format {
            F::Bin8 => in_range(b.len(), 255),
            F::Bin16 => in_range(b.len(), 65535),
            F::Bin32 => true,
            _ => false,
        },
        Token::Array(n) => match format {
            F::FixArray => n <= 15,
            F::Array16 => n <= 65535,
            F::Array32 => true,
            _ => false,
        },
        Token::Map(n) => match format {
            F::FixMap => n <= 15,
            F::Map16 => n <= 65535,
            F::Map32 => true,
            _ => false,
        },
        Token::Ext { data, .. } => match format {
            F::FixExt1 => data.len() == 1,
            F::FixExt2 => data.len() == 2,
            F::FixExt4 => data.len() == 4,
            F::FixExt8 => data.len() == 8,
            F::FixExt16 => data.len() == 16,
            F::Ext8 => in_range(data.len(), 255),
            F::Ext16 => in_range(data.len(), 65535),
            F::Ext32 => true,
            _ => false,
        },
    }
}

fn formats_for(token: &Token<'_>) -> Vec<Format> {
    ALL_FORMATS
        .iter()
        .copied()
        .filter(|f| allowed(*f, token))
        .collect()
}

/// Every format is accepted exactly where its spec range holds the token,
/// and a refused token writes nothing.
#[test]
fn write_as_accepts_exactly_the_spec_ranges() {
    let big = vec![b'a'; 70_000];
    let mut tokens = vec![
        Token::Nil,
        Token::Bool(false),
        Token::Bool(true),
        Token::Float32(0.5),
        Token::Float64(0.5),
        Token::Str(b""),
        Token::Str(&big[..31]),
        Token::Str(&big[..32]),
        Token::Str(&big[..255]),
        Token::Str(&big[..256]),
        Token::Str(&big[..65535]),
        Token::Str(&big),
        Token::Bin(&big[..255]),
        Token::Bin(&big[..256]),
        Token::Bin(&big),
        Token::Ext {
            type_id: 0,
            data: &[],
        },
        Token::Ext {
            type_id: 0,
            data: &big[..3],
        },
        Token::Ext {
            type_id: 0,
            data: &big[..16],
        },
        Token::Ext {
            type_id: 0,
            data: &big[..256],
        },
        Token::Ext {
            type_id: 0,
            data: &big,
        },
    ];
    for n in [0u32, 15, 16, 65535, 65536, u32::MAX] {
        tokens.push(Token::Array(n));
        tokens.push(Token::Map(n));
    }
    for n in [
        0i128,
        127,
        128,
        255,
        256,
        65535,
        65536,
        4_294_967_295,
        4_294_967_296,
        i128::from(i64::MAX),
        i128::from(i64::MAX) + 1,
        i128::from(u64::MAX),
        -1,
        -32,
        -33,
        -128,
        -129,
        -32768,
        -32769,
        -2_147_483_648,
        -2_147_483_649,
        i128::from(i64::MIN),
    ] {
        tokens.push(int(n));
    }
    for t in &tokens {
        for f in ALL_FORMATS {
            let mut w = TokenWriter::new(vec![0xaa]);
            let r = w.write_as(f, *t);
            if allowed(f, t) {
                r.unwrap_or_else(|e| panic!("{f} {t:?}: {e}"));
                let mut out = w.into_inner();
                out.remove(0);
                let mut reader = TokenReader::new(&out);
                assert_eq!(reader.next_token().unwrap(), Some((f, *t)));
            } else {
                assert_eq!(
                    r.unwrap_err().kind(),
                    EncodeErrorKind::UnsuitableFormat { format: f },
                    "{f} {t:?}"
                );
                assert_eq!(w.get_ref(), &[0xaa]);
                assert_eq!(w.depth(), 0);
            }
        }
        // The smallest format is one of the allowed ones, and the first
        // (shortest) in encoded size.
        let smallest = t.smallest_format().unwrap();
        assert!(allowed(smallest, t));
        let size = |f: Format| {
            let mut w = TokenWriter::new(Vec::new());
            w.write_as(f, *t).unwrap();
            w.into_inner().len()
        };
        for f in formats_for(t) {
            assert!(size(smallest) <= size(f), "{t:?}: {smallest} vs {f}");
        }
    }
}

#[test]
fn smallest_writes_match_the_value_encoder() {
    let v = Value::from(vec![
        Value::from(1),
        Value::from(-200),
        Value::from("hello"),
        Value::Binary(vec![1, 2]),
        Value::Extension(Extension::new(3, vec![0; 4])),
        Value::Extension(Extension::new(3, vec![0; 5])),
        Value::Timestamp(Timestamp::from_seconds(1)),
        Value::Map(Map::from(vec![(Value::from("k"), Value::Nil)])),
        Value::Float(0.5),
    ]);
    let bytes = encode(&v).unwrap();
    let mut w = TokenWriter::new(Vec::new());
    for (_, t) in read_all(&bytes) {
        w.write(t).unwrap();
    }
    assert_eq!(w.finish().unwrap(), bytes);
}

/// Strings must be UTF-8 and type -1 payloads timestamps, unless the
/// options say otherwise (the same rule as the value encoder).
#[test]
fn writer_checks_like_the_encoder() {
    let mut w = TokenWriter::new(Vec::new());
    assert_eq!(
        w.write_as(Format::Str8, Token::Str(&[0xff]))
            .unwrap_err()
            .kind(),
        EncodeErrorKind::InvalidUtf8
    );
    let bad_ts = Token::Ext {
        type_id: -1,
        data: &[0; 3],
    };
    assert_eq!(
        w.write_as(Format::Ext8, bad_ts).unwrap_err().kind(),
        EncodeErrorKind::InvalidTimestamp
    );
    assert!(w.get_ref().is_empty());

    let raw = EncodeOptions::new()
        .allow_invalid_utf8(true)
        .timestamps(false);
    let mut w = TokenWriter::with_options(Vec::new(), &raw);
    w.write_as(Format::Str8, Token::Str(&[0xff])).unwrap();
    w.write_as(Format::Ext8, bad_ts).unwrap();
    let out = w.finish().unwrap();
    let lenient = DecodeOptions::new()
        .allow_invalid_utf8(true)
        .timestamps(false);
    let mut r = TokenReader::with_options(&out, &lenient);
    assert_eq!(
        r.next_token().unwrap(),
        Some((Format::Str8, Token::Str(&[0xff])))
    );
    assert_eq!(r.next_token().unwrap(), Some((Format::Ext8, bad_ts)));
    assert_eq!(r.next_token().unwrap(), None);
    // The strict reader refuses them, like `decode`.
    assert_eq!(
        TokenReader::new(&out).next_token(),
        Err(DecodeError::new(DecodeErrorKind::InvalidUtf8, 2))
    );
    assert_eq!(
        decode(&out[..3]),
        Err(DecodeError::new(DecodeErrorKind::InvalidUtf8, 2))
    );
}

#[test]
fn writer_counts_elements_and_limits_depth() {
    let mut w = TokenWriter::new(Vec::new());
    w.write(Token::Map(1)).unwrap();
    w.write(Token::Array(2)).unwrap(); // key
    assert_eq!(w.depth(), 2);
    w.write(Token::Nil).unwrap();
    assert_eq!(w.depth(), 2);
    w.write(Token::Nil).unwrap();
    assert_eq!(w.depth(), 1); // the value is still owed
    let e = w.clone().finish().unwrap_err();
    assert_eq!(e.kind(), EncodeErrorKind::Incomplete { missing: 1 });
    w.write(Token::Array(0)).unwrap();
    assert_eq!(w.depth(), 0);
    assert!(decode(&w.finish().unwrap()).is_ok());

    let mut w = TokenWriter::new(Vec::new()).max_depth(2);
    w.write(Token::Array(1)).unwrap();
    w.write(Token::Array(1)).unwrap();
    let e = w.write(Token::Array(0)).unwrap_err();
    assert_eq!(e.kind(), EncodeErrorKind::DepthLimitExceeded { limit: 2 });
    w.write(Token::Nil).unwrap();
    let out = w.finish().unwrap();
    assert_eq!(out, [0x91, 0x91, 0xc0]);
    assert!(DecodeOptions::new().max_depth(2).decode(&out).is_ok());
    assert!(DecodeOptions::new().max_depth(1).decode(&out).is_err());
}

#[cfg(feature = "std")]
#[test]
fn writer_stops_after_an_io_error() {
    #[derive(Debug)]
    struct Fails(usize);
    impl std::io::Write for Fails {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Err(std::io::Error::other("full"));
            }
            self.0 -= 1;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut w = TokenWriter::new(Fails(1));
    let e = w.write(Token::Str(b"abc")).unwrap_err(); // header ok, payload fails
    assert_eq!(e.kind(), EncodeErrorKind::Io);
    w.get_mut().0 = 10;
    assert_eq!(w.write(Token::Nil).unwrap_err().kind(), EncodeErrorKind::Io);
    assert_eq!(w.finish().unwrap_err().kind(), EncodeErrorKind::Io);
}

// ---------------------------------------------------------------- reader

#[test]
fn reader_errors_match_the_decoder() {
    let cases: &[&[u8]] = &[
        &[0x92, 0x01],
        &[0xc1],
        &[0x91, 0xc1],
        &[0xd9, 0x05, b'a'],
        &[0xcd, 0x01],
        &[0xc7],
        &[0xc7, 0x02, 0x01, 0x00],
        &[0xa2, 0xc3, 0x28],
        &[0xd6, 0xff, 0, 0, 0],
        &[0xc7, 3, 0xff, 0, 0, 0],
        &[0xd7, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0],
        &[0xdd, 0xff, 0xff, 0xff, 0xff],
    ];
    for &bytes in cases {
        let want = decode(bytes).unwrap_err();
        let got = TokenReader::new(bytes)
            .collect::<Result<Vec<_>, _>>()
            .unwrap_err();
        assert_eq!(got, want, "{bytes:02x?}");
    }
    let deep = [0x91u8; 5];
    let opts = DecodeOptions::new().max_depth(3);
    let want = opts.decode(&deep).unwrap_err();
    let got = TokenReader::with_options(&deep, &opts)
        .collect::<Result<Vec<_>, _>>()
        .unwrap_err();
    assert_eq!(got, want);
    assert_eq!(got.kind(), DecodeErrorKind::DepthLimitExceeded { limit: 3 });
}

#[test]
fn reader_is_stuck_after_an_error() {
    let mut r = TokenReader::new(&[0x92, 0xc1, 0xc0]);
    assert!(r.next_token().unwrap().is_some());
    let e = r.next_token().unwrap_err();
    assert_eq!(r.next_token().unwrap_err(), e);
    assert_eq!(r.position(), 1);
    assert_eq!(r.remaining(), [0xc1, 0xc0]);
    assert!(r.next().is_none());
}

/// Several concatenated objects; `depth` marks the boundaries.
#[test]
fn reader_reads_a_stream_of_objects() {
    let bytes = [0x01, 0x92, 0xc0, 0x91, 0x02, 0xa1, b'x'];
    let mut r = TokenReader::new(&bytes);
    let mut ends = Vec::new();
    while r.next_token().unwrap().is_some() {
        if r.depth() == 0 {
            ends.push(r.position());
        }
    }
    assert_eq!(ends, [1, 5, 7]);
}

// ---------------------------------------------------------------- properties

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Nil),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        (-200i64..200).prop_map(Value::from),
        any::<u64>().prop_map(|b| Value::Float(f64::from_bits(b))),
        any::<f32>().prop_map(Value::from),
        ".{0,40}".prop_map(Value::from),
        proptest::collection::vec(any::<u8>(), 0..300).prop_map(Value::Binary),
        (
            any::<i8>().prop_filter("not a timestamp", |t| *t != -1),
            proptest::collection::vec(any::<u8>(), 0..20)
        )
            .prop_map(|(type_id, data)| Value::Extension(Extension { type_id, data })),
        (any::<i64>(), 0u32..=999_999_999)
            .prop_map(|(s, n)| Value::Timestamp(Timestamp::new(s, n).unwrap())),
    ]
}

fn value() -> impl Strategy<Value = Value> {
    leaf().prop_recursive(5, 120, 20, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..20).prop_map(Value::from),
            proptest::collection::vec((inner.clone(), inner), 0..18)
                .prop_map(|e| Value::Map(Map::from(e))),
        ]
    })
}

/// Builds the value of one object from tokens (iteratively), as the value
/// decoder would.
fn value_from_tokens(r: &mut TokenReader<'_>) -> Result<Value, DecodeError> {
    struct Open {
        is_map: bool,
        left: u64,
        items: Vec<Value>,
    }
    let mut stack: Vec<Open> = Vec::new();
    loop {
        let (_, token) = r.next_token()?.expect("an object");
        let mut done = match token {
            Token::Nil => Value::Nil,
            Token::Bool(b) => Value::Bool(b),
            Token::Integer(i) => Value::Integer(i),
            Token::Float32(f) => Value::Float(f64::from(f)),
            Token::Float64(f) => Value::Float(f),
            Token::Str(s) => Value::String(Str::from_bytes(s.to_vec())),
            Token::Bin(b) => Value::Binary(b.to_vec()),
            Token::Ext { type_id: -1, data } => {
                Value::Timestamp(Extension::new(-1, data.to_vec()).to_typed::<Timestamp>()?)
            }
            Token::Ext { type_id, data } => {
                Value::Extension(Extension::new(type_id, data.to_vec()))
            }
            Token::Array(n) | Token::Map(n) => {
                let is_map = matches!(token, Token::Map(_));
                let left = u64::from(n) * if is_map { 2 } else { 1 };
                if left > 0 {
                    stack.push(Open {
                        is_map,
                        left,
                        items: Vec::new(),
                    });
                    continue;
                }
                if is_map {
                    Value::Map(Map::new())
                } else {
                    Value::from(Vec::<Value>::new())
                }
            }
        };
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok(done);
            };
            top.items.push(done);
            top.left -= 1;
            if top.left > 0 {
                break;
            }
            let open = stack.pop().unwrap();
            done = if open.is_map {
                let mut pairs = Vec::new();
                let mut it = open.items.into_iter();
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    pairs.push((k, v));
                }
                Value::Map(Map::from(pairs))
            } else {
                Value::from(open.items)
            };
        }
    }
}

proptest! {
    /// Re-encode every token of a value in a random allowed format: the
    /// reader reports exactly those formats and tokens, the value decoder
    /// and a value built from the tokens give the original value, and
    /// rewriting the tokens in their smallest formats gives `encode`'s
    /// bytes.
    #[test]
    fn chosen_formats_round_trip(v in value(), choices in proptest::collection::vec(any::<prop::sample::Index>(), 1..64)) {
        let smallest = encode(&v).unwrap();
        let tokens = read_all(&smallest);
        let chosen: Vec<(Format, Token<'_>)> = tokens
            .iter()
            .enumerate()
            .map(|(i, &(_, t))| {
                let fs = formats_for(&t);
                (*choices[i % choices.len()].get(&fs), t)
            })
            .collect();
        let bytes = write_all(&chosen);
        // The reader reports the chosen formats, and its tokens rewrite to
        // the same bytes (token equality would treat NaN as unequal).
        let back = read_all(&bytes);
        prop_assert_eq!(back.iter().map(|p| p.0).collect::<Vec<_>>(), chosen.iter().map(|p| p.0).collect::<Vec<_>>());
        prop_assert_eq!(&write_all(&back), &bytes);
        prop_assert_eq!(&decode(&bytes).unwrap(), &v);
        prop_assert_eq!(&value_from_tokens(&mut TokenReader::new(&bytes)).unwrap(), &v);

        let mut w = TokenWriter::new(Vec::new());
        for &(_, t) in &chosen {
            w.write(t).unwrap();
        }
        prop_assert_eq!(w.finish().unwrap(), smallest);
    }

    /// On any input the reader never panics, and the tokens of the first
    /// object are read without error exactly when `decode_prefix` accepts
    /// it, with the same error and length.
    #[test]
    fn reader_agrees_with_the_decoder(bytes in proptest::collection::vec(any::<u8>(), 0..64), lenient in any::<bool>()) {
        let opts = if lenient {
            DecodeOptions::new().allow_invalid_utf8(true).timestamps(false).max_depth(4)
        } else {
            DecodeOptions::new()
        };
        let mut r = TokenReader::with_options(&bytes, &opts);
        let first = loop {
            match r.next_token() {
                Ok(Some(_)) if r.depth() == 0 => break Ok(r.position()),
                Ok(Some(_)) => {}
                Ok(None) => break Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0)),
                Err(e) => break Err(e),
            }
        };
        prop_assert_eq!(first, opts.decode_prefix(&bytes).map(|(_, n)| n));
        // And the rest of the stream reads without panicking.
        for t in r.by_ref() {
            let _ = t;
        }
    }

    #[test]
    fn writer_never_panics(f in 0usize..36, t in 0u8..10, n in any::<i64>(), data in proptest::collection::vec(any::<u8>(), 0..40)) {
        let token = match t {
            0 => Token::Nil,
            1 => Token::Bool(n & 1 == 0),
            2 => int(i128::from(n)),
            3 => int(i128::from(n as u64)),
            4 => Token::Float32(n as f32),
            5 => Token::Float64(n as f64),
            6 => Token::Str(&data),
            7 => Token::Bin(&data),
            8 => Token::Array(n as u32),
            _ => Token::Ext { type_id: n as i8, data: &data },
        };
        let mut w = TokenWriter::with_options(Vec::new(), &EncodeOptions::new().allow_invalid_utf8(true).timestamps(false));
        let format = ALL_FORMATS[f];
        prop_assert_eq!(w.write_as(format, token).is_ok(), allowed(format, &token));
    }
}

proptest! {
    /// Encodings of real values, cut short or with one byte changed: the
    /// reader still agrees with `decode_prefix`.
    #[test]
    fn reader_agrees_on_damaged_encodings(v in value(), cut in any::<prop::sample::Index>(), flip in any::<(prop::sample::Index, u8)>()) {
        let mut bytes = encode(&v).unwrap();
        let i = flip.0.index(bytes.len());
        bytes[i] ^= flip.1;
        bytes.truncate(cut.index(bytes.len() + 1));
        let mut r = TokenReader::new(&bytes);
        let first = loop {
            match r.next_token() {
                Ok(Some(_)) if r.depth() == 0 => break Ok(r.position()),
                Ok(Some(_)) => {}
                Ok(None) => break Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0)),
                Err(e) => break Err(e),
            }
        };
        prop_assert_eq!(first, DecodeOptions::new().decode_prefix(&bytes).map(|(_, n)| n));
    }
}

/// Nesting to the depth limit reads and writes on a 512 KiB stack (both
/// are iterative).
#[test]
fn deep_nesting_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let depth = utilify_msgpack::DEFAULT_MAX_DEPTH;
            let mut w = TokenWriter::new(Vec::new());
            for _ in 0..depth {
                w.write_as(Format::Array32, Token::Array(1)).unwrap();
            }
            w.write(Token::Nil).unwrap();
            let bytes = w.finish().unwrap();
            let tokens = read_all(&bytes);
            assert_eq!(tokens.len(), depth + 1);
            let mut over = bytes.clone();
            over.insert(0, 0x91);
            let e = TokenReader::new(&over)
                .collect::<Result<Vec<_>, _>>()
                .unwrap_err();
            assert_eq!(
                e.kind(),
                DecodeErrorKind::DepthLimitExceeded { limit: depth }
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
