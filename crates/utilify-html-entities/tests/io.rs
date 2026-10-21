//! The std::io adapters.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used)]

use std::io::{self, Read, Write};
use utilify_html_entities::{
    DecodeOptions, EncodeOptions, Error, ErrorKind, ParseErrorKind,
    io::{DecoderReader, DecoderWriter, EncoderReader, EncoderWriter},
};

fn inner(e: &io::Error) -> Error {
    *e.get_ref().unwrap().downcast_ref::<Error>().unwrap()
}

/// A writer that accepts one byte per call and fails with Interrupted every
/// other call.
#[derive(Default)]
struct Trickle {
    data: Vec<u8>,
    calls: usize,
}

impl Write for Trickle {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls % 2 == 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match buf.first() {
            Some(&b) => {
                self.data.push(b);
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn reader_errors() {
    let mut r = DecoderReader::new(&b"ok &amp; &bogus; more"[..], DecodeOptions::STRICT);
    let e = r.read_to_end(&mut Vec::new()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    let e = inner(&e);
    assert_eq!(
        e.kind(),
        ErrorKind::Parse(ParseErrorKind::UnknownNamedCharacterReference)
    );
    assert_eq!(e.position().unwrap().offset, 9);
    // The error sticks.
    assert!(r.read(&mut [0; 8]).is_err());

    let mut r = DecoderReader::new(&b"ok \xC3("[..], DecodeOptions::RECOVER);
    let e = r.read_to_end(&mut Vec::new()).unwrap_err();
    assert_eq!(inner(&e).kind(), ErrorKind::InvalidUtf8);
    assert_eq!(inner(&e).position().unwrap().offset, 3);
    // Ending inside a UTF-8 sequence.
    let mut r = EncoderReader::new(&b"ok \xE2\x98"[..], EncodeOptions::DEFAULT);
    let e = r.read_to_end(&mut Vec::new()).unwrap_err();
    assert_eq!(inner(&e).kind(), ErrorKind::InvalidUtf8);
    assert_eq!(r.read(&mut []).unwrap(), 0);
}

#[test]
fn writers() {
    let mut w = DecoderWriter::new(Trickle::default(), DecodeOptions::RECOVER);
    w.write_all(b"a &lt; b &am").unwrap();
    w.write_all(b"p").unwrap();
    w.flush().unwrap();
    // "&amp" may still become "&amp;..." or "&ampx": pending until finish.
    assert_eq!(w.get_ref().data, b"a < b ");
    w.finish().unwrap();
    assert_eq!(w.get_ref().data, b"a < b &");
    assert!(w.write(b"x").is_err());
    w.finish().unwrap();

    let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
    w.write_all(b"&amp").unwrap();
    let e = w.finish().unwrap_err();
    assert_eq!(
        inner(&e).kind(),
        ErrorKind::Parse(ParseErrorKind::MissingSemicolon)
    );
    // Finishing again reports the same error.
    assert_eq!(inner(&w.finish().unwrap_err()), inner(&e));

    let mut w = EncoderWriter::new(Trickle::default(), EncodeOptions::NAMED);
    for b in "<café>".bytes() {
        w.write_all(&[b]).unwrap();
    }
    w.finish().unwrap();
    assert_eq!(w.into_inner().data, b"&lt;caf&eacute;&gt;");

    let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::NAMED);
    w.write_all(b"\xC3").unwrap();
    assert_eq!(
        inner(&w.finish().unwrap_err()).kind(),
        ErrorKind::InvalidUtf8
    );
}

#[test]
fn large_writes_are_chunked() {
    let input = "&lt;é".repeat(10_000);
    let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
    let n = w.write(input.as_bytes()).unwrap();
    assert!(n <= 4096 && n > 0);
    w.write_all(&input.as_bytes()[n..]).unwrap();
    w.finish().unwrap();
    assert_eq!(w.into_inner(), "<é".repeat(10_000).as_bytes());
}

#[test]
fn from_error_for_io_error() {
    let e = utilify_html_entities::decode("&#0;").unwrap_err();
    let io: io::Error = e.into();
    assert_eq!(io.kind(), io::ErrorKind::InvalidData);
    assert_eq!(inner(&io), e);
}

#[test]
fn send_sync() {
    fn check<T: Send + Sync + 'static>() {}
    check::<Error>();
    check::<utilify_html_entities::ParseError>();
    check::<utilify_html_entities::StreamDecoder>();
    check::<utilify_html_entities::StreamEncoder>();
    check::<DecoderReader<std::fs::File>>();
    check::<DecoderWriter<Vec<u8>>>();
    check::<EncoderReader<std::fs::File>>();
    check::<EncoderWriter<Vec<u8>>>();
}

/// `Write::write` that returns `Err` has accepted none of that call's bytes.
#[test]
fn failed_write_accepts_nothing() {
    let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
    let e = w.write(b"accepted? &bogus;").unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    w.flush().unwrap();
    assert_eq!(w.get_ref(), b"");
    // The writer is still usable from the state before the failed call.
    w.write_all(b"ok &amp; ").unwrap();
    w.finish().unwrap();
    assert_eq!(w.get_ref(), b"ok & ");

    let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::DEFAULT);
    assert!(w.write(b"accepted? \xff").is_err());
    w.flush().unwrap();
    assert_eq!(w.get_ref(), b"");

    // A partial write: the first call accepts a prefix, the failing call
    // accepts nothing, and only the accepted prefix is ever written.
    let mut input = vec![b'x'; 5000];
    input.extend_from_slice(b"&bogus;");
    let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
    let n = w.write(&input).unwrap();
    assert_eq!(n, 4096);
    assert!(w.write(&input[n..]).is_err());
    assert!(w.write(&input[n..]).is_err());
    w.flush().unwrap();
    assert_eq!(w.get_ref().len(), 4096);
    // A split UTF-8 sequence carried from an accepted write survives a
    // rejected one.
    let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::ASCII_ONLY);
    w.write_all(b"\xC3").unwrap();
    assert!(w.write(b"(").is_err());
    w.write_all(b"\xA9").unwrap();
    w.finish().unwrap();
    assert_eq!(w.get_ref(), b"&#xe9;");
}

/// The reader side hands on the output before an error, then keeps
/// returning the error.
#[test]
fn reader_error_after_output() {
    let mut r = DecoderReader::new(&b"ok &lt; &bogus; more"[..], DecodeOptions::STRICT);
    let mut buf = [0u8; 64];
    // The stream decoder writes the text of an unknown name as it goes; the
    // error comes at the `;`.
    let n = r.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"ok < &bogus");
    let e = r.read(&mut buf).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    assert_eq!(inner(&r.read(&mut buf).unwrap_err()), inner(&e));
}

/// A failed finish keeps failing with the same error until `reset`.
#[test]
fn finish_failure_is_sticky() {
    use utilify_html_entities::{StreamDecoder, StreamEncoder};
    let mut d = StreamDecoder::new(DecodeOptions::STRICT);
    let mut out = String::new();
    d.push("&amp", &mut out).unwrap();
    let e = d.finish(&mut out).unwrap_err();
    assert_eq!(d.finish(&mut out), Err(e));
    assert_eq!(d.push("x", &mut out), Err(e));
    d.reset();
    d.push("&lt;", &mut out).unwrap();
    d.finish(&mut out).unwrap();
    assert_eq!(out, "<");

    let mut enc = StreamEncoder::new(EncodeOptions::DEFAULT);
    enc.push_bytes(b"\xE2\x98", &mut out).unwrap();
    let e = enc.finish(&mut out).unwrap_err();
    assert_eq!(enc.finish(&mut out), Err(e));
    enc.reset();
    enc.finish(&mut out).unwrap();
}

/// A sink that fails once: either its first `write` or its first `flush`.
#[derive(Default)]
struct FailOnce {
    fail_write: bool,
    fail_flush: bool,
    data: Vec<u8>,
    flushes: usize,
}

impl Write for FailOnce {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.fail_write {
            self.fail_write = false;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        if self.fail_flush {
            self.fail_flush = false;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

/// Wrapped-writer failures in `finish` can be retried; the retry writes all
/// pending output and flushes again. Codec errors stay sticky.
#[test]
fn finish_retries_inner_failures() {
    for (fail_write, fail_flush) in [(true, false), (false, true)] {
        let sink = || FailOnce {
            fail_write: false,
            fail_flush,
            ..Default::default()
        };
        // Decoder: "&amp" is only decoded at finish, so finish has output.
        let mut w = DecoderWriter::new(sink(), DecodeOptions::RECOVER);
        w.write_all(b"a &lt; b &amp").unwrap();
        w.get_mut().fail_write = fail_write;
        let e = w.finish().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        w.finish().unwrap();
        assert_eq!(w.get_ref().data, b"a < b &");
        assert_eq!(w.get_ref().flushes, if fail_flush { 2 } else { 1 });

        // Encoder: a sink failure inside `write` leaves that call's output
        // pending (the input is accepted); `finish` writes it, and a failed
        // flush is retried.
        let mut w = EncoderWriter::new(sink(), EncodeOptions::DEFAULT);
        w.get_mut().fail_write = fail_write;
        assert_eq!(w.write(b"<x>").unwrap(), 3);
        if fail_write {
            assert_eq!(w.get_ref().data, b"");
        }
        if fail_flush {
            assert_eq!(w.finish().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        }
        w.finish().unwrap();
        assert_eq!(w.get_ref().data, b"&lt;x&gt;");
        assert_eq!(w.get_ref().flushes, if fail_flush { 2 } else { 1 });
    }
    // Codec errors are sticky even though the sink is fine.
    let mut w = DecoderWriter::new(FailOnce::default(), DecodeOptions::STRICT);
    w.write_all(b"ok &amp").unwrap();
    let e = inner(&w.finish().unwrap_err());
    assert_eq!(inner(&w.finish().unwrap_err()), e);
    let mut w = EncoderWriter::new(FailOnce::default(), EncodeOptions::DEFAULT);
    w.write_all(b"ok \xC3").unwrap();
    let e = inner(&w.finish().unwrap_err());
    assert_eq!(inner(&w.finish().unwrap_err()), e);
}
