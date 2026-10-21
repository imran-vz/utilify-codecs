//! Streaming encode and decode with `std::io`: encodes stdin-like input in
//! bounded memory, then decodes it back.

use std::io::{self, Read, Write};

use utilify_base45::{DecoderReader, EncoderWriter, Error};

fn main() -> io::Result<()> {
    let data: Vec<u8> = (0..10_000u32).map(|i| (i * 7) as u8).collect();

    // Encode: any `Write` works as the destination (a file, a socket, ...).
    let mut encoder = EncoderWriter::new(Vec::new());
    io::copy(&mut &data[..], &mut encoder)?;
    let text = encoder.finish()?;
    println!("{} bytes -> {} Base45 characters", data.len(), text.len());

    // Decode: any `Read` works as the source.
    let mut decoded = Vec::new();
    DecoderReader::new(&text[..]).read_to_end(&mut decoded)?;
    assert_eq!(decoded, data);

    // Decoding errors are `io::ErrorKind::InvalidData` wrapping `Error`.
    if let Err(err) = DecoderReader::new(&b"BB8GGW"[..]).read_to_end(&mut Vec::new()) {
        if let Some(e) = err.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            println!("error at byte {}: {e}", e.position());
        }
    }
    io::stdout().flush()
}
