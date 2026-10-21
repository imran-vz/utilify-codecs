//! Converts JSON to CSV and back with `serde_json`.
//!
//! `cargo run --example json --features serde_json`

use utilify_csv::json::{csv_to_json, json_to_csv};
use utilify_csv::{CsvToJsonOptions, JsonToCsvOptions, Shape};

fn main() -> Result<(), utilify_csv::Error> {
    let v = serde_json::json!([
        {"id": 1, "user": {"name": "Ada", "langs": ["en", "fr"]}},
        {"id": 2, "user": {"name": "Grace"}},
    ]);
    let csv = json_to_csv(&v, &JsonToCsvOptions::RFC4180)?;
    print!("{csv}");
    let back = csv_to_json(&csv, &CsvToJsonOptions::new(Shape::Objects))?;
    println!("{back}");
    Ok(())
}
