//! BER-TLV records over an async byte stream with `tokio_util::codec`.
//!
//! Run with `cargo run --example codec --features tokio-util,tokio`.

use futures_util::{SinkExt, StreamExt};
use tokio_util::codec::{FramedRead, FramedWrite};
use utilify_tlv::ber::{BerOptions, Record, Tag};
use utilify_tlv::codec::BerCodec;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), utilify_tlv::Error> {
    let (client, server) = tokio::io::duplex(64);

    let writer = tokio::spawn(async move {
        let mut sink = FramedWrite::new(client, BerCodec::new(&BerOptions::EMV));
        for atc in 0u16..3 {
            sink.send(Record::new(
                Tag::from_raw(0x9F36).expect("valid tag"),
                atc.to_be_bytes(),
            ))
            .await?;
        }
        Ok::<(), utilify_tlv::Error>(())
    });

    let mut records = FramedRead::new(server, BerCodec::new(&BerOptions::EMV));
    while let Some(record) = records.next().await {
        let record = record?;
        println!(
            "{} at {}: {:02X?}",
            record.tag,
            record.offset,
            &record.value[..]
        );
    }
    writer.await.expect("writer task")?;
    Ok(())
}
