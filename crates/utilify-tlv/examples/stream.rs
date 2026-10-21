//! Read BER-TLV records from a byte stream with bounded memory, and write them.
//!
//! Run with `cargo run --example stream`.

use std::io::{BufReader, Cursor};
use utilify_tlv::ber::{BerOptions, Tag};
use utilify_tlv::io::{BerReader, write_ber};

fn main() -> Result<(), utilify_tlv::Error> {
    let mut stream = Vec::new();
    write_ber(
        &mut stream,
        Tag::from_raw(0x5A).expect("valid tag"),
        &[0x47, 0x61, 0x73, 0x90],
        &BerOptions::EMV,
    )?;
    stream.extend([0x00, 0x00]); // EMV padding between records
    write_ber(
        &mut stream,
        Tag::from_raw(0x9F36).expect("valid tag"),
        &[0x00, 0x01],
        &BerOptions::EMV,
    )?;

    // Any `Read` works; wrap unbuffered sources in a `BufReader`.
    let reader = BerReader::new(BufReader::new(Cursor::new(stream)), &BerOptions::EMV);
    for record in reader {
        let record = record?;
        println!("{} at {}: {:02X?}", record.tag, record.offset, record.value);
    }

    // Errors carry stream offsets.
    let truncated = [0x5A, 0x05, 0x01];
    let err = BerReader::new(&truncated[..], &BerOptions::EMV)
        .read_record()
        .expect_err("truncated");
    println!("error: {err}");
    Ok(())
}
