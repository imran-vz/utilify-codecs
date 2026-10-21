//! `JSON.parse` / `JSON.stringify` round trip, streaming the output to stdout.
//!
//! Run with `cargo run --example stringify`.

use std::io::Write;

use utilify_js_json::{Indent, json_parse, stringify_to_writer};

fn main() -> std::io::Result<()> {
    let v = json_parse(r#"{"z": 1.50, "10": true, "1": [0.1, 1e21, " "]}"#)?;
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    stringify_to_writer(&mut out, &v, &Indent::from(2))?;
    writeln!(out)?;
    out.flush()
}
