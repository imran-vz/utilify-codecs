//! A MessagePack stream over `std::io`: write values, read them back one
//! at a time with exact consumption and stream offsets in errors.
//!
//! `cargo run --example stream`

use std::io::BufReader;

use utilify_msgpack::{DecodeOptions, Value, ValueReader, encode_to_writer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    for i in 0..3 {
        encode_to_writer(
            &mut out,
            &Value::from(vec![Value::from(i), Value::from("tick")]),
        )?;
    }
    out.push(0xc1); // a corrupt byte after three good objects

    let opts = DecodeOptions::new().max_message_len(1 << 20);
    let mut reader = ValueReader::with_options(BufReader::new(&out[..]), opts);
    loop {
        match reader.read_value() {
            Ok(Some(v)) => println!("{v:?}"),
            Ok(None) => break,
            Err(e) => {
                println!("error: {e}");
                break;
            }
        }
    }
    Ok(())
}
