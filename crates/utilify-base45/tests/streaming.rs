//! `std::io` adapters.
#![cfg(feature = "std")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

mod common;

use std::io::{self, Read, Write};

use common::{Chunked, ChunkedWriter};
use utilify_base45::{DecoderReader, EncoderWriter, Error, ErrorKind, NonAlphabet, Options};

fn inner(e: &io::Error) -> Error {
    *e.get_ref().unwrap().downcast_ref::<Error>().unwrap()
}

#[test]
fn bytes_before_an_error_come_first_and_the_error_sticks() {
    let mut r = DecoderReader::new(&b"BB8%69GGW"[..]);
    let mut out = Vec::new();
    let e = r.read_to_end(&mut out).unwrap_err();
    assert_eq!(out, b"ABHe");
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    let e = inner(&e);
    assert_eq!(
        (e.kind(), e.position()),
        (ErrorKind::TripletOutOfRange { value: 65536 }, 6)
    );
    let again = r.read(&mut [0u8; 4]).unwrap_err();
    assert_eq!(inner(&again), e);
}

#[test]
fn positions_count_from_the_start_of_the_stream() {
    let mut text = utilify_base45::encode(&vec![7u8; 5000]).into_bytes();
    let at = text.len();
    text.push(b'a');
    for chunk in [1, 100, 4096] {
        let mut r = DecoderReader::new(Chunked { data: &text, chunk });
        let e = r.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(
            (inner(&e).kind(), inner(&e).position()),
            (
                ErrorKind::InvalidCharacter {
                    character: Some('a')
                },
                at
            )
        );
    }
}

#[test]
fn long_streams_round_trip_in_small_reads() {
    let data: Vec<u8> = (0..100_000u32).map(|i| (i * 31 % 251) as u8).collect();
    let mut enc = EncoderWriter::new(ChunkedWriter {
        out: Vec::new(),
        chunk: 333,
    });
    let mut rest = &data[..];
    while !rest.is_empty() {
        let n = enc.write(&rest[..rest.len().min(1001)]).unwrap();
        assert!(n > 0);
        rest = &rest[n..];
    }
    enc.flush().unwrap();
    let text = enc.finish().unwrap().out;
    assert_eq!(text, utilify_base45::encode(&data).as_bytes());
    let mut r = DecoderReader::new(Chunked {
        data: &text,
        chunk: 17,
    });
    let mut out = Vec::new();
    let mut buf = [0u8; 5];
    loop {
        let n = r.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    assert_eq!(out, data);
    assert_eq!(r.read(&mut buf).unwrap(), 0);
    assert_eq!(r.read(&mut []).unwrap(), 0);
}

#[test]
fn encoder_finish_and_drop() {
    let mut enc = EncoderWriter::new(Vec::new());
    enc.write_all(b"ietf!").unwrap();
    assert_eq!(enc.finish().unwrap(), b"QED8WEX0");
    // Finished: writing and finishing again fail.
    assert!(enc.write(b"x").is_err());
    assert!(enc.finish().is_err());
    assert!(enc.get_ref().is_none());

    // Dropping finishes on a best-effort basis.
    let mut out = Vec::new();
    {
        let mut enc = EncoderWriter::new(&mut out);
        enc.write_all(b"A").unwrap();
    }
    assert_eq!(out, b"K1");
    assert_eq!(utilify_base45::decode(&out).unwrap(), b"A");

    // Empty input.
    assert_eq!(EncoderWriter::new(Vec::new()).finish().unwrap(), b"");
}

/// An inner writer that fails, then succeeds: nothing is lost or repeated.
struct Flaky {
    out: Vec<u8>,
    calls: usize,
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        match self.calls % 3 {
            0 => Err(io::Error::new(io::ErrorKind::WouldBlock, "later")),
            1 => Err(io::Error::new(io::ErrorKind::Interrupted, "again")),
            _ => {
                let n = buf.len().min(5);
                self.out.extend_from_slice(&buf[..n]);
                Ok(n)
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn encoder_survives_inner_errors() {
    let data: Vec<u8> = (0..=255u8).cycle().take(3001).collect();
    let mut enc = EncoderWriter::new(Flaky {
        out: Vec::new(),
        calls: 0,
    });
    let mut rest = &data[..];
    while !rest.is_empty() {
        match enc.write(rest) {
            Ok(n) => rest = &rest[n..],
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
        }
    }
    let out = loop {
        match enc.finish() {
            Ok(w) => break w.out,
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
        }
    };
    assert_eq!(out, utilify_base45::encode(&data).as_bytes());
}

#[test]
fn writer_reports_write_zero() {
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut enc = EncoderWriter::new(Full);
    enc.write_all(b"AB").unwrap();
    assert_eq!(enc.flush().unwrap_err().kind(), io::ErrorKind::WriteZero);
}

#[test]
fn reader_passes_inner_errors_through() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::ConnectionReset, "gone"))
        }
    }
    let e = DecoderReader::new(Broken).read(&mut [0u8; 8]).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
}

#[test]
fn options_apply_to_streams() {
    let opts = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
    let mut r = DecoderReader::with_options(&b"%69 VD92\r\nEX0\n"[..], opts);
    assert_eq!(r.options(), &opts);
    let mut out = Vec::new();
    r.read_to_end(&mut out).unwrap();
    assert_eq!(out, b"Hello!!");
    assert!(r.get_ref().is_empty());
    let _ = r.get_mut();
    let _ = r.into_inner();
}

#[test]
fn adapters_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<EncoderWriter<Vec<u8>>>();
    check::<DecoderReader<&[u8]>>();
    check::<Error>();
    check::<Options>();
    check::<utilify_base45::Base45Display<'static>>();
}

/// The sync reader blocks only as long as its inner reader does: a
/// non-blocking inner reader's `WouldBlock` is passed through (no spinning),
/// and decoding resumes afterwards with its state intact.
#[test]
fn sync_reader_passes_would_block_through_mid_noise() {
    struct Bursty {
        bursts: Vec<Vec<u8>>,
        ready: bool,
    }
    impl Read for Bursty {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.ready = !self.ready;
            if !self.ready {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            if self.bursts.is_empty() {
                return Ok(0);
            }
            let b = self.bursts.remove(0);
            buf[..b.len()].copy_from_slice(&b);
            Ok(b.len())
        }
    }
    let opts = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
    let mut r = DecoderReader::with_options(
        Bursty {
            bursts: vec![
                vec![b'a'; 500],
                b"B".to_vec(),
                vec![b'~'; 500],
                b"B8".to_vec(),
            ],
            ready: true,
        },
        opts,
    );
    let mut out = Vec::new();
    let mut would_block = 0;
    let mut buf = [0u8; 16];
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => would_block += 1,
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(out, b"AB");
    assert!(would_block >= 4);
}

/// A sink that accepts at most 5 bytes per call and fails exactly once, on
/// write call number `fail_at`.
struct FailOnce {
    out: Vec<u8>,
    calls: usize,
    fail_at: usize,
    failed: bool,
}

impl Write for FailOnce {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls == self.fail_at {
            self.failed = true;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = buf.len().min(5);
        self.out.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Review round 2: an inner-writer error at any point, including during
/// `finish`, may be retried like `BufWriter`; the retry writes everything
/// still outstanding and `finish` returns `Ok` only when every byte has
/// been written, exactly once.
#[test]
fn retried_inner_errors_never_drop_or_repeat_output() {
    for len in [0usize, 1, 2, 7, 333, 3001] {
        let data: Vec<u8> = (0..len).map(|i| (i * 37) as u8).collect();
        let expected = utilify_base45::encode(&data);
        for fail_at in 1..=(expected.len() / 5 + 3) {
            let sink = FailOnce {
                out: Vec::new(),
                calls: 0,
                fail_at,
                failed: false,
            };
            let mut enc = EncoderWriter::new(sink);
            let mut errors = 0;
            let mut rest = &data[..];
            while !rest.is_empty() {
                match enc.write(rest) {
                    Ok(n) => rest = &rest[n..],
                    Err(e) => {
                        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
                        errors += 1;
                    }
                }
            }
            let sink = loop {
                match enc.finish() {
                    Ok(w) => break w,
                    Err(e) => {
                        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
                        errors += 1;
                    }
                }
            };
            assert_eq!(
                errors,
                usize::from(sink.failed),
                "len {len} fail_at {fail_at}"
            );
            assert_eq!(sink.out, expected.as_bytes(), "len {len} fail_at {fail_at}");
        }
    }
}

/// Decoding (codec) errors at the end of the input are sticky.
#[test]
fn final_codec_errors_are_sticky() {
    let mut r = DecoderReader::new(&b"BB8A"[..]);
    let mut buf = [0u8; 8];
    assert_eq!(r.read(&mut buf).unwrap(), 2);
    for _ in 0..3 {
        let e = r.read(&mut buf).unwrap_err();
        assert_eq!(
            (inner(&e).kind(), inner(&e).position()),
            (ErrorKind::DanglingSymbol, 3)
        );
    }
}
