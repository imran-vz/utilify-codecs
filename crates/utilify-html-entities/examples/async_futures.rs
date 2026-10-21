//! The runtime-agnostic `futures-io` adapters.
//!
//! Run with `cargo run --example async_futures --features futures-io`.

use futures_util::io::{AsyncReadExt, AsyncWriteExt};
use utilify_html_entities::{
    DecodeOptions, EncodeOptions,
    futures_io::{DecoderWriter, EncoderReader},
};

fn main() -> std::io::Result<()> {
    tokio_test::block_on(async {
        let mut encoded = String::new();
        EncoderReader::new(&b"caf\xC3\xA9 & cr\xC3\xA8me"[..], EncodeOptions::NAMED)
            .read_to_string(&mut encoded)
            .await?;
        println!("{encoded}");

        let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
        w.write_all(encoded.as_bytes()).await?;
        w.close().await?;
        println!("{}", String::from_utf8_lossy(&w.into_inner()));
        Ok(())
    })
}
