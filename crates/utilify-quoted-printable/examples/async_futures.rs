//! Encodes and decodes through the runtime-agnostic `futures-io` traits.

use futures_util::io::{AsyncReadExt, AsyncWriteExt};
use utilify_quoted_printable::futures_io::{DecoderReader, EncoderWriter};

fn main() -> std::io::Result<()> {
    // Any executor works; tokio-test's `block_on` is used here for brevity.
    tokio_test::block_on(async {
        let text = "Grüße aus Köln = greetings from Cologne\r\n";
        let mut writer = EncoderWriter::new(Vec::new());
        writer.write_all(text.as_bytes()).await?;
        writer.close().await?;
        let encoded = writer.into_inner();
        println!("{}", String::from_utf8_lossy(&encoded));

        let mut decoded = String::new();
        DecoderReader::new(&encoded[..])
            .read_to_string(&mut decoded)
            .await?;
        assert_eq!(decoded, text);
        Ok(())
    })
}
