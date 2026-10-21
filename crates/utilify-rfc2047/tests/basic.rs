//! The API without `utilify-codepages` (`--no-default-features --features
//! alloc`): the built-in US-ASCII, ISO-8859-1 and UTF-8 charsets.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, missing_docs)]

use utilify_rfc2047::{
    BasicCharset, BasicCharsets, Context, DecodeOptions, Decoder, EncodeMode, EncodeOptions,
    Encoder, Encoding, ErrorKind, decode, decode_with, encode, tokens,
};

#[test]
fn decodes_with_basic_charsets() {
    assert_eq!(
        decode("=?ISO-8859-1?Q?Andr=E9?= Pirard").unwrap(),
        "André Pirard"
    );
    assert_eq!(decode("=?utf-8?B?w6k=?= =?us-ascii?Q?a?=").unwrap(), "éa");
    let d = Decoder::new(BasicCharsets, DecodeOptions::STRICT);
    assert_eq!(
        d.decode("=?KOI8-R?Q?a?=").unwrap_err().kind(),
        ErrorKind::UnknownCharset
    );
    let opts = DecodeOptions::LENIENT.with_context(Context::AddressList);
    assert_eq!(
        Decoder::new(BasicCharsets, opts)
            .decode("=?KOI8-R?Q?a?= <a@b>")
            .unwrap(),
        "=?KOI8-R?Q?a?= <a@b>"
    );
    assert_eq!(
        decode_with("=?UTF-8?Q?a?= <a@b>", &opts).unwrap(),
        "a <a@b>"
    );
    assert_eq!(tokens("a =?UTF-8?Q?b?=", &DecodeOptions::STRICT).count(), 2);
}

#[test]
fn encodes_with_basic_charsets() {
    assert_eq!(encode("Grüße"), "=?UTF-8?Q?Gr=C3=BC=C3=9Fe?=");
    let latin1 = Encoder::new(BasicCharset::Iso8859_1).with_options(
        EncodeOptions::new()
            .with_encoding(Encoding::B)
            .with_mode(EncodeMode::Always),
    );
    assert_eq!(
        latin1.encode("If you can read this yo").unwrap(),
        "=?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?="
    );
    let e = Encoder::new(BasicCharset::UsAscii).encode("é").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unencodable { character: 'é' });
}
