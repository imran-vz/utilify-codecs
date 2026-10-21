//! Streaming: decode a byte stream in a code page to UTF-8 and encode text
//! to another page, in bounded memory.
//!
//! `cargo run --example stream < input.txt` reads Shift_JIS from stdin and
//! writes it to stdout as ISO-2022-JP (with `?` for what does not fit).

use std::io::{self, Read, Write};

use utilify_codepages::{CodePage, DecodeReader, EncodeWriter, Options};

fn main() -> io::Result<()> {
    let from = CodePage::from_name("shift_jis").ok_or(io::ErrorKind::NotFound)?;
    let to = CodePage::from_name("iso-2022-jp").ok_or(io::ErrorKind::NotFound)?;
    let mut reader = DecodeReader::new(io::stdin().lock(), from.decoder(Options::REPLACE));
    let mut writer = EncodeWriter::new(io::stdout().lock(), to.encoder(Options::REPLACE));
    let mut buf = [0u8; 4096];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
    }
    writer.finish()?.flush()
}
