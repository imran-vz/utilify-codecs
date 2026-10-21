//! Async encode and decode over `tokio::io`.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base45::tokio::{DecoderReader, EncoderWriter};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let (client, server) = tokio::io::duplex(64);

    let writer = tokio::spawn(async move {
        let mut encoder = EncoderWriter::new(client);
        encoder.write_all(b"Hello over a pipe!").await?;
        // Shutting down writes the final symbols.
        encoder.shutdown().await
    });

    let mut decoded = Vec::new();
    DecoderReader::new(server).read_to_end(&mut decoded).await?;
    writer.await??;
    println!("{}", String::from_utf8_lossy(&decoded));
    assert_eq!(decoded, b"Hello over a pipe!");
    Ok(())
}
