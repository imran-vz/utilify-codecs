//! Escaping a stream of text with tokio.
//!
//! Run with `cargo run --example async_tokio --features tokio`.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_html_entities::{
    DecodeOptions, EncodeOptions,
    tokio::{DecoderReader, EncoderWriter},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    // Encode while writing.
    let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::SERIALIZE_TEXT);
    for chunk in ["1 < 2 ", "& 3 > 2", "\u{a0}!"] {
        w.write_all(chunk.as_bytes()).await?;
    }
    w.shutdown().await?;
    let encoded = w.into_inner();
    println!("{}", String::from_utf8_lossy(&encoded));

    // Decode while reading.
    let mut text = String::new();
    DecoderReader::new(&encoded[..], DecodeOptions::STRICT)
        .read_to_string(&mut text)
        .await?;
    println!("{text}");
    Ok(())
}
