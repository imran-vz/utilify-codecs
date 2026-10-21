//! Streaming a long sequence to an async writer in bounded memory.
//!
//!     cargo run -p utilify-yaml-emit --example tokio_stream --features tokio

use utilify_yaml_emit::{Collection, Event, Scalar};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Builder::new_current_thread().build()?;
    rt.block_on(async {
        let mut out = Vec::new();
        let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut out);
        e.emit(Event::SequenceStart(Collection::new())).await?;
        for i in 0..100_000 {
            e.emit(Scalar::int(i)).await?;
        }
        e.emit(Event::SequenceEnd).await?;
        e.finish().await?;
        drop(e);
        println!(
            "{} bytes, {} lines",
            out.len(),
            out.split(|&b| b == b'\n').count() - 1
        );
        Ok::<(), utilify_yaml_emit::Error>(())
    })?;
    Ok(())
}
