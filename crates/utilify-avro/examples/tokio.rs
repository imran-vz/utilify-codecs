//! Async container writing and reading over tokio (here, an in-memory
//! duplex pipe).
//!
//! Run: `cargo run --example tokio --features tokio`

use utilify_avro::tokio::{ContainerReader, ContainerWriter};
use utilify_avro::{Datum, DecodeOptions, Schema, WriterOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Builder::new_current_thread().build()?;
    rt.block_on(async {
        let schema = Schema::parse(r#"{"type":"array","items":"string"}"#)?;
        let (mut tx, rx) = tokio::io::duplex(64);
        let writer_schema = schema.clone();
        let writing = async move {
            let mut w = ContainerWriter::new(
                &mut tx,
                &writer_schema,
                &WriterOptions::new().block_size(32),
            )?;
            for i in 0..4 {
                let words = (0..i).map(|j| Datum::String(format!("w{j}"))).collect();
                w.append(&Datum::Array(words)).await?;
            }
            w.finish().await.map_err(utilify_avro::Error::from)?;
            drop(tx);
            Ok::<(), utilify_avro::Error>(())
        };
        let reading = async move {
            let mut r = ContainerReader::new(rx, DecodeOptions::SPEC).await?;
            let mut n = 0;
            while let Some(rec) = r.next_record().await {
                println!("{}", utilify_avro::to_json(&schema, &rec?)?);
                n += 1;
            }
            Ok::<usize, utilify_avro::Error>(n)
        };
        let (w, n) = tokio::join!(writing, reading);
        w?;
        println!("{} records", n?);
        Ok(())
    })
}
