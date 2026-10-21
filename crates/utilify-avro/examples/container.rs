//! Write an object container file with deflate blocks, then stream it back
//! and print each record in the JSON encoding.
//!
//! Run: `cargo run --example container`

use utilify_avro::{
    Codec, ContainerReader, ContainerWriter, Datum, DecodeOptions, Schema, WriterOptions, to_json,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let schema = Schema::parse(
        r#"{"type":"record","name":"Reading","namespace":"example","fields":[
            {"name":"sensor","type":"string"},
            {"name":"at","type":{"type":"long","logicalType":"timestamp-millis"}},
            {"name":"value","type":["null","double"]}]}"#,
    )?;
    let mut file = Vec::new();
    let options = WriterOptions::new()
        .codec(Codec::Deflate)
        .metadata("example.source", b"container example".to_vec());
    let mut writer = ContainerWriter::new(&mut file, &schema, &options)?;
    for i in 0..5i64 {
        let value = if i % 2 == 0 {
            Datum::Union(1, Box::new(Datum::Double(i as f64 * 1.5)))
        } else {
            Datum::Union(0, Box::new(Datum::Null))
        };
        writer.append(&Datum::Record(vec![
            Datum::String(format!("s{i}")),
            Datum::Long(1_700_000_000_000 + i),
            value,
        ]))?;
    }
    writer.finish().map_err(utilify_avro::Error::from)?;
    println!("{} bytes", file.len());

    let reader = ContainerReader::new(&file[..], DecodeOptions::SPEC)?;
    let schema = reader.schema().clone();
    for record in reader {
        println!("{}", to_json(&schema, &record?)?);
    }
    Ok(())
}
