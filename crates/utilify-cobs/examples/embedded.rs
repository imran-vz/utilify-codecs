//! `no_std`-style use without `alloc`: encode into a fixed array, feed the
//! bytes one at a time to a `FrameDecoder` (as a UART interrupt handler
//! would), and decode another frame in place.

use utilify_cobs::{FrameDecoder, Options, decode_in_place, encode_to_slice, max_encoded_len};

const OPTS: Options = Options::STANDARD.delimiter(true);
const PAYLOAD_MAX: usize = 32;

fn main() {
    let payload = [0x10, 0x00, 0x20, 0x00, 0x00, 0x30];
    let mut wire = [0u8; max_encoded_len(PAYLOAD_MAX, &OPTS)];
    let n = encode_to_slice(&payload, &mut wire, &OPTS).expect("buffer is large enough");
    println!("encoded: {:02x?}", &wire[..n]);

    let mut rx = FrameDecoder::new([0u8; PAYLOAD_MAX], Options::STANDARD);
    for &byte in &wire[..n] {
        match rx.push(byte) {
            Ok(Some(frame)) => println!("received: {frame:02x?}"),
            Ok(None) => {}
            Err(e) => println!("bad frame: {e}"),
        }
    }

    let mut frame = *b"\x03\x11\x22\x02\x33";
    let len = decode_in_place(&mut frame, &Options::STANDARD).expect("valid COBS");
    println!("decoded in place: {:02x?}", &frame[..len]);
}
