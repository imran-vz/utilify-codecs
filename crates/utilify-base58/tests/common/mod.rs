//! Helpers that run every entry point and check that they agree.
#![allow(dead_code)]

use utilify_base58::{Alphabet, DecodeError, DecodeErrorKind, Limits};

/// Encodes through every API and asserts they agree.
pub fn encode_all(a: &Alphabet, bytes: &[u8]) -> String {
    let text = a.encode(bytes);

    let mut s = String::from("prefix");
    assert_eq!(a.encode_into(bytes, &mut s), text.len());
    assert_eq!(&s[6..], text);

    let mut buf = vec![0u8; a.max_encoded_len(bytes.len())];
    let n = a
        .encode_to_slice(bytes, &mut buf)
        .expect("max_encoded_len fits");
    assert_eq!(&buf[..n], text.as_bytes());
    // Exactly the needed size works; one byte less does not.
    let mut exact = vec![0u8; text.len()];
    assert_eq!(a.encode_to_slice(bytes, &mut exact), Ok(text.len()));
    assert_eq!(exact, text.as_bytes());
    if !text.is_empty() {
        let mut short = vec![0u8; text.len() - 1];
        assert!(a.encode_to_slice(bytes, &mut short).is_err());
    }

    assert_eq!(a.display(bytes).to_string(), text);
    let mut f = String::new();
    a.encode_to_fmt(bytes, &mut f).expect("fmt");
    assert_eq!(f, text);

    let mut w = Vec::new();
    assert_eq!(
        a.encode_to_writer(bytes, &mut w).expect("write"),
        text.len()
    );
    assert_eq!(w, text.as_bytes());
    assert_eq!(
        a.encode_from_reader(bytes, Limits::DEFAULT).expect("read"),
        text
    );
    text
}

/// Decodes through every API and asserts they agree.
pub fn decode_all(a: &Alphabet, input: &[u8]) -> Result<Vec<u8>, DecodeError> {
    let result = a.decode(input);

    let mut v = vec![7u8];
    let r = a.decode_into(input, &mut v);
    match &result {
        Ok(bytes) => {
            assert_eq!(r, Ok(bytes.len()));
            assert_eq!(&v[1..], &bytes[..]);
        }
        Err(e) => {
            assert_eq!(r.as_ref(), Err(e));
            assert_eq!(v, [7], "unchanged on error");
        }
    }

    let mut buf = vec![0u8; a.max_decoded_len(input.len())];
    let r = a.decode_to_slice(input, &mut buf);
    match &result {
        Ok(bytes) => {
            assert_eq!(r, Ok(bytes.len()));
            assert_eq!(&buf[..bytes.len()], &bytes[..]);
            let mut exact = vec![0u8; bytes.len()];
            assert_eq!(a.decode_to_slice(input, &mut exact), Ok(bytes.len()));
            if !bytes.is_empty() {
                let mut short = vec![0u8; bytes.len() - 1];
                assert_eq!(
                    a.decode_to_slice(input, &mut short).map_err(|e| e.kind()),
                    Err(DecodeErrorKind::BufferTooSmall)
                );
            }
        }
        Err(e) => assert_eq!(r.as_ref(), Err(e)),
    }

    let mut w = Vec::new();
    let r = a.decode_to_writer(input, &mut w);
    match &result {
        Ok(bytes) => {
            assert_eq!(r.expect("write"), bytes.len());
            assert_eq!(&w, bytes);
        }
        Err(e) => {
            assert_eq!(r.expect_err("invalid").decode_error(), Some(e));
            assert!(w.is_empty());
        }
    }

    let r = a.decode_from_reader(input, Limits::DEFAULT);
    match &result {
        Ok(bytes) => assert_eq!(&r.expect("read"), bytes),
        Err(e) => assert_eq!(r.expect_err("invalid").decode_error(), Some(e)),
    }
    result
}

/// `(kind, index, byte_offset)` of a decode error.
pub fn parts(e: &DecodeError) -> (DecodeErrorKind, Option<usize>, Option<usize>) {
    (e.kind(), e.index(), e.byte_offset())
}

/// An invalid-character error as `parts` returns it.
pub fn invalid(
    character: char,
    index: usize,
    byte_offset: usize,
) -> (DecodeErrorKind, Option<usize>, Option<usize>) {
    (
        DecodeErrorKind::InvalidCharacter { character },
        Some(index),
        Some(byte_offset),
    )
}

pub fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}
