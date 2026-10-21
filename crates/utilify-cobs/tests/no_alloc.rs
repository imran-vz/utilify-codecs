//! The core API without `alloc`: fixed buffers only. Runs in every feature
//! configuration, including `--no-default-features`.

#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_cobs::{
    Decoder, Encoder, Error, ErrorKind, Event, FrameDecoder, Options, decode_in_place,
    decode_to_slice, encode_to_slice, max_encoded_len,
};

const FRAMED: Options = Options::STANDARD.delimiter(true);

#[test]
fn slices_and_in_place() {
    let mut wire = [0u8; max_encoded_len(8, &FRAMED)];
    let n = encode_to_slice(b"\x11\x22\x00\x33", &mut wire, &FRAMED).unwrap();
    assert_eq!(&wire[..n], b"\x03\x11\x22\x02\x33\x00");
    let mut out = [0u8; 8];
    let m = decode_to_slice(&wire[..n], &mut out, &FRAMED).unwrap();
    assert_eq!(&out[..m], b"\x11\x22\x00\x33");
    let m = decode_in_place(&mut wire[..n], &FRAMED).unwrap();
    assert_eq!(&wire[..m], b"\x11\x22\x00\x33");
}

/// A sink error type of the application's own, as on an embedded target.
#[derive(Debug)]
enum TxError {
    Full,
    Cobs(Error),
}

impl From<Error> for TxError {
    fn from(e: Error) -> Self {
        TxError::Cobs(e)
    }
}

#[test]
fn encoder_into_fixed_buffer() {
    let mut out = [0u8; 16];
    let mut len = 0;
    let mut sink = |block: &[u8]| -> Result<(), TxError> {
        let dst = out.get_mut(len..len + block.len()).ok_or(TxError::Full)?;
        dst.copy_from_slice(block);
        len += block.len();
        Ok(())
    };
    let mut enc = Encoder::new(FRAMED);
    for &b in b"\x11\x22\x00\x33" {
        enc.push(b, &mut sink).unwrap();
    }
    enc.finish(&mut sink).unwrap();
    assert_eq!(&out[..len], b"\x03\x11\x22\x02\x33\x00");

    // The frame limit is reported through the sink's error type.
    let mut enc = Encoder::new(FRAMED.max_frame_len(1));
    let mut sink = |_: &[u8]| -> Result<(), TxError> { Ok(()) };
    enc.push(1, &mut sink).unwrap();
    match enc.push(2, &mut sink) {
        Err(TxError::Cobs(e)) => assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: 1 }),
        other => panic!("{other:?}"),
    }
    assert_eq!(enc.frame_len(), 1);
}

#[test]
fn decoders_without_alloc() {
    let wire = b"\x03\x11\x22\x02\x33\x00\x05ab\x00\x02z\x00";
    let mut dec = Decoder::new(Options::STANDARD);
    let mut frame = [0u8; 8];
    let mut len = 0;
    let mut frames = 0;
    let mut errors = 0;
    for &b in wire {
        match dec.push(b) {
            Ok(Event::Pending) => {}
            Ok(Event::Byte(x)) => {
                frame[len] = x;
                len += 1;
            }
            Ok(Event::FrameEnd { trailing }) => {
                assert!(trailing.is_none());
                frames += 1;
                len = 0;
            }
            Err(e) => {
                assert_eq!(
                    e.kind(),
                    ErrorKind::Truncated {
                        code: 5,
                        available: 2
                    }
                );
                errors += 1;
                len = 0;
            }
        }
    }
    assert_eq!((frames, errors), (2, 1));

    let mut fd = FrameDecoder::new([0u8; 4], Options::STANDARD);
    let mut got = 0;
    let mut rest: &[u8] = wire;
    while !rest.is_empty() {
        let (used, r) = fd.feed(rest);
        rest = &rest[used..];
        if let Some(Ok(f)) = r {
            assert!(f == b"\x11\x22\x00\x33" || f == b"z");
            got += 1;
        }
    }
    assert_eq!(got, 2);
    assert_eq!(fd.into_inner().len(), 4);
}
