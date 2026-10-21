//! Uses [encoding_rs](https://docs.rs/encoding_rs) as the charset backend,
//! through the `CharsetDecoder` and `CharsetEncoder` traits.
//!
//! encoding_rs implements the WHATWG Encoding Standard, whose labels mean
//! what browsers decode, not what the IANA registry registers: there
//! `iso-8859-1` and `us-ascii` are windows-1252, `utf-16` is
//! little-endian, and there is no check that ISO-2022-JP words end in
//! ASCII (RFC 2047 §3). That suits lenient decoding of real-world mail.
//!
//! Run with `cargo run --example encoding_rs`.

use encoding_rs::Encoding;
use utilify_rfc2047::{
    CharsetDecoder, CharsetEncoder, CharsetError, DecodeOptions, Decoder, EncodeOptions, Encoder,
    Strictness,
};

/// Decodes every WHATWG label with encoding_rs.
struct EncodingRs;

impl CharsetDecoder for EncodingRs {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        strictness: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        let encoding = Encoding::for_label(name.as_bytes()).ok_or(CharsetError::UnknownCharset)?;
        if strictness == Strictness::Lenient {
            out.push_str(&encoding.decode_without_bom_handling(octets).0);
            return Ok(());
        }
        let text = encoding
            .decode_without_bom_handling_and_without_replacement(octets)
            .ok_or(CharsetError::Undecodable {
                position: 0,
                length: octets.len(),
            })?;
        out.push_str(&text);
        Ok(())
    }
}

/// Encodes with one encoding_rs encoding (only those that can encode:
/// not UTF-16, not "replacement").
struct EncodeWith(&'static Encoding);

impl CharsetEncoder for EncodeWith {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        let (bytes, _, unmappable) = self.0.encode(text);
        if unmappable {
            // encoding_rs wrote an HTML numeric character reference; find
            // the culprit for the error.
            let (position, character) = text
                .char_indices()
                .find(|(_, c)| self.0.encode(&c.to_string()).2)
                .unwrap_or((0, '\u{FFFD}'));
            return Err(CharsetError::Unencodable {
                position,
                character,
            });
        }
        out.extend_from_slice(&bytes);
        Ok(())
    }

    fn is_stateless(&self) -> bool {
        // ISO-2022-JP has shift states.
        self.0 != encoding_rs::ISO_2022_JP
    }
}

fn main() -> Result<(), utilify_rfc2047::Error> {
    let decoder = Decoder::new(EncodingRs, DecodeOptions::LENIENT);
    println!(
        "{}",
        decoder.decode(
            "=?Shift_JIS?B?g2WDWINn?= =?gb2312?Q?=C4=E3=BA=C3?= =?koi8-r?Q?=F0=D2=C9=D7=C5=D4?="
        )?
    );
    let encoder = Encoder::new(EncodeWith(encoding_rs::SHIFT_JIS))
        .with_options(EncodeOptions::new().with_encoding(utilify_rfc2047::Encoding::B));
    let field = encoder.encode_field("Subject", "テスト メール")?;
    println!("{field}");
    println!("{}", decoder.decode(&field["Subject: ".len()..])?);
    Ok(())
}
