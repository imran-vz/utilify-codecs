//! Encodes and decodes through tokio's async I/O traits.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_quoted_printable::tokio::{DecoderReader, EncoderWriter};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let text = "Grüße aus Köln = greetings from Cologne\r\n".repeat(3);
    let mut writer = EncoderWriter::new(Vec::new());
    writer.write_all(text.as_bytes()).await?;
    writer.shutdown().await?;
    let encoded = writer.into_inner();
    println!("{}", String::from_utf8_lossy(&encoded));

    let mut decoded = String::new();
    DecoderReader::new(&encoded[..])
        .read_to_string(&mut decoded)
        .await?;
    assert_eq!(decoded, text);
    Ok(())
}
