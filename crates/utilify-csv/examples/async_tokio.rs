//! Reads CSV asynchronously with tokio and writes it back with every field
//! quoted.
//!
//! `cargo run --example async_tokio --features tokio`

use utilify_csv::tokio::{AsyncReader, AsyncWriter};
use utilify_csv::{QuoteStyle, ReadOptions, StringRecord, WriteOptions};

fn main() -> Result<(), utilify_csv::Error> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(utilify_csv::Error::from)?;
    rt.block_on(async {
        let input: &[u8] = b"id,name\r\n1,Ada\r\n2,Grace\r\n";
        let mut reader = AsyncReader::new(input, &ReadOptions::RFC4180.has_headers(false))?;
        let opts = WriteOptions::RFC4180.quote_style(QuoteStyle::Always);
        let mut writer = AsyncWriter::new(Vec::new(), &opts)?;
        let mut record = StringRecord::new();
        while reader.read_record(&mut record).await? {
            writer.write_string_record(&record).await?;
        }
        let out = writer.into_inner().await?;
        print!("{}", String::from_utf8_lossy(&out));
        Ok(())
    })
}
