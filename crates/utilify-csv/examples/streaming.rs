//! Streams a CSV file (or standard input) through the reader and writer:
//! keeps the rows whose given column matches a value, in bounded memory.
//!
//! `cargo run --example streaming -- <column> <value> [file]`

use std::io::{self, BufWriter};

use utilify_csv::{ReadOptions, Reader, StringRecord, Terminator, WriteOptions, Writer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(column), Some(value)) = (args.next(), args.next()) else {
        eprintln!("usage: streaming <column> <value> [file]");
        std::process::exit(2);
    };
    let input: Box<dyn io::Read> = match args.next() {
        Some(path) => Box::new(std::fs::File::open(path)?),
        None => Box::new(io::stdin().lock()),
    };
    // Accept any line break on input; write strict RFC 4180.
    let opts = ReadOptions::RFC4180.terminator(Terminator::Any);
    let mut reader = Reader::new(input, &opts)?;
    let headers = reader.headers()?.cloned().unwrap_or_default();
    let Some(index) = headers.iter().position(|h| h == column) else {
        return Err(format!("no column {column:?}").into());
    };
    let mut writer = Writer::new(BufWriter::new(io::stdout().lock()), &WriteOptions::RFC4180)?;
    writer.write_string_record(&headers)?;
    let mut record = StringRecord::new();
    while reader.read_record(&mut record)? {
        if record.get(index) == Some(value.as_str()) {
            writer.write_string_record(&record)?;
        }
    }
    writer.flush()?;
    Ok(())
}
