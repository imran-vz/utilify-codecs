//! Writes header fields with encoded-words: an unstructured Subject folded
//! for its field name, and a From display name encoded as a phrase.
//!
//! Run with `cargo run --example encode_field`.

use utilify_rfc2047::{BasicCharset, Charset, EncodeOptions, Encoder, Encoding, Placement, decode};

fn main() -> Result<(), utilify_rfc2047::Error> {
    // Unstructured text: only the words that need it are encoded, and
    // every line stays within 76 characters (RFC 2047 §2).
    let utf8 = Encoder::new(BasicCharset::Utf8);
    let subject = utf8.encode_field(
        "Subject",
        "Grüße aus Köln: das Protokoll der Sitzung vom 3. März, mit allen Anhängen",
    )?;
    println!("{subject}");

    // A display name is a phrase (RFC 2047 §5 (3)): only atoms may stay
    // literal, so "Jørn," is encoded.
    let phrase = Encoder::new(Charset::ISO_8859_1)
        .with_options(EncodeOptions::new().with_placement(Placement::Phrase));
    let name = phrase.encode("Simonsen, Keld Jørn")?;
    println!("From: {name} <keld@dkuug.dk>");

    // Japanese in ISO-2022-JP, base64, as many Japanese mailers send it.
    let jis = Charset::from_name("ISO-2022-JP").expect("a registered charset");
    let japanese = Encoder::new(jis)
        .with_options(EncodeOptions::new().with_encoding(Encoding::B))
        .encode_field("Subject", "会議の議事録")?;
    println!("{japanese}");

    // Everything decodes back.
    let body = subject.trim_start_matches("Subject: ");
    println!("decoded: {}", decode(body)?);
    Ok(())
}
