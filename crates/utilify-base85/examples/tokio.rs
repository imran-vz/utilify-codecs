//! Async round trip over a tokio in-memory pipe.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base85::Options;
use utilify_base85::tokio::{DecoderReader, EncoderWriter};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let (client, server) = tokio::io::duplex(64);
    let writer = tokio::spawn(async move {
        let mut w = EncoderWriter::new(client, Options::Z85_PADDED)?;
        w.write_all(b"streamed through a 64-byte pipe").await?;
        w.shutdown().await
    });
    let mut r = DecoderReader::new(server, Options::Z85_PADDED)?;
    let mut data = Vec::new();
    r.read_to_end(&mut data).await?;
    writer.await.map_err(std::io::Error::other)??;
    println!("{}", String::from_utf8_lossy(&data));
    Ok(())
}
