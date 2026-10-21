//! Async encode and decode over futures-io, on any executor.

use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
use utilify_base92::futures_io::{DecoderReader, EncoderWriter};

fn main() -> std::io::Result<()> {
    tokio_test::block_on(async {
        let mut enc = EncoderWriter::new(Cursor::new(Vec::new()));
        enc.write_all(b"hello world").await?;
        enc.close().await?;
        let text = enc.into_inner().into_inner();
        println!("{}", String::from_utf8_lossy(&text));

        let mut out = Vec::new();
        DecoderReader::new(text.as_slice())
            .read_to_end(&mut out)
            .await?;
        assert_eq!(out, b"hello world");
        Ok(())
    })
}
