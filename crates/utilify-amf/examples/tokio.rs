//! AMF 3 over an async pipe with tokio.

use serde::{Deserialize, Serialize};
use utilify_amf::{DecodeOptions, EncodeOptions, amf3};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Ping {
    seq: u32,
    note: String,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), utilify_amf::Error> {
    let (mut client, mut server) = tokio::io::duplex(64);
    let writer = tokio::spawn(async move {
        let mut writer = amf3::tokio::Writer::new(&mut client, &EncodeOptions::DEFAULT);
        for seq in 0..3 {
            let ping = Ping {
                seq,
                note: "x".repeat(100),
            };
            writer.serialize(&ping).await?;
            // Or `writer.write_value(&amf3::Value)` to stream a value.
        }
        writer.flush().await
    });
    // The reader keeps its progress, so `read_value` / `deserialize` are
    // cancel-safe (for example inside `tokio::select!`).
    let mut reader = amf3::tokio::Reader::new(&mut server, &DecodeOptions::STRICT);
    for seq in 0..3 {
        let ping: Ping = reader.deserialize().await?;
        assert_eq!(ping.seq, seq);
        println!("{ping:?}");
    }
    writer.await.map_err(utilify_amf::Error::message)??;
    Ok(())
}
