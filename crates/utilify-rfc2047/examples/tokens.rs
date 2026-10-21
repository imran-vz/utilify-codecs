//! Walks the tokens of a header field body, as a mail library would to
//! show encoded-words, their charsets and languages, or to decode them
//! with its own charset layer.
//!
//! Run with `cargo run --example tokens`.

use utilify_rfc2047::{BasicCharsets, Context, DecodeOptions, Strictness, TokenKind, tokens};

fn main() -> Result<(), utilify_rfc2047::Error> {
    let body = "=?US-ASCII*EN?Q?Keith_?= =?UTF-8?B?TW9vcmU=?= <moore@cs.utk.edu> (=?ISO-8859-1?Q?Andr=E9?=)";
    let options = DecodeOptions::STRICT.with_context(Context::AddressList);
    let mut display = String::new();
    for token in tokens(body, &options) {
        let token = token?;
        match token.kind() {
            TokenKind::Word { word, placement } => {
                println!(
                    "{:>3}: word, charset {}, language {:?}, {:?} encoding, in a {placement:?}",
                    token.offset(),
                    word.charset_name(),
                    word.language(),
                    word.encoding(),
                );
                word.decode_into(&BasicCharsets, Strictness::Strict, placement, &mut display)?;
            }
            // Not displayed between two decoded words (RFC 2047 §6.2).
            TokenKind::Space => println!("{:>3}: space {:?}", token.offset(), token.as_str()),
            _ => {
                println!("{:>3}: text {:?}", token.offset(), token.as_str());
                display.push_str(&utilify_rfc2047::unfold(token.as_str()));
            }
        }
    }
    println!("displayed: {display}");
    Ok(())
}
