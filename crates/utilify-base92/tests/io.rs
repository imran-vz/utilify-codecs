//! The `std::io` adapters: short and failing I/O, finishing, sticky errors.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, Read, Write};

use utilify_base92::{DecoderReader, EncoderWriter, Error, ErrorKind, Options, encode};

/// A writer that accepts at most `max` bytes per call, and fails with
/// `Interrupted` every other call and with a hard error on demand.
struct Flaky {
    out: Vec<u8>,
    max: usize,
    calls: usize,
    fail: bool,
    flushed: usize,
}

impl Flaky {
    fn new(max: usize) -> Self {
        Self {
            out: Vec::new(),
            max,
            calls: 0,
            fail: false,
            flushed: 0,
        }
    }
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.fail {
            return Err(io::Error::other("disk full"));
        }
        if self.calls % 2 == 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(self.max);
        self.out.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushed += 1;
        Ok(())
    }
}

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + i / 13) as u8).collect()
}

#[test]
fn encoder_with_short_and_interrupted_writes() {
    let input = data(10_000);
    let mut enc = EncoderWriter::new(Flaky::new(3));
    enc.write_all(&input).unwrap();
    enc.flush().unwrap();
    let inner = enc.finish().unwrap();
    assert_eq!(inner.out, encode(&input).into_bytes());
    assert!(inner.flushed >= 2);
}

#[test]
fn encoder_errors_are_retryable() {
    let mut enc = EncoderWriter::new(Flaky::new(1000));
    enc.write_all(b"hello ").unwrap();
    enc.get_mut().unwrap().fail = true;
    // The first write only buffers; the next one must drain and fails.
    let err = enc
        .write_all(b"world")
        .and_then(|()| enc.flush())
        .unwrap_err();
    assert_eq!(err.to_string(), "disk full");
    assert!(enc.finish().is_err());
    enc.get_mut().unwrap().fail = false;
    let out = enc.finish().unwrap().out;
    // Nothing lost or duplicated, whatever had been accepted.
    let text = String::from_utf8(out).unwrap();
    assert!(
        text == "Fc_$aOTdKnsM*k" || text == encode(b"hello "),
        "{text}"
    );
}

#[test]
fn encoder_write_zero_is_an_error() {
    struct Zero;
    impl Write for Zero {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut enc = EncoderWriter::new(Zero);
    enc.write_all(b"abc").unwrap();
    assert_eq!(enc.flush().unwrap_err().kind(), io::ErrorKind::WriteZero);
}

#[test]
fn encoder_finish_and_drop() {
    let mut out = Vec::new();
    {
        let mut enc = EncoderWriter::new(&mut out);
        enc.write_all(b"hello world").unwrap();
        // Dropped without finish: finished on drop.
    }
    assert_eq!(out, b"Fc_$aOTdKnsM*k");

    let mut enc = EncoderWriter::new(Vec::new());
    assert_eq!(enc.finish().unwrap(), b"~");
    assert!(enc.get_ref().is_none());
    assert!(enc.write(b"x").is_err());
    assert!(enc.flush().is_err());
    assert!(enc.finish().is_err());

    let enc = EncoderWriter::with_options(Vec::new(), Options::SPEC.empty_marker(false));
    let mut enc = enc;
    assert_eq!(enc.write(b"").unwrap(), 0);
    assert_eq!(enc.finish().unwrap(), b"");
    assert!(format!("{enc:?}").contains("EncoderWriter"));
}

/// A reader that returns `Interrupted` before each chunk of `size` bytes.
struct Slow<'a> {
    data: &'a [u8],
    size: usize,
    interrupt: bool,
}

impl Read for Slow<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.interrupt = !self.interrupt;
        if self.interrupt {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = self.size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

#[test]
fn decoder_with_slow_reader() {
    let input = data(5000);
    let text = encode(&input);
    for size in [1, 2, 3, 15, 16, 17, 1000, 5000] {
        let r = Slow {
            data: text.as_bytes(),
            size,
            interrupt: false,
        };
        let mut out = Vec::new();
        DecoderReader::new(r).read_to_end(&mut out).unwrap();
        assert_eq!(out, input, "chunk {size}");
    }
}

fn inner_error(e: &io::Error) -> Error {
    *e.get_ref().unwrap().downcast_ref::<Error>().unwrap()
}

#[test]
fn decoder_errors() {
    // Bytes before the error are delivered, then the error, repeatedly.
    let mut r = DecoderReader::new(&b"Fc_$aOTdKnsM*l"[..]);
    let mut out = Vec::new();
    let err = r.read_to_end(&mut out).unwrap_err();
    assert_eq!(out, b"hello world");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    let e = inner_error(&err);
    assert_eq!((e.kind(), e.position()), (ErrorKind::NonZeroPadding, 12));
    let again = r.read(&mut [0; 4]).unwrap_err();
    assert_eq!(inner_error(&again), e);

    let mut r = DecoderReader::new(&b"Fc_$ aO"[..]);
    let err = r.read_to_end(&mut Vec::new()).unwrap_err();
    assert_eq!(
        inner_error(&err).kind(),
        ErrorKind::InvalidCharacter { byte: b' ' }
    );

    // Inner I/O errors pass through.
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("unplugged"))
        }
    }
    let err = DecoderReader::new(Broken).read(&mut [0; 8]).unwrap_err();
    assert_eq!(err.to_string(), "unplugged");
}

#[test]
fn decoder_options_and_accessors() {
    let mut r = DecoderReader::with_options(&b"D-\n"[..], Options::LENIENT);
    let mut out = Vec::new();
    r.read_to_end(&mut out).unwrap();
    assert_eq!(out, b"a");
    assert_eq!(r.read(&mut [0; 4]).unwrap(), 0);
    assert_eq!(r.read(&mut []).unwrap(), 0);
    assert!(r.get_ref().is_empty());
    let _ = r.get_mut();
    assert!(format!("{r:?}").contains("DecoderReader"));
    let _inner: &[u8] = r.into_inner();

    let mut out = Vec::new();
    DecoderReader::new(&b"~"[..]).read_to_end(&mut out).unwrap();
    DecoderReader::new(&b""[..]).read_to_end(&mut out).unwrap();
    assert!(out.is_empty());
}

#[test]
fn error_converts_to_io_error() {
    let e = utilify_base92::decode("}}").unwrap_err();
    let io: io::Error = e.into();
    assert_eq!(io.kind(), io::ErrorKind::InvalidData);
    assert_eq!(io.to_string(), e.to_string());
    let small = utilify_base92::encode_to_slice(b"a", &mut [], Options::SPEC).unwrap_err();
    assert_eq!(io::Error::from(small).kind(), io::ErrorKind::InvalidInput);
}

/// A long stream through both adapters, crossing many buffer boundaries.
#[test]
fn long_stream_round_trip() {
    /// `.0` bytes left; byte `k` of the stream is a function of `k` alone.
    struct Source(u64);
    impl Read for Source {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.0 as usize);
            for b in &mut buf[..n] {
                *b = (self.0.wrapping_mul(0x9e37_79b9) >> 7) as u8;
                self.0 -= 1;
            }
            Ok(n)
        }
    }
    let total = 8u64 << 20;
    let mut enc = EncoderWriter::new(Vec::new());
    io::copy(&mut Source(total), &mut enc).unwrap();
    let text = enc.finish().unwrap();
    assert_eq!(
        text,
        encode(&{
            let mut all = Vec::new();
            Source(total).read_to_end(&mut all).unwrap();
            all
        })
        .into_bytes()
    );
    let mut r = DecoderReader::new(text.as_slice());
    let mut want = Source(total);
    let (mut buf, mut expect) = ([0u8; 8191], [0u8; 8191]);
    let mut count = 0u64;
    loop {
        let n = r.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        want.read_exact(&mut expect[..n]).unwrap();
        assert_eq!(buf[..n], expect[..n]);
        count += n as u64;
    }
    assert_eq!(count, total);
}

/// Fails exactly once, at the `fail_at`-th write call or at the first flush.
struct OneShot {
    out: Vec<u8>,
    calls: usize,
    fail_at: usize,
    fail_flush: bool,
    flushes: usize,
    max: usize,
}

impl Write for OneShot {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls == self.fail_at {
            return Err(io::Error::other("once-write"));
        }
        let n = buf.len().min(self.max);
        self.out.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fail_flush {
            self.fail_flush = false;
            return Err(io::Error::other("once-flush"));
        }
        self.flushes += 1;
        Ok(())
    }
}

/// Inner-writer failures during `finish` are retryable, and a retry that
/// succeeds has written every byte and flushed.
#[test]
fn finish_retries_write_everything() {
    let input = data(3000);
    let want = encode(&input).into_bytes();
    for max in [1, 7, 4096] {
        for fail_at in 1..40 {
            for fail_flush in [false, true] {
                let sink = OneShot {
                    out: Vec::new(),
                    calls: 0,
                    fail_at,
                    fail_flush,
                    flushes: 0,
                    max,
                };
                let mut enc = EncoderWriter::new(sink);
                let mut rest = input.as_slice();
                let mut errors = 0;
                while !rest.is_empty() {
                    match enc.write(rest) {
                        Ok(n) => rest = &rest[n..],
                        Err(e) => {
                            assert_eq!(e.to_string(), "once-write");
                            errors += 1;
                        }
                    }
                }
                let sink = loop {
                    match enc.finish() {
                        Ok(sink) => break sink,
                        Err(e) => {
                            assert!(e.to_string().starts_with("once-"), "{e}");
                            errors += 1;
                            assert!(errors <= 2);
                        }
                    }
                };
                assert_eq!(sink.out, want, "max {max} fail_at {fail_at}");
                assert_eq!(sink.flushes, 1);
            }
        }
    }
}
