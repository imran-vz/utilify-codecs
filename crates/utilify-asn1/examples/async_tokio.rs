//! Read elements one by one from an async reader with tokio.
//!
//!     cargo run --example async_tokio --features tokio
use utilify_asn1::DecodeOptions;
use utilify_asn1::tokio::StreamReader;

fn main() -> utilify_asn1::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(utilify_asn1::Error::from)?;
    rt.block_on(async {
        // Three concatenated elements: NULL, BOOLEAN TRUE, SEQUENCE { INTEGER 5 }.
        let data: &[u8] = &[0x05, 0x00, 0x01, 0x01, 0xff, 0x30, 0x03, 0x02, 0x01, 0x05];
        let mut reader = StreamReader::new(data, &DecodeOptions::der());
        // Cancel-safe: dropping a pending read_element keeps its progress.
        while let Some(element) = reader.read_element().await? {
            println!("{element:02x?}");
        }
        Ok(())
    })
}
