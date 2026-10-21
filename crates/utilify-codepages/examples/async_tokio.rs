//! Async adapters over tokio: transcode UTF-16BE to EBCDIC (code page 37)
//! without blocking.
//!
//! `cargo run --example async_tokio --features tokio`

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_codepages::tokio::{DecodeReader, EncodeWriter};
use utilify_codepages::{CodePage, Options};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let utf16 = CodePage::new(1201).ok_or(std::io::ErrorKind::NotFound)?;
    let ebcdic = CodePage::new(37).ok_or(std::io::ErrorKind::NotFound)?;
    let input: &[u8] = b"\x00H\x00e\x00l\x00l\x00o";
    let mut reader = DecodeReader::new(input, utf16.decoder(Options::STRICT));
    let mut text = String::new();
    reader.read_to_string(&mut text).await?;

    let mut writer = EncodeWriter::new(Vec::new(), ebcdic.encoder(Options::STRICT));
    writer.write_all(text.as_bytes()).await?;
    writer.shutdown().await?;
    println!("{text:?} -> {:02X?}", writer.into_inner());
    Ok(())
}
