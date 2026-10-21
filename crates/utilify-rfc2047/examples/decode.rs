//! Decodes the header section of a message: each field body with the
//! context its field name calls for (RFC 2047 §5, RFC 5322 §3.6).
//!
//! Run with `cargo run --example decode`.

use utilify_rfc2047::{Context, DecodeOptions, decode_with};

const HEADER: &str = "From: =?ISO-8859-1?Q?Keld_J=F8rn_Simonsen?= <keld@dkuug.dk>\r\n\
To: =?UTF-8?B?SsO2cmc=?= <j@example.org>, \"=?UTF-8?Q?not_decoded?=\" <q@example.org>\r\n\
Subject: =?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?=\r\n \
=?ISO-8859-2?B?dSB1bmRlcnN0YW5kIHRoZSBleGFtcGxlLg==?=\r\n\
Content-Type: text/plain; charset=utf-8 (=?UTF-8?Q?Gr=C3=BC=C3=9Fe?=)\r\n\
Received: from =?UTF-8?Q?never?= decoded\r\n";

/// Splits a header section into (name, folded body) pairs.
fn fields(header: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = header.as_bytes();
    for (i, w) in bytes.windows(3).enumerate() {
        // A CRLF not followed by white space ends a field.
        if &w[..2] == b"\r\n" && !matches!(w[2], b' ' | b'\t') {
            out.push(&header[start..i]);
            start = i + 2;
        }
    }
    out.push(header[start..].trim_end_matches("\r\n"));
    out.into_iter()
        .filter_map(|field| field.split_once(':'))
        .map(|(name, body)| (name, body.strip_prefix(' ').unwrap_or(body)))
        .collect()
}

fn main() -> Result<(), utilify_rfc2047::Error> {
    for (name, body) in fields(HEADER) {
        let context = Context::for_field(name);
        let options = DecodeOptions::STRICT.with_context(context);
        println!("{name} ({context:?}): {}", decode_with(body, &options)?);
    }
    // Real-world mail is often broken: lenient decoding keeps going.
    let broken = "=?UTF-8?Q?caf=C3?= =?UTF-8?Q?=A9?= =?x-unknown?Q?kept?=";
    println!("lenient: {}", decode_with(broken, &DecodeOptions::LENIENT)?);
    Ok(())
}
