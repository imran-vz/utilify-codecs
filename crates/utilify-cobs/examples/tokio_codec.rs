//! `CobsCodec` with `tokio_util::codec::{FramedRead, FramedWrite}` over an
//! in-memory duplex pipe, and the async `FrameReader` / `FrameWriter`.

use futures_util::{SinkExt, StreamExt};
use tokio_util::codec::{FramedRead, FramedWrite};
use utilify_cobs::{CobsCodec, Options};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), utilify_cobs::Error> {
    let (client, server) = tokio::io::duplex(64);

    let send = async move {
        let mut sink = FramedWrite::new(client, CobsCodec::new(Options::STANDARD));
        for msg in [&b"ping"[..], b"\x00\x01\x00", b""] {
            sink.send(msg).await?;
        }
        Ok::<_, utilify_cobs::Error>(())
    };
    let recv = async move {
        let mut frames = FramedRead::new(
            server,
            CobsCodec::new(Options::STANDARD.max_frame_len(1024)),
        );
        while let Some(frame) = frames.next().await {
            println!("codec frame: {:02x?}", &frame?[..]);
        }
        Ok::<_, utilify_cobs::Error>(())
    };
    let (sent, received) = tokio::join!(send, recv);
    sent?;
    received?;

    let mut writer = utilify_cobs::tokio::FrameWriter::new(Vec::new(), Options::COBS_R);
    writer.write_frame(b"\x2f\xa2\x00\x92\x73\x26").await?;
    let wire = writer.into_inner();
    let mut reader = utilify_cobs::tokio::FrameReader::new(&wire[..], Options::COBS_R);
    while let Some(frame) = reader.read_frame().await? {
        println!("COBS/R frame: {frame:02x?} (wire {wire:02x?})");
    }
    Ok(())
}
