//! Serializing Rust types with serde: structs, enums, maps with non-string
//! keys, bytes and floats.
//!
//!     cargo run -p utilify-yaml-emit --example serde_struct

use std::collections::BTreeMap;

use serde::Serialize;
use utilify_yaml_emit::{BytesFormat, EnumFormat, Options, to_string, to_string_with};

#[derive(Serialize)]
enum Shape {
    Point,
    Circle { r: f64 },
    Line(Vec<(i32, i32)>),
}

#[derive(Serialize)]
struct Config {
    name: String,
    version: (u8, u8, u8),
    enabled: bool,
    ratio: f32,
    notes: Option<String>,
    shapes: Vec<Shape>,
    by_id: BTreeMap<u32, &'static str>,
    #[serde(with = "serde_bytes_like")]
    key: Vec<u8>,
}

/// Serializes a `Vec<u8>` with `serialize_bytes` (what `serde_bytes` does).
mod serde_bytes_like {
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }
}

fn main() -> Result<(), utilify_yaml_emit::Error> {
    let config = Config {
        name: "demo".into(),
        version: (1, 2, 0),
        enabled: true,
        ratio: 0.1,
        notes: Some("multi-line\nnotes\n".into()),
        shapes: vec![
            Shape::Point,
            Shape::Circle { r: 2.0 },
            Shape::Line(vec![(0, 0), (3, 4)]),
        ],
        by_id: BTreeMap::from([(1, "yes"), (2, "no")]),
        key: vec![0xde, 0xad, 0xbe, 0xef],
    };
    print!("{}", to_string(&config)?);
    println!("---");
    let tagged = Options::YAML_1_1_SAFE
        .enums(EnumFormat::Tag)
        .bytes(BytesFormat::Binary);
    print!("{}", to_string_with(&config, &tagged)?);
    Ok(())
}
