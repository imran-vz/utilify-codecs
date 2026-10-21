//! Async encode and decode over `futures-io` (runtime-agnostic).

use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
use utilify_base45::futures_io::{DecoderReader, EncoderWriter};

fn main() -> std::io::Result<()> {
    tokio_test::block_on(async {
        let mut encoder = EncoderWriter::new(Cursor::new(Vec::new()));
        encoder.write_all(b"ietf!").await?;
        encoder.close().await?;
        let text = encoder.into_inner().into_inner();
        println!("{}", String::from_utf8_lossy(&text));

        let mut decoded = Vec::new();
        DecoderReader::new(Cursor::new(text))
            .read_to_end(&mut decoded)
            .await?;
        assert_eq!(decoded, b"ietf!");
        Ok(())
    })
}
