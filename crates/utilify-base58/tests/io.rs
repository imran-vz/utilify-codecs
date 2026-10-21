//! `std::io` functions: whole-input buffering, limits, error plumbing.
#![cfg(feature = "std")]

use std::error::Error as _;
use std::io::{self, Read, Write};

use utilify_base58::{Alphabet, DecodeErrorKind, EncodeErrorKind, IoErrorKind, Limits};

/// Returns at most `chunk` bytes per read.
struct Chunked<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::ConnectionReset, "boom"))
    }
}

impl Write for Failing {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "boom"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn chunked_readers() {
    let a = Alphabet::BITCOIN;
    let data: Vec<u8> = (0..2000u32).map(|i| (i % 251) as u8).collect();
    let text = a.encode(&data);
    for chunk in [1, 3, 64, 4096] {
        let r = Chunked {
            data: text.as_bytes(),
            chunk,
        };
        assert_eq!(
            a.decode_from_reader(r, Limits::DEFAULT).expect("valid"),
            data
        );
        let r = Chunked { data: &data, chunk };
        assert_eq!(
            a.encode_from_reader(r, Limits::DEFAULT).expect("read"),
            text
        );
    }
}

#[test]
fn limit_boundary() {
    let a = Alphabet::BITCOIN;
    let limits = Limits::new().with_max_input_len(5);
    assert_eq!(
        a.decode_from_reader(&b"11111"[..], limits)
            .expect("at limit"),
        [0; 5]
    );
    let e = a
        .decode_from_reader(&b"111111"[..], limits)
        .expect_err("over limit");
    assert_eq!(e.kind(), IoErrorKind::Decode);
    let d = e.decode_error().expect("decode error");
    assert_eq!(d.kind(), DecodeErrorKind::InputTooLong { limit: 5 });
    assert_eq!(d.byte_offset(), Some(5));
    assert_eq!(e.to_string(), "input is longer than the limit of 5 bytes");

    assert!(a.encode_from_reader(&[1u8; 5][..], limits).is_ok());
    let e = a
        .encode_from_reader(&[1u8; 6][..], limits)
        .expect_err("over limit");
    assert_eq!(e.kind(), IoErrorKind::Encode);
    assert_eq!(
        e.encode_error().map(|e| e.kind()),
        Some(EncodeErrorKind::InputTooLong { limit: 5 })
    );
    assert_eq!(e.encode_error().and_then(|e| e.byte_offset()), Some(5));
    let io: io::Error = e.into();
    assert_eq!(io.kind(), io::ErrorKind::InvalidData);

    // Zero and unlimited.
    let zero = Limits::new().with_max_input_len(0);
    assert_eq!(a.decode_from_reader(&b""[..], zero).expect("empty"), b"");
    assert!(a.decode_from_reader(&b"1"[..], zero).is_err());
    let unlimited = Limits::new().with_max_input_len(usize::MAX);
    assert_eq!(a.decode_from_reader(&b"1"[..], unlimited).expect("ok"), [0]);
}

#[test]
fn reader_stops_at_limit() {
    // An endless reader is not drained: at most limit + 1 bytes are read.
    let a = Alphabet::BITCOIN;
    let endless = io::repeat(b'2');
    let e = a
        .decode_from_reader(endless, Limits::new().with_max_input_len(1000))
        .expect_err("over limit");
    assert_eq!(e.kind(), IoErrorKind::Decode);
}

#[test]
fn positioned_errors_from_readers() {
    let e = Alphabet::BITCOIN
        .decode_from_reader(&b"2NEp0"[..], Limits::DEFAULT)
        .expect_err("invalid");
    let d = e.decode_error().expect("decode");
    assert_eq!(
        d.kind(),
        DecodeErrorKind::InvalidCharacter { character: '0' }
    );
    assert_eq!(d.byte_offset(), Some(4));
    assert!(e.source().is_some());
    let io = e.into_io_error();
    assert_eq!(io.kind(), io::ErrorKind::InvalidData);
    let inner = io.get_ref().expect("wrapped");
    assert!(inner.to_string().contains("position 4"));
}

#[test]
fn io_failures() {
    let a = Alphabet::BITCOIN;
    let e = a
        .decode_from_reader(Failing, Limits::DEFAULT)
        .expect_err("fails");
    assert_eq!(e.kind(), IoErrorKind::Io);
    assert_eq!(
        e.io_error().map(io::Error::kind),
        Some(io::ErrorKind::ConnectionReset)
    );
    assert!(e.decode_error().is_none() && e.encode_error().is_none());
    assert!(e.to_string().contains("boom"));
    assert!(e.source().is_some());
    let io: io::Error = e.into();
    assert_eq!(io.kind(), io::ErrorKind::ConnectionReset);

    let e = a.encode_to_writer(b"hi", Failing).expect_err("fails");
    assert_eq!(
        e.io_error().map(io::Error::kind),
        Some(io::ErrorKind::BrokenPipe)
    );
    let e = a.decode_to_writer("2NE", Failing).expect_err("fails");
    assert_eq!(e.kind(), IoErrorKind::Io);
    // Invalid input is reported before anything is written.
    let e = a.decode_to_writer("2N0", Failing).expect_err("invalid");
    assert_eq!(e.kind(), IoErrorKind::Decode);
}

#[test]
fn writers() {
    let a = Alphabet::FLICKR;
    let mut out = Vec::new();
    let n = a.encode_to_writer(b"\0flickr", &mut out).expect("write");
    assert_eq!(n, out.len());
    let mut back = Vec::new();
    a.decode_to_writer(&out, &mut back).expect("write");
    assert_eq!(back, b"\0flickr");
}
