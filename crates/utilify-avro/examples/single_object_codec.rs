//! Single-object messages framed with `tokio_util::codec` over a byte
//! stream, decoding messages of two schema versions by fingerprint.
//!
//! Run: `cargo run --example single_object_codec --features tokio-util`

use bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder};
use utilify_avro::codec::SingleObjectCodec;
use utilify_avro::{Datum, Schema};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let v1 =
        Schema::parse(r#"{"type":"record","name":"Ping","fields":[{"name":"n","type":"int"}]}"#)?;
    let v2 = Schema::parse(
        r#"{"type":"record","name":"Ping","fields":[{"name":"n","type":"int"},{"name":"from","type":"string"}]}"#,
    )?;
    let mut old = SingleObjectCodec::new(v1.clone())?;
    let mut new = SingleObjectCodec::new(v2.clone())?;
    let mut wire = BytesMut::new();
    old.encode(Datum::Record(vec![Datum::Int(1)]), &mut wire)?;
    new.encode(
        Datum::Record(vec![Datum::Int(2), Datum::String("b".into())]),
        &mut wire,
    )?;

    let mut reader = SingleObjectCodec::with_schemas([v1, v2])?;
    // Feed the bytes in small pieces, as a socket would.
    let mut buf = BytesMut::new();
    for piece in wire.chunks(3) {
        buf.extend_from_slice(piece);
        while let Some(msg) = reader.decode(&mut buf)? {
            let fp = reader.last_fingerprint().unwrap_or_default();
            let schema = reader.schema(fp).ok_or("unknown schema")?;
            println!("{fp:016x}: {}", utilify_avro::to_json(schema, &msg)?);
        }
    }
    Ok(())
}
