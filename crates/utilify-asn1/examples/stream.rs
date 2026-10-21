//! Stream events from a file (or stdin with `-`) in bounded memory.
//!
//!     cargo run --example stream -- path/to/file.ber
use std::io::Read;

use utilify_asn1::{DecodeOptions, Event, StreamReader};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).unwrap_or_else(|| "-".into());
    let input: Box<dyn Read> = if path == "-" {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(path)?)
    };
    let mut r = StreamReader::new(input, &DecodeOptions::ber());
    // Events borrow the reader's buffer, so track the depth here.
    let mut depth = 0usize;
    while let Some(event) = r.next()? {
        if matches!(event, Event::End(_)) {
            depth -= 1;
        }
        let indent = "  ".repeat(depth);
        match event {
            Event::Start(h) => {
                println!("{indent}{} {{", h.tag);
                depth += 1;
            }
            Event::End(_) => println!("{indent}}}"),
            Event::Primitive(h, c) => println!("{indent}{} ({} bytes)", h.tag, c.len()),
            Event::PrimitiveStart(h) => println!("{indent}{} (streamed)", h.tag),
            _ => {}
        }
    }
    Ok(())
}
