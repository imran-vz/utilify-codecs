//! Async reading and writing with tokio (serde types and `Value`s).
//!
//! `cargo run --example tokio --features tokio,serde`

use utilify_msgpack::tokio::{ValueReader, from_reader, to_writer};

#[derive(serde::Serialize, serde::Deserialize, Debug)]
struct Ping {
    seq: u32,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Any executor works; the crate spawns nothing. Polled by hand here.
    tokio_test::block_on(async {
        let mut out = Vec::new();
        for seq in 0..3 {
            to_writer(&mut out, &Ping { seq }).await?;
        }
        let mut input = &out[..];
        let first: Ping = from_reader(&mut input).await?;
        println!("first: {first:?}");
        let mut rest = ValueReader::new(input);
        while let Some(v) = rest.read_value().await? {
            println!("then: {v:?}");
        }
        Ok(())
    })
}
