//! Streaming readers (sync, tokio, futures-io) and the tokio-util codec agree
//! with the slice reader, in bounded memory.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::io::Read;

use common::{decode_hex, is_err};
use utilify_asn1::{DecodeOptions, ErrorKind, Event, Reader, StreamReader, read_element};

/// One byte per `read` call.
struct Trickle<'a>(&'a [u8]);

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match (self.0.split_first(), buf.first_mut()) {
            (Some((&b, rest)), Some(slot)) => {
                *slot = b;
                self.0 = rest;
                Ok(1)
            }
            _ => Ok(0),
        }
    }
}

/// Events as comparable values; chunks are merged into one primitive.
#[derive(Debug, PartialEq)]
enum Ev {
    Start(u64),
    End(u64),
    Prim(u64, Vec<u8>),
}

fn slice_events(input: &[u8], opts: &DecodeOptions) -> Result<Vec<Ev>, ErrorKind> {
    let mut r = Reader::new(input, opts);
    let mut out = Vec::new();
    loop {
        match r.next() {
            Ok(None) => return Ok(out),
            Ok(Some(e)) => out.push(conv(e, &mut None)),
            Err(e) => return Err(e.kind()),
        }
    }
}

fn conv(e: Event<'_>, acc: &mut Option<(u64, Vec<u8>)>) -> Ev {
    match e {
        Event::Start(h) => Ev::Start(h.offset),
        Event::End(h) => Ev::End(h.offset),
        Event::Primitive(h, c) => Ev::Prim(h.offset, c.to_vec()),
        Event::PrimitiveEnd(h) => Ev::Prim(h.offset, acc.take().map(|a| a.1).unwrap_or_default()),
        _ => unreachable!(),
    }
}

fn stream_events<R: Read>(r: R, opts: &DecodeOptions) -> Result<Vec<Ev>, ErrorKind> {
    let mut r = StreamReader::new(r, opts);
    let mut out = Vec::new();
    let mut acc: Option<(u64, Vec<u8>)> = None;
    loop {
        match r.next() {
            Ok(None) => return Ok(out),
            Ok(Some(Event::PrimitiveStart(h))) => acc = Some((h.offset, Vec::new())),
            Ok(Some(Event::Chunk(c))) => acc.as_mut().unwrap().1.extend_from_slice(c),
            Ok(Some(e)) => out.push(conv(e, &mut acc)),
            Err(e) => return Err(e.kind()),
        }
    }
}

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openssl");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

#[test]
fn stream_matches_slice_on_real_files() {
    for (name, bytes) in fixtures() {
        for opts in [DecodeOptions::ber(), DecodeOptions::der()] {
            let want = slice_events(&bytes, &opts);
            assert_eq!(stream_events(&bytes[..], &opts), want, "{name}");
            assert_eq!(
                stream_events(Trickle(&bytes), &opts),
                want,
                "{name} trickle"
            );
            // Tiny buffer limit: long contents arrive in chunks, same events.
            let small = opts.max_buffered_len(16);
            let got = stream_events(Trickle(&bytes), &small);
            match &want {
                Ok(_) => {
                    // Validated types longer than 16 bytes (OIDs, strings)
                    // are a length-limit error; otherwise the same.
                    assert!(got == want || got == Err(ErrorKind::LengthLimit), "{name}");
                }
                Err(_) => assert!(got.is_err(), "{name}"),
            }
        }
    }
}

#[test]
fn chunked_octet_string() {
    let mut der = decode_hex("04 82 10 00").unwrap();
    der.extend((0..4096u32).map(|i| i as u8));
    let opts = DecodeOptions::der().max_buffered_len(100);
    let mut r = StreamReader::new(Trickle(&der), &opts);
    let mut got = Vec::new();
    let mut chunks = 0;
    while let Some(e) = r.next().unwrap() {
        if let Event::Chunk(c) = e {
            got.extend_from_slice(c);
            chunks += 1;
        }
    }
    assert_eq!(got, &der[4..]);
    assert!(chunks > 1);
    // A validated type longer than the limit is rejected.
    let mut s = decode_hex("0C 82 01 00").unwrap();
    s.extend(std::iter::repeat_n(b'a', 256));
    assert_eq!(stream_events(&s[..], &opts), Err(ErrorKind::LengthLimit));
}

#[test]
fn chunked_bit_string_checks_padding() {
    // DER: the unused bits of the last octet must be zero (11.2.1), checked
    // at the end of a chunked BIT STRING.
    let mut der = decode_hex("03 82 01 01 03").unwrap();
    der.extend(std::iter::repeat_n(0u8, 255));
    der.push(0x01);
    let opts = DecodeOptions::der().max_buffered_len(10);
    assert_eq!(stream_events(&der[..], &opts), Err(ErrorKind::NotCanonical));
    assert_eq!(slice_events(&der, &opts), Err(ErrorKind::NotCanonical));
    let last = der.len() - 1;
    der[last] = 0x08;
    assert!(stream_events(&der[..], &opts).is_ok());
}

#[test]
fn set_retention_is_bounded() {
    // DER SET OF with two big components: the order check retains the
    // previous component, bounded by max_buffered_len.
    // previous component, bounded by max_buffered_len (each component
    // here is 404 bytes, over the 300-byte limit).
    let mut comp = decode_hex("04 82 01 90").unwrap();
    comp.extend(std::iter::repeat_n(0u8, 400));
    let mut body = comp.clone();
    body.extend(&comp);
    let mut der = decode_hex("31 82").unwrap();
    der.extend((body.len() as u16).to_be_bytes());
    der.extend(&body);
    assert!(stream_events(&der[..], &DecodeOptions::der()).is_ok());
    assert_eq!(
        stream_events(Trickle(&der), &DecodeOptions::der().max_buffered_len(300)),
        Err(ErrorKind::LengthLimit)
    );
    // BER does not check the order and retains nothing.
    assert!(stream_events(Trickle(&der), &DecodeOptions::ber().max_buffered_len(300)).is_ok());
}

#[test]
fn read_element_stops_at_the_element() {
    let data = decode_hex("30 80 02 01 05 00 00 05 00").unwrap();
    let mut r = Trickle(&data);
    let one = read_element(&mut r, &DecodeOptions::ber())
        .unwrap()
        .unwrap();
    assert_eq!(one, &data[..7]);
    assert_eq!(r.0, &data[7..]);
    let two = read_element(&mut r, &DecodeOptions::ber())
        .unwrap()
        .unwrap();
    assert_eq!(two, [5, 0]);
    assert_eq!(read_element(&mut r, &DecodeOptions::ber()).unwrap(), None);
    // Limit.
    let opts = DecodeOptions::ber().max_element_len(4);
    let mut r = &data[..];
    assert!(is_err(
        &read_element(&mut r, &opts),
        ErrorKind::LengthLimit,
        None
    ));
    // Truncated input.
    let mut r = &data[..5];
    assert!(is_err(
        &read_element(&mut r, &DecodeOptions::ber()),
        ErrorKind::UnexpectedEnd,
        None
    ));
}

#[test]
fn io_errors_are_wrapped() {
    struct Fail;
    impl Read for Fail {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "gone"))
        }
    }
    let mut r = StreamReader::new(Fail, &DecodeOptions::der());
    let e = r.next().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io);
    assert!(std::error::Error::source(&e).is_some());
    let io: std::io::Error = e.into();
    assert_eq!(io.kind(), std::io::ErrorKind::BrokenPipe);
}

#[test]
fn deep_stream_on_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let levels = 100;
            let mut v = Vec::new();
            v.extend(std::iter::repeat_n([0x30u8, 0x80], levels).flatten());
            v.extend([5, 0]);
            v.extend(std::iter::repeat_n([0u8, 0], levels).flatten());
            assert!(stream_events(Trickle(&v), &DecodeOptions::ber()).is_ok());
            v.splice(0..0, [0x30, 0x80]);
            v.extend([0, 0]);
            assert_eq!(
                stream_events(&v[..], &DecodeOptions::ber()),
                Err(ErrorKind::DepthLimit)
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(feature = "tokio")]
#[test]
fn tokio_reader_matches() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (name, bytes) in fixtures() {
        let want = slice_events(&bytes, &DecodeOptions::ber());
        let got = rt.block_on(async {
            let mut r = utilify_asn1::tokio::StreamReader::new(&bytes[..], &DecodeOptions::ber());
            let mut out = Vec::new();
            loop {
                match r.next().await {
                    Ok(None) => return Ok(out),
                    Ok(Some(e)) => out.push(conv(e, &mut None)),
                    Err(e) => return Err(e.kind()),
                }
            }
        });
        assert_eq!(got, want, "{name}");
        let one = rt.block_on(async {
            let mut r = utilify_asn1::tokio::StreamReader::new(&bytes[..], &DecodeOptions::ber());
            r.read_element().await
        });
        assert_eq!(one.unwrap().as_deref(), Some(&bytes[..]), "{name}");
    }
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_reader_matches() {
    for (name, bytes) in fixtures() {
        let want = slice_events(&bytes, &DecodeOptions::ber());
        let got = futures_util::FutureExt::now_or_never(async {
            let cursor = futures_util::io::Cursor::new(&bytes[..]);
            let mut r = utilify_asn1::futures::StreamReader::new(cursor, &DecodeOptions::ber());
            let mut out = Vec::new();
            loop {
                match r.next().await {
                    Ok(None) => return Ok(out),
                    Ok(Some(e)) => out.push(conv(e, &mut None)),
                    Err(e) => return Err(e.kind()),
                }
            }
        })
        .unwrap();
        assert_eq!(got, want, "{name}");
    }
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_frames_split_anywhere() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_asn1::codec::ElementCodec;
    let mut all = Vec::new();
    let files = fixtures();
    for (_, b) in &files {
        all.extend_from_slice(b);
    }
    for step in [1usize, 7, 4096] {
        let mut codec = ElementCodec::new(DecodeOptions::ber());
        let mut buf = BytesMut::new();
        let mut frames = Vec::new();
        for chunk in all.chunks(step) {
            buf.extend_from_slice(chunk);
            while let Some(f) = codec.decode(&mut buf).unwrap() {
                frames.push(f);
            }
        }
        assert!(codec.decode_eof(&mut buf).unwrap().is_none());
        assert_eq!(frames.len(), files.len(), "step {step}");
        for (f, (_, b)) in frames.iter().zip(&files) {
            assert_eq!(&f[..], &b[..]);
        }
    }
    let mut codec = ElementCodec::new(DecodeOptions::der());
    let mut dst = BytesMut::new();
    codec.encode(&[5u8, 0][..], &mut dst).unwrap();
    assert!(codec.encode(&[5u8, 0, 5, 0][..], &mut dst).is_err());
    assert_eq!(&dst[..], [5, 0]);
    // Truncated at EOF.
    let mut buf = BytesMut::from(&[0x30u8, 0x03, 0x02][..]);
    assert!(codec.decode(&mut buf).unwrap().is_none());
    assert!(codec.decode_eof(&mut buf).is_err());
    // Frame limit.
    let mut codec = ElementCodec::new(DecodeOptions::der().max_element_len(8));
    let mut buf = BytesMut::from(&[0x04u8, 0x20][..]);
    assert!(is_err(
        &codec.decode(&mut buf),
        ErrorKind::LengthLimit,
        None
    ));
}
