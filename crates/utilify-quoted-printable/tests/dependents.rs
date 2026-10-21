//! The items `utilify-rfc2047` uses, used the way it uses them. Keep this
//! compiling and passing while the crate evolves.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "alloc")]

use utilify_quoted_printable::{Strictness as QStrictness, decode_q, encode_q};

fn position(text: &[u8], strict: bool) -> Result<Vec<u8>, usize> {
    let strictness = if strict {
        QStrictness::Strict
    } else {
        QStrictness::Lenient
    };
    decode_q(text, strictness).map_err(|e| match e {
        utilify_quoted_printable::Error::InvalidEscape { position }
        | utilify_quoted_printable::Error::InvalidCharacter { position, .. }
        | utilify_quoted_printable::Error::EqualsAtEnd { position }
        | utilify_quoted_printable::Error::BareLineBreak { position }
        | utilify_quoted_printable::Error::LineTooLong { position, .. } => position,
        _ => 0,
    })
}

#[test]
fn rfc2047_usage() {
    assert_eq!(encode_q(b"Andr\xE9 M").len(), 9);
    let mut out = String::new();
    out.push_str(&encode_q(b"a b"));
    assert_eq!(out, "a_b");
    assert_eq!(position(b"Andr=E9", true), Ok(b"Andr\xE9".to_vec()));
    assert_eq!(position(b"ab=zz", true), Err(2));
    assert_eq!(position(b"ab?", true), Err(2));
    assert_eq!(position(b"ab=zz", false), Ok(b"ab=zz".to_vec()));
}
