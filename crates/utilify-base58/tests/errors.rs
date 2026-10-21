//! Error types: traits, conversions and messages.
#![cfg(feature = "std")]

use utilify_base58::{
    Alphabet, AlphabetError, DecodeError, DecodeErrorKind, EncodeError, IoError, Limits,
};

fn assert_traits<T: std::error::Error + Send + Sync + 'static>() {}
fn assert_value<T: Clone + PartialEq + Eq + std::hash::Hash + std::fmt::Debug>() {}

#[test]
fn error_traits() {
    assert_traits::<DecodeError>();
    assert_traits::<EncodeError>();
    assert_traits::<AlphabetError>();
    assert_traits::<IoError>();
    assert_value::<DecodeError>();
    assert_value::<EncodeError>();
    assert_value::<AlphabetError>();
    assert_value::<DecodeErrorKind>();
    assert_value::<Limits>();
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Alphabet>();
    send_sync::<utilify_base58::Base58Display<'static>>();
}

#[test]
fn decode_error_into_io_error() {
    let e = utilify_base58::decode("0").expect_err("invalid");
    let io: std::io::Error = e.clone().into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    let inner = io
        .into_inner()
        .expect("wrapped")
        .downcast::<DecodeError>()
        .expect("DecodeError");
    assert_eq!(*inner, e);
}

#[test]
fn result_alias() {
    fn parse(s: &str) -> utilify_base58::Result<Vec<u8>> {
        utilify_base58::decode(s)
    }
    assert!(parse("2").is_ok());
}

#[test]
fn messages() {
    let e = utilify_base58::decode("ab0").expect_err("invalid");
    assert_eq!(
        e.to_string(),
        "character '0' at position 2 is not in the alphabet"
    );
    let e = utilify_base58::decode(b"ab\xff").expect_err("utf8");
    assert_eq!(e.to_string(), "invalid UTF-8 at byte 2");
    let e = Alphabet::new("ab").expect_err("short");
    assert_eq!(e.to_string(), "alphabet must have 58 symbols, found 2");
    let mut bitcoin = Alphabet::BITCOIN.to_string();
    bitcoin.replace_range(1..2, "1");
    let e = Alphabet::new(&bitcoin).expect_err("dup");
    assert_eq!(
        e.to_string(),
        "alphabet symbol '1' appears at positions 0 and 1"
    );
    let mut buf = [0u8; 0];
    let e = utilify_base58::decode_to_slice("2", &mut buf).expect_err("small");
    assert_eq!(e.to_string(), "output buffer is too small");
}
