//! Async encode and decode over tokio I/O.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base92::tokio::{DecoderReader, EncoderWriter};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let mut enc = EncoderWriter::new(Vec::new());
    enc.write_all(b"hello world").await?;
    enc.shutdown().await?;
    let text = enc.into_inner();
    println!("{}", String::from_utf8_lossy(&text));

    let mut out = Vec::new();
    DecoderReader::new(text.as_slice())
        .read_to_end(&mut out)
        .await?;
    assert_eq!(out, b"hello world");
    Ok(())
}
