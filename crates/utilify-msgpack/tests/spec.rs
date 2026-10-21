//! Vectors from the MessagePack specification
//! (<https://github.com/msgpack/msgpack/blob/master/spec.md>, last modified
//! 2017-08-09), cited by section.
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_msgpack::{
    DecodeError, DecodeErrorKind, DecodeOptions, EncodeOptions, Extension, FloatFormat, Integer,
    Map, Str, Timestamp, Value, decode, encode,
};

fn rt(v: Value, bytes: &[u8]) {
    assert_eq!(encode(&v).unwrap(), bytes, "encode {v:?}");
    assert_eq!(decode(bytes).unwrap(), v, "decode {bytes:02x?}");
}

fn dec(bytes: &[u8]) -> Value {
    decode(bytes).unwrap()
}

// --------------------------------------------------------------- Formats

/// "Formats / Overview": every first byte maps to its format; 0xc1 is
/// "(never used)".
#[test]
fn overview_every_first_byte() {
    for b in 0u8..=255 {
        let r = decode(&[b]);
        match b {
            0x00..=0x7f => assert_eq!(r.unwrap(), Value::from(b)),
            0x80 => assert_eq!(r.unwrap(), Value::Map(Map::new())),
            0x90 => assert_eq!(r.unwrap(), Value::from(Vec::<Value>::new())),
            0xa0 => assert_eq!(r.unwrap(), Value::from("")),
            0xc0 => assert_eq!(r.unwrap(), Value::Nil),
            0xc1 => assert_eq!(r, Err(DecodeError::new(DecodeErrorKind::ReservedMarker, 0))),
            0xc2 => assert_eq!(r.unwrap(), Value::Bool(false)),
            0xc3 => assert_eq!(r.unwrap(), Value::Bool(true)),
            0xe0..=0xff => assert_eq!(r.unwrap(), Value::from(b as i8)),
            // Everything else needs more bytes.
            _ => assert_eq!(
                r,
                Err(DecodeError::new(
                    DecodeErrorKind::UnexpectedEnd,
                    usize::from(b < 0xa0)
                )),
                "{b:#x}"
            ),
        }
    }
}

/// "nil format", "bool format family".
#[test]
fn nil_and_bool() {
    rt(Value::Nil, &[0xc0]);
    rt(Value::Bool(false), &[0xc2]);
    rt(Value::Bool(true), &[0xc3]);
}

/// "int format family": each format at its boundaries, and the smallest
/// form chosen ("Serialization: ... SHOULD use the format which represents
/// the data in the smallest number of bytes").
#[test]
fn int_family() {
    rt(Value::from(0), &[0x00]);
    rt(Value::from(127), &[0x7f]);
    rt(Value::from(128), &[0xcc, 0x80]);
    rt(Value::from(255), &[0xcc, 0xff]);
    rt(Value::from(256), &[0xcd, 0x01, 0x00]);
    rt(Value::from(65535), &[0xcd, 0xff, 0xff]);
    rt(Value::from(65536), &[0xce, 0, 1, 0, 0]);
    rt(Value::from(u32::MAX), &[0xce, 0xff, 0xff, 0xff, 0xff]);
    rt(Value::from(1u64 << 32), &[0xcf, 0, 0, 0, 1, 0, 0, 0, 0]);
    rt(
        Value::from(u64::MAX),
        &[0xcf, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
    );
    rt(Value::from(-1), &[0xff]);
    rt(Value::from(-32), &[0xe0]);
    rt(Value::from(-33), &[0xd0, 0xdf]);
    rt(Value::from(-128), &[0xd0, 0x80]);
    rt(Value::from(-129), &[0xd1, 0xff, 0x7f]);
    rt(Value::from(-32768), &[0xd1, 0x80, 0x00]);
    rt(Value::from(-32769), &[0xd2, 0xff, 0xff, 0x7f, 0xff]);
    rt(Value::from(i32::MIN), &[0xd2, 0x80, 0, 0, 0]);
    rt(
        Value::from(i64::from(i32::MIN) - 1),
        &[0xd3, 0xff, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff],
    );
    rt(Value::from(i64::MIN), &[0xd3, 0x80, 0, 0, 0, 0, 0, 0, 0]);
    // Non-minimal forms decode to the same Integer.
    for bytes in [
        &[0xcc, 5][..],
        &[0xcd, 0, 5],
        &[0xce, 0, 0, 0, 5],
        &[0xcf, 0, 0, 0, 0, 0, 0, 0, 5],
        &[0xd0, 5],
        &[0xd1, 0, 5],
        &[0xd2, 0, 0, 0, 5],
        &[0xd3, 0, 0, 0, 0, 0, 0, 0, 5],
    ] {
        assert_eq!(dec(bytes), Value::from(5), "{bytes:02x?}");
    }
    // "Limitation": -(2^63) up to 2^64-1.
    assert_eq!(Integer::MIN.as_i128(), -(1 << 63));
    assert_eq!(Integer::MAX.as_i128(), (1 << 64) - 1);
}

/// "float format family": float 32 widens exactly; the encoder uses float 32
/// when nothing is lost.
#[test]
fn float_family() {
    rt(Value::Float(1.5), &[0xca, 0x3f, 0xc0, 0, 0]);
    rt(
        Value::Float(0.1),
        &[0xcb, 0x3f, 0xb9, 0x99, 0x99, 0x99, 0x99, 0x99, 0x9a],
    );
    rt(Value::Float(-0.0), &[0xca, 0x80, 0, 0, 0]);
    rt(Value::Float(f64::INFINITY), &[0xca, 0x7f, 0x80, 0, 0]);
    rt(Value::Float(f64::NEG_INFINITY), &[0xca, 0xff, 0x80, 0, 0]);
    // Type system: Float includes NaN.
    let v = dec(&[0xca, 0x7f, 0xc0, 0, 0]);
    assert!(v.as_f64().unwrap().is_nan());
    assert_eq!(encode(&v).unwrap(), [0xca, 0x7f, 0xc0, 0, 0]);
    // A double NaN payload that float 32 cannot hold stays float 64.
    let nan = Value::Float(f64::from_bits(0x7ff8_0000_0000_0001));
    assert_eq!(encode(&nan).unwrap()[0], 0xcb);
    assert_eq!(decode(&encode(&nan).unwrap()).unwrap(), nan);
    let wide = EncodeOptions::new().float_format(FloatFormat::Float64);
    assert_eq!(
        wide.encode(&Value::Float(1.5)).unwrap(),
        [0xcb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0]
    );
    // Subnormal float 32.
    assert_eq!(
        dec(&[0xca, 0, 0, 0, 1]),
        Value::Float(f64::from(f32::from_bits(1)))
    );
}

/// "str format family": fixstr up to 31 bytes, then str 8 / 16 / 32.
#[test]
fn str_family() {
    rt(Value::from(""), &[0xa0]);
    let s31 = "a".repeat(31);
    let mut b = vec![0xbf];
    b.extend_from_slice(s31.as_bytes());
    rt(Value::from(s31.as_str()), &b);
    for (n, header) in [
        (32usize, vec![0xd9, 32]),
        (255, vec![0xd9, 255]),
        (256, vec![0xda, 1, 0]),
        (65535, vec![0xda, 0xff, 0xff]),
        (65536, vec![0xdb, 0, 1, 0, 0]),
    ] {
        let s = "x".repeat(n);
        let mut b = header;
        b.extend_from_slice(s.as_bytes());
        rt(Value::from(s.as_str()), &b);
    }
    // Multi-byte UTF-8 counts bytes, not characters.
    rt(Value::from("é"), &[0xa2, 0xc3, 0xa9]);
    // str 8 with N = 0 etc.
    assert_eq!(dec(&[0xd9, 0]), Value::from(""));
    assert_eq!(dec(&[0xdb, 0, 0, 0, 1, b'a']), Value::from("a"));
}

/// "Limitation": strings may hold invalid UTF-8; deserializers should give
/// access to the original bytes.
#[test]
fn str_invalid_utf8() {
    assert_eq!(
        decode(&[0xa3, b'a', 0xff, b'b']),
        Err(DecodeError::new(DecodeErrorKind::InvalidUtf8, 2))
    );
    assert_eq!(
        decode(&[0x92, 0xc0, 0xa2, 0xed, 0xa0]),
        Err(DecodeError::new(DecodeErrorKind::InvalidUtf8, 3))
    );
    let lenient = DecodeOptions::new().allow_invalid_utf8(true);
    let v = lenient.decode(&[0xa3, b'a', 0xff, b'b']).unwrap();
    let Value::String(s) = &v else { panic!() };
    assert_eq!(s.as_bytes(), b"a\xffb");
    assert_eq!(s.to_string_lossy(), "a\u{fffd}b");
    // The default encoder refuses what the default decoder refuses;
    // `allow_invalid_utf8` re-encodes the bytes as they are.
    assert_eq!(
        encode(&v).unwrap_err().kind(),
        utilify_msgpack::EncodeErrorKind::InvalidUtf8
    );
    let raw = EncodeOptions::new().allow_invalid_utf8(true);
    assert_eq!(raw.encode(&v).unwrap(), [0xa3, b'a', 0xff, b'b']);
    assert_eq!(
        raw.encode(&Value::String(Str::from_bytes(vec![0xc0])))
            .unwrap(),
        [0xa1, 0xc0]
    );
    // `encode_into` leaves the buffer as it was on error.
    let mut out = vec![1, 2, 3];
    let bad = Value::from(vec![Value::from(1), v.clone()]);
    assert!(utilify_msgpack::encode_into(&mut out, &bad).is_err());
    assert_eq!(out, [1, 2, 3]);
}

/// "bin format family": bin 8 / 16 / 32 (no fix form).
#[test]
fn bin_family() {
    rt(Value::Binary(vec![]), &[0xc4, 0]);
    rt(Value::Binary(vec![1, 2]), &[0xc4, 2, 1, 2]);
    let b255 = vec![7u8; 255];
    let mut e = vec![0xc4, 255];
    e.extend_from_slice(&b255);
    rt(Value::Binary(b255), &e);
    let b256 = vec![7u8; 256];
    let mut e = vec![0xc5, 1, 0];
    e.extend_from_slice(&b256);
    rt(Value::Binary(b256), &e);
    let b = vec![9u8; 65536];
    let mut e = vec![0xc6, 0, 1, 0, 0];
    e.extend_from_slice(&b);
    rt(Value::Binary(b), &e);
}

/// "array format family": fixarray up to 15, array 16, array 32.
#[test]
fn array_family() {
    rt(Value::from(Vec::<Value>::new()), &[0x90]);
    let a15: Vec<Value> = (0..15).map(Value::from).collect();
    let mut e = vec![0x9f];
    e.extend(0..15u8);
    rt(Value::from(a15), &e);
    let a16: Vec<Value> = (0..16).map(Value::from).collect();
    let mut e = vec![0xdc, 0, 16];
    e.extend(0..16u8);
    rt(Value::from(a16), &e);
    let big: Vec<Value> = (0..65536).map(|_| Value::Nil).collect();
    let mut e = vec![0xdd, 0, 1, 0, 0];
    e.extend(std::iter::repeat_n(0xc0, 65536));
    rt(Value::from(big), &e);
    assert_eq!(dec(&[0xdc, 0, 1, 1]), Value::from(vec![Value::from(1)]));
    assert_eq!(
        dec(&[0xdd, 0, 0, 0, 1, 1]),
        Value::from(vec![Value::from(1)])
    );
}

/// "map format family": fixmap up to 15, map 16, map 32; any key type, wire
/// order and duplicates kept.
#[test]
fn map_family() {
    let mut m = Map::new();
    m.push(Value::from("a"), Value::from(1));
    rt(Value::Map(m.clone()), &[0x81, 0xa1, b'a', 0x01]);
    assert_eq!(dec(&[0xde, 0, 1, 0xa1, b'a', 0x01]), Value::Map(m.clone()));
    assert_eq!(dec(&[0xdf, 0, 0, 0, 1, 0xa1, b'a', 0x01]), Value::Map(m));
    let mut m = Map::new();
    for i in 0..16 {
        m.push(Value::from(i), Value::Nil);
    }
    let mut e = vec![0xde, 0, 16];
    for i in 0..16u8 {
        e.extend([i, 0xc0]);
    }
    rt(Value::Map(m), &e);
    // Non-string keys, duplicates, order.
    let v = dec(&[0x83, 0xc0, 0x01, 0x91, 0x02, 0x03, 0xc0, 0x04]);
    let m = v.as_map().unwrap();
    assert_eq!(m.len(), 3);
    assert_eq!(m[0], (Value::Nil, Value::from(1)));
    assert_eq!(m[1], (Value::from(vec![Value::from(2)]), Value::from(3)));
    assert_eq!(m[2], (Value::Nil, Value::from(4)));
    assert_eq!(m.get(&Value::Nil), Some(&Value::from(1)));
}

/// "ext format family": fixext 1/2/4/8/16, ext 8/16/32.
#[test]
fn ext_family() {
    let ext = |t: i8, n: usize| {
        Value::Extension(Extension {
            type_id: t,
            data: (0..n).map(|i| i as u8).collect(),
        })
    };
    for (n, marker) in [
        (1usize, 0xd4u8),
        (2, 0xd5),
        (4, 0xd6),
        (8, 0xd7),
        (16, 0xd8),
    ] {
        let mut e = vec![marker, 5];
        e.extend((0..n).map(|i| i as u8));
        rt(ext(5, n), &e);
    }
    rt(ext(-128, 0), &[0xc7, 0, 0x80]);
    rt(ext(127, 3), &[0xc7, 3, 0x7f, 0, 1, 2]);
    let mut e = vec![0xc7, 255, 1];
    e.extend((0..255).map(|i| i as u8));
    rt(ext(1, 255), &e);
    let mut e = vec![0xc8, 1, 0, 1];
    e.extend((0..256).map(|i| i as u8));
    rt(ext(1, 256), &e);
    let mut e = vec![0xc9, 0, 1, 0, 0, 1];
    e.extend((0..65536).map(|i| i as u8));
    rt(ext(1, 65536), &e);
    // Same payload via a longer format.
    assert_eq!(dec(&[0xc8, 0, 1, 5, 0]), ext(5, 1));
    // "type < 0 is reserved": still decodes as an extension.
    assert_eq!(dec(&[0xd4, 0xfe, 0]), ext(-2, 1));
}

/// "Timestamp extension type": the three formats, the serialization pseudo
/// code (smallest form), deserialization, and the nanoseconds limit.
#[test]
fn timestamp_formats() {
    let ts = |s: i64, n: u32| Value::Timestamp(Timestamp::new(s, n).unwrap());
    // timestamp 32
    rt(ts(0, 0), &[0xd6, 0xff, 0, 0, 0, 0]);
    rt(
        ts(u32::MAX.into(), 0),
        &[0xd6, 0xff, 0xff, 0xff, 0xff, 0xff],
    );
    // timestamp 64: seconds in 34 bits, nanoseconds in 30.
    rt(ts(1 << 32, 0), &[0xd7, 0xff, 0, 0, 0, 1, 0, 0, 0, 0]);
    rt(ts(0, 1), &[0xd7, 0xff, 0, 0, 0, 4, 0, 0, 0, 0]);
    rt(
        ts((1 << 34) - 1, 999_999_999),
        &[0xd7, 0xff, 0xee, 0x6b, 0x27, 0xff, 0xff, 0xff, 0xff, 0xff],
    );
    // timestamp 96
    rt(
        ts(1 << 34, 0),
        &[0xc7, 12, 0xff, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0],
    );
    rt(
        ts(-1, 0),
        &[
            0xc7, 12, 0xff, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ],
    );
    rt(
        ts(i64::MIN, 999_999_999),
        &[
            0xc7, 12, 0xff, 0x3b, 0x9a, 0xc9, 0xff, 0x80, 0, 0, 0, 0, 0, 0, 0,
        ],
    );
    rt(
        ts(i64::MAX, 0),
        &[
            0xc7, 12, 0xff, 0, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ],
    );
    // Ranges stated in the spec.
    assert_eq!(
        Timestamp::from_seconds(u32::MAX.into())
            .to_rfc3339()
            .unwrap(),
        "2106-02-07T06:28:15Z"
    );
    assert_eq!(
        Timestamp::new((1 << 34) - 1, 0)
            .unwrap()
            .to_rfc3339()
            .unwrap(),
        "2514-05-30T01:53:03Z"
    );
    // Type -1 is a timestamp in any ext format of length 4, 8 or 12.
    assert_eq!(dec(&[0xc7, 4, 0xff, 0, 0, 0, 1]), ts(1, 0));
    assert_eq!(dec(&[0xc8, 0, 8, 0xff, 0, 0, 0, 4, 0, 0, 0, 0]), ts(0, 1));
    // "deserialization pseudo code ... default: error".
    for (bytes, length) in [
        (&[0xd4, 0xff, 0][..], 1),
        (&[0xd5, 0xff, 0, 0], 2),
        (&[0xc7, 0, 0xff], 0),
        (&[0xc7, 5, 0xff, 0, 0, 0, 0, 0], 5),
    ] {
        assert_eq!(
            decode(bytes),
            Err(DecodeError::new(
                DecodeErrorKind::InvalidTimestampLength { length },
                0
            )),
            "{bytes:02x?}"
        );
    }
    // "nanoseconds must not be larger than 999999999".
    assert_eq!(
        decode(&[0xd7, 0xff, 0xee, 0x6b, 0x28, 0x00, 0, 0, 0, 0]),
        Err(DecodeError::new(
            DecodeErrorKind::TimestampNanosecondsOutOfRange {
                nanoseconds: 1_000_000_000
            },
            0
        ))
    );
    assert_eq!(
        decode(&[
            0x91, 0xc7, 12, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0
        ]),
        Err(DecodeError::new(
            DecodeErrorKind::TimestampNanosecondsOutOfRange {
                nanoseconds: u32::MAX
            },
            1
        ))
    );
    assert!(Timestamp::new(0, 1_000_000_000).is_none());
    // Timestamps can be left as plain extensions.
    let raw = DecodeOptions::new().timestamps(false);
    assert_eq!(
        raw.decode(&[0xd4, 0xff, 7]).unwrap(),
        Value::Extension(Extension {
            type_id: -1,
            data: vec![7]
        })
    );
    assert_eq!(
        raw.decode(&[0xd6, 0xff, 0, 0, 0, 1]).unwrap(),
        Value::Extension(Extension {
            type_id: -1,
            data: vec![0, 0, 0, 1]
        })
    );
}

// ------------------------------------------------------ strict decoding

#[test]
fn truncation_reports_the_object() {
    let full = encode(&Value::from(vec![
        Value::from("hello"),
        Value::Binary(vec![1, 2, 3]),
        Value::Float(0.1),
        Value::from(u64::MAX),
        Value::Extension(Extension {
            type_id: 3,
            data: vec![1, 2, 3],
        }),
        Value::Timestamp(Timestamp::new(1 << 40, 5).unwrap()),
    ]))
    .unwrap();
    for cut in 0..full.len() {
        let e = decode(&full[..cut]).unwrap_err();
        assert_eq!(e.kind(), DecodeErrorKind::UnexpectedEnd, "cut {cut}");
        let offset = e.offset().unwrap();
        assert!(offset <= cut, "cut {cut}: offset {offset}");
    }
    assert_eq!(
        decode(&[0x92, 0x01]),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 2))
    );
    assert_eq!(
        decode(&[0xa5, b'a']),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0))
    );
    assert_eq!(
        decode(&[0x91, 0xcd, 0x01]),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 1))
    );
    // Lengths larger than the input never allocate their claim.
    assert_eq!(
        decode(&[0xdd, 0xff, 0xff, 0xff, 0xff]),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 5))
    );
    assert_eq!(
        decode(&[0xdf, 0xff, 0xff, 0xff, 0xff, 0xc0]),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 6))
    );
    assert_eq!(
        decode(&[0xc6, 0xff, 0xff, 0xff, 0xff]),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0))
    );
}

#[test]
fn reserved_and_trailing() {
    assert_eq!(
        decode(&[0x93, 0x01, 0xc1, 0x02]),
        Err(DecodeError::new(DecodeErrorKind::ReservedMarker, 2))
    );
    assert_eq!(
        decode(&[0x81, 0xc1, 0x00]),
        Err(DecodeError::new(DecodeErrorKind::ReservedMarker, 1))
    );
    assert_eq!(
        decode(&[0x01, 0x02]),
        Err(DecodeError::new(DecodeErrorKind::TrailingBytes, 1))
    );
    assert_eq!(
        decode(&[]),
        Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0))
    );
    let (v, n) = DecodeOptions::new().decode_prefix(&[0x01, 0x02]).unwrap();
    assert_eq!((v, n), (Value::from(1), 1));
}

#[test]
fn depth_limit() {
    let opts = DecodeOptions::new().max_depth(3);
    assert!(opts.decode(&[0x91, 0x91, 0x90]).is_ok());
    assert_eq!(
        opts.decode(&[0x91, 0x91, 0x91, 0x90]),
        Err(DecodeError::new(
            DecodeErrorKind::DepthLimitExceeded { limit: 3 },
            3
        ))
    );
    assert_eq!(
        opts.decode(&[0x81, 0x01, 0x81, 0x01, 0x81, 0x01, 0x80]),
        Err(DecodeError::new(
            DecodeErrorKind::DepthLimitExceeded { limit: 3 },
            6
        ))
    );
    // Keys count too.
    assert_eq!(
        opts.decode(&[0x81, 0x81, 0x91, 0x90, 0xc0, 0xc0]),
        Err(DecodeError::new(
            DecodeErrorKind::DepthLimitExceeded { limit: 3 },
            3
        ))
    );
    assert!(DecodeOptions::new().max_depth(0).decode(&[0x01]).is_ok());
    assert!(DecodeOptions::new().max_depth(0).decode(&[0x90]).is_err());
}

#[test]
fn error_messages() {
    let e = decode(&[0x92, 0xc1]).unwrap_err();
    assert_eq!(e.to_string(), "reserved byte 0xc1 at byte 1");
    assert_eq!(e.offset(), Some(1));
    assert_eq!(
        decode(&[0x92]).unwrap_err().to_string(),
        "unexpected end of input in the object at byte 1"
    );
}

/// Spec "Type system / Extension types" table, "Timestamp | -1", and an
/// application type (0..=127) left opaque.
#[test]
fn application_extension_is_opaque() {
    let v = dec(&[0xd5, 0x00, 0xab, 0xcd]);
    assert_eq!(
        v.as_extension().unwrap(),
        &Extension {
            type_id: 0,
            data: vec![0xab, 0xcd]
        }
    );
    assert_eq!(v.type_name(), "extension");
}
