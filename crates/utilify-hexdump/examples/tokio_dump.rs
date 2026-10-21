//! Dumps standard input to standard output with tokio, in `xxd` format.
//!
//! `cargo run --example tokio_dump --features tokio < file`

use tokio::io::{AsyncWriteExt, copy};
use utilify_hexdump::{Layout, tokio::DumpWriter};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let mut w = DumpWriter::new(tokio::io::stdout(), Layout::xxd())?;
    copy(&mut tokio::io::stdin(), &mut w).await?;
    // Writes the short last line and flushes.
    w.shutdown().await
}
