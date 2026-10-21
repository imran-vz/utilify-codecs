//! Framed messages over `std::io`: write frames to a buffer, then read them
//! back, including recovery after a corrupted frame.

use utilify_cobs::{ErrorKind, FrameReader, FrameWriter, Options};

fn main() -> Result<(), utilify_cobs::Error> {
    let mut writer = FrameWriter::new(Vec::new(), Options::STANDARD);
    writer.write_frame(b"hello\x00world")?;
    writer.write_frame(&[0u8; 3])?;
    let mut wire = writer.into_inner();
    // A cut-off frame in the middle of the stream: the reader reports it and
    // carries on with the next one.
    wire.extend_from_slice(b"\x09ab\x00");
    wire.extend_from_slice(b"\x04end\x00");

    let reader = FrameReader::new(&wire[..], Options::STANDARD);
    for frame in reader {
        match frame {
            Ok(frame) => println!("frame: {frame:02x?}"),
            Err(e) if matches!(e.kind(), ErrorKind::Truncated { .. }) => println!("skipped: {e}"),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
