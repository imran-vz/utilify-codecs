//! One-shot conversion: look a page up by number or name, decode, encode,
//! and choose what happens to unmappable input.
//!
//! `cargo run --example convert`

use utilify_codepages::{CodePage, OnError, Options};

fn main() -> Result<(), utilify_codepages::Error> {
    // By number: Microsoft's OEM United States page.
    let cp437 = CodePage::new(437).ok_or(utilify_codepages::Error::UnknownCodePage(437))?;
    let text = cp437.decode(&[0xC9, 0xCD, 0xBB, b' ', 0x9B], &Options::STRICT)?;
    println!("{cp437}: {text}");

    // By name (Windows and IANA names, ASCII case-insensitive).
    let latin1: CodePage = "ISO-8859-1".parse()?;
    let bytes = latin1.encode("naïve", &Options::STRICT)?;
    println!("{latin1}: {bytes:02X?}");

    // Unencodable characters: an error, '?', a chosen character, or a
    // numeric character reference.
    for on_error in [OnError::Fail, OnError::Replace, OnError::CharRef] {
        let r = latin1.encode("price: 5€", &Options::new().with_on_error(on_error));
        println!("{on_error:?}: {r:?}");
    }
    Ok(())
}
