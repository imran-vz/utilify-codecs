//! Schema evolution: data written with an old schema, read with a new one
//! (§ Schema Resolution), plus the compatibility check.
//!
//! Run: `cargo run --example resolution`

use utilify_avro::{
    Datum, ReadOptions, ResolveOptions, Schema, WriterOptions, check_compatibility,
    read_container_with, to_json, write_container,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let v1 = Schema::parse(
        r#"{"type":"record","name":"Order","fields":[
            {"name":"id","type":"int"},
            {"name":"state","type":{"type":"enum","name":"State","symbols":["NEW","PAID","SHIPPED"]}}]}"#,
    )?;
    let v2 = Schema::parse(
        r#"{"type":"record","name":"Order","fields":[
            {"name":"id","type":"long"},
            {"name":"note","type":"string","default":""},
            {"name":"state","type":{"type":"enum","name":"State","symbols":["NEW","PAID","UNKNOWN"],"default":"UNKNOWN"}}]}"#,
    )?;
    check_compatibility(&v1, &v2, &ResolveOptions::SPEC)?;
    println!("v1 data can be read as v2");
    if let Err(e) = check_compatibility(&v2, &v1, &ResolveOptions::SPEC) {
        println!("but not the other way: {e}");
    }

    let records: Vec<Datum> = (0..3)
        .map(|i| Datum::Record(vec![Datum::Int(i), Datum::Enum(i as u32)]))
        .collect();
    let file = write_container(&v1, &records, &WriterOptions::new())?;
    let c = read_container_with(&file, &ReadOptions::new().reader_schema(v2.clone()))?;
    for r in &c.records {
        println!("{}", to_json(&v2, r)?);
    }
    Ok(())
}
