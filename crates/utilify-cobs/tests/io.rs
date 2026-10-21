//! `std::io` frame reader and writer: I/O error handling, resumption,
//! limits, and the error type's conversions.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, Read, Write};

use utilify_cobs::{Error, ErrorKind, FrameReader, FrameWriter, Options};

/// A reader that yields its script of results in order, then EOF.
struct Script(Vec<io::Result<Vec<u8>>>);

impl Read for Script {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.0.is_empty() {
            return Ok(0);
        }
        match self.0.remove(0) {
            Ok(data) => {
                assert!(data.len() <= buf.len());
                buf[..data.len()].copy_from_slice(&data);
                Ok(data.len())
            }
            Err(e) => Err(e),
        }
    }
}

#[test]
fn reader_resumes_after_would_block_and_errors() {
    let script = Script(vec![
        Ok(b"\x03a".to_vec()),
        Err(io::ErrorKind::WouldBlock.into()),
        Ok(b"b\x00\x05x".to_vec()),
        Err(io::ErrorKind::Interrupted.into()),
        Ok(b"\x00\x02c\x00".to_vec()),
        Err(io::Error::other("link down")),
        Ok(b"\x02d".to_vec()),
    ]);
    let mut r = FrameReader::new(script, Options::STANDARD);
    let e = r.read_frame().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::WouldBlock));
    assert_eq!(r.read_frame().unwrap(), Some(&b"ab"[..]));
    let e = r.read_frame().unwrap_err();
    assert_eq!(
        e.kind(),
        ErrorKind::Truncated {
            code: 5,
            available: 1
        }
    );
    assert_eq!(e.position(), Some(0));
    assert_eq!(r.read_frame().unwrap(), Some(&b"c"[..]));
    let e = r.read_frame().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::Other));
    assert_eq!(e.to_string(), "I/O error: link down");
    let source = std::error::Error::source(&e).unwrap();
    assert_eq!(source.to_string(), "link down");
    // Stream ends inside a frame.
    let e = r.read_frame().unwrap_err();
    assert_eq!(
        (e.kind(), e.position()),
        (ErrorKind::MissingDelimiter, Some(2))
    );
    assert_eq!(r.read_frame().unwrap(), None);
}

#[test]
fn reader_lenient_final_frame_and_limits() {
    let wire: &[u8] = b"\x05abcd\x00\x02z\x00\x03xy";
    let opts = Options::STANDARD.lenient(true).max_frame_len(3);
    let got: Vec<_> = FrameReader::new(wire, opts)
        .map(|r| r.map_err(|e| e.kind()))
        .collect();
    assert_eq!(
        got,
        [
            Err(ErrorKind::FrameTooLong { limit: 3 }),
            Ok(b"z".to_vec()),
            Ok(b"xy".to_vec()),
        ]
    );
}

#[test]
fn reader_handles_large_frames_across_buffer_refills() {
    let payload: Vec<u8> = (0..100_000u32).map(|i| (i % 7) as u8).collect();
    let mut wire = Vec::new();
    for _ in 0..3 {
        wire.extend(utilify_cobs::encode_with(
            &payload,
            &Options::STANDARD.delimiter(true),
        ));
    }
    let mut r = FrameReader::new(&wire[..], Options::STANDARD);
    for _ in 0..3 {
        assert_eq!(r.read_frame_vec().unwrap().as_deref(), Some(&payload[..]));
    }
    assert_eq!(r.read_frame_vec().unwrap(), None);
}

/// A writer that accepts at most `chunk` bytes per call and fails every
/// `fail_every`-th call.
struct Flaky {
    out: Vec<u8>,
    chunk: usize,
    calls: usize,
    fail_every: usize,
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls % self.fail_every == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = buf.len().min(self.chunk);
        self.out.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn writer_never_tears_frames() {
    let flaky = Flaky {
        out: Vec::new(),
        chunk: 3,
        calls: 0,
        fail_every: 4,
    };
    let mut w = FrameWriter::new(flaky, Options::STANDARD);
    let frames: Vec<Vec<u8>> = (0..20u8).map(|i| vec![i; usize::from(i) * 5]).collect();
    let mut errors = 0;
    for f in &frames {
        // `Err` means the frame was not accepted: retry it as is.
        while let Err(e) = w.write_frame(f) {
            assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::WouldBlock));
            errors += 1;
        }
    }
    assert!(errors > 0);
    while w.flush().is_err() {}
    assert!(w.pending().is_empty());
    let wire = w.into_inner().out;
    let back: Vec<Vec<u8>> = FrameReader::new(&wire[..], Options::STANDARD)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(back, frames);
}

#[test]
fn writer_rejects_long_payloads_and_zero_writes() {
    let mut w = FrameWriter::new(Vec::new(), Options::STANDARD.max_frame_len(4));
    let e = w.write_frame(b"12345").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: 4 });
    w.write_frame(b"1234").unwrap();
    assert_eq!(w.get_ref(), b"\x051234\x00");

    let mut space = [0u8; 2];
    let mut w = FrameWriter::new(&mut space[..], Options::STANDARD);
    // Part of the frame went out: accepted, and the error comes next time.
    w.write_frame(b"abc").unwrap();
    assert_eq!(w.pending(), b"bc\x00");
    let e = w.flush().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::WriteZero));
    let e = w.write_frame(b"x").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::WriteZero));
    assert_eq!(w.pending(), b"bc\x00");

    // Nothing went out: not accepted, nothing pending.
    let mut w = FrameWriter::new(&mut [][..], Options::STANDARD);
    let e = w.write_frame(b"abc").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::WriteZero));
    assert!(w.pending().is_empty());
}

#[test]
fn error_traits_and_conversions() {
    fn assert_traits<T: Send + Sync + Clone + PartialEq + std::error::Error + 'static>() {}
    assert_traits::<Error>();

    let e = utilify_cobs::decode(b"\x05ab").unwrap_err();
    let io_err: io::Error = e.clone().into();
    assert_eq!(io_err.kind(), io::ErrorKind::InvalidData);
    let inner = io_err.into_inner().unwrap().downcast::<Error>().unwrap();
    assert_eq!(*inner, e);

    let e = utilify_cobs::decode_with(b"\x02a", &Options::STANDARD.delimiter(true)).unwrap_err();
    assert_eq!(io::Error::from(e).kind(), io::ErrorKind::UnexpectedEof);

    // An I/O error round-trips to the original.
    let e = Error::from(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
    assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::BrokenPipe));
    let cloned = e.clone();
    let back = io::Error::from(e);
    assert_eq!(back.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(back.to_string(), "gone");
    // The clone shares the source; converting it copies kind and message.
    let back = io::Error::from(cloned);
    assert_eq!(
        (back.kind(), back.to_string()),
        (io::ErrorKind::BrokenPipe, "gone".into())
    );
}
