//! Streaming decoders (std::io, tokio, futures-io, tokio-util codecs)
//! agree with the slice decoders: same values, same consumed lengths,
//! same errors and offsets, whatever the chunking; they never read past
//! a value.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::io::Read;

use common::strategies::{amf0_value, amf3_value};
use proptest::prelude::*;
use utilify_amf::{DecodeOptions, EncodeOptions, ErrorKind, Result, amf0, amf3};

/// A reader that returns at most `chunk` bytes per call.
struct Trickle<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.chunk).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn opts() -> DecodeOptions {
    DecodeOptions::FLEX
}

fn check_amf0(bytes: &[u8], chunk: usize) {
    let slice = amf0::decode_prefix(bytes, &opts());
    let mut r = Trickle { data: bytes, chunk };
    let streamed = amf0::read_value(&mut r, &opts());
    match (slice, streamed) {
        (Ok((v, used)), Ok(Some(w))) => {
            assert_eq!(amf0::encode(&v).unwrap(), amf0::encode(&w).unwrap());
            assert_eq!(r.data.len(), bytes.len() - used, "read past the value");
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (Err(a), Ok(None)) => assert!(bytes.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
}

fn check_amf3(bytes: &[u8], chunk: usize) {
    let slice = amf3::decode_prefix(bytes, &opts());
    let mut r = Trickle { data: bytes, chunk };
    let streamed = amf3::read_value(&mut r, &opts());
    match (slice, streamed) {
        (Ok((v, used)), Ok(Some(w))) => {
            assert_eq!(amf3::encode(&v).unwrap(), amf3::encode(&w).unwrap());
            assert_eq!(r.data.len(), bytes.len() - used, "read past the value");
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (Err(a), Ok(None)) => assert!(bytes.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn readers_agree_on_valid_amf0(v in amf0_value(), chunk in 1usize..9, cut in any::<usize>()) {
        if let Ok(bytes) = amf0::encode(&v) {
            check_amf0(&bytes, chunk);
            // Truncated: the same error and offset.
            check_amf0(&bytes[..cut % (bytes.len() + 1)], chunk);
        }
    }

    #[test]
    fn readers_agree_on_valid_amf3(v in amf3_value(), chunk in 1usize..9, cut in any::<usize>()) {
        if let Ok(bytes) = amf3::encode(&v) {
            check_amf3(&bytes, chunk);
            check_amf3(&bytes[..cut % (bytes.len() + 1)], chunk);
        }
    }

    #[test]
    fn readers_agree_on_garbage(bytes in proptest::collection::vec(any::<u8>(), 0..48), chunk in 1usize..5) {
        check_amf0(&bytes, chunk);
        check_amf3(&bytes, chunk);
    }

    #[test]
    fn codec_agrees_in_any_chunking(v in amf3_value(), sizes in proptest::collection::vec(1usize..7, 1..64)) {
        use tokio_util::codec::Decoder;
        let Ok(one) = amf3::encode(&v) else { return Ok(()) };
        // Three values back to back, fed in pieces.
        let all = [one.as_slice(), &one, &one].concat();
        let mut codec = amf3::Codec::new(opts(), EncodeOptions::DEFAULT);
        let mut buf = bytes::BytesMut::new();
        let mut got = Vec::new();
        let mut rest: &[u8] = &all;
        let mut i = 0;
        while !rest.is_empty() {
            let n = sizes[i % sizes.len()].min(rest.len());
            buf.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            i += 1;
            while let Some(v) = codec.decode(&mut buf).unwrap() {
                got.push(v);
            }
        }
        prop_assert_eq!(codec.decode_eof(&mut buf).unwrap(), None);
        prop_assert_eq!(got.len(), 3);
        for g in &got {
            prop_assert_eq!(amf3::encode(g).unwrap(), one.clone());
        }
    }
}

#[test]
fn values_follow_each_other() {
    let mut bytes = amf0::encode(&amf0::Value::from("a")).unwrap();
    amf0::write_value(
        &mut bytes,
        &amf0::Value::Number(2.0),
        &EncodeOptions::DEFAULT,
    )
    .unwrap();
    let mut r = Trickle {
        data: &bytes,
        chunk: 1,
    };
    assert_eq!(
        amf0::read_value(&mut r, &opts()).unwrap(),
        Some(amf0::Value::from("a"))
    );
    assert_eq!(
        amf0::read_value(&mut r, &opts()).unwrap(),
        Some(amf0::Value::Number(2.0))
    );
    assert_eq!(amf0::read_value(&mut r, &opts()).unwrap(), None);
}

#[test]
fn huge_declared_lengths_do_not_allocate() {
    // A string claiming 2^28 - 1 bytes, with 3 actually present: the reader
    // fails at the end without reserving the declared size.
    // (With the default `max_value_bytes` such lengths are refused before
    // reading; lifted here to reach the end of the input.)
    let roomy = opts().max_value_bytes(usize::MAX);
    let bytes = [0x06, 0xFF, 0xFF, 0xFF, 0xFF, b'a', b'b', b'c'];
    let e = amf3::read_value(&mut &bytes[..], &roomy).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::UnexpectedEof);
    assert_eq!(e.offset(), Some(5));
    let e = amf0::read_value(&mut &[0x0C, 0xFF, 0xFF, 0xFF, 0xFF, b'x'][..], &roomy).unwrap_err();
    assert_eq!(e.offset(), Some(5));
    let e = amf3::read_value(&mut &bytes[..], &opts()).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::ValueSizeLimitExceeded { .. }));
}

#[test]
fn io_errors_are_reported() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("boom"))
        }
    }
    let e = amf3::read_value(&mut Broken, &opts()).unwrap_err();
    assert!(e.is_io());
    assert_eq!(e.kind(), &ErrorKind::Io(std::io::ErrorKind::Other));
}

fn sample() -> Vec<u8> {
    amf3::encode(&amf3::Value::from(vec![
        amf3::Value::from("x".repeat(20_000)),
        amf3::Value::from("x".repeat(20_000)),
        amf3::Value::Integer(5),
    ]))
    .unwrap()
}

#[test]
fn tokio_matches_sync() {
    tokio_test::block_on(async {
        let bytes = sample();
        let mut reader = amf3::tokio::Reader::new(bytes.as_slice(), &opts());
        let v = reader.read_value().await.unwrap().unwrap();
        assert_eq!(v, amf3::decode(&bytes).unwrap());
        assert!(reader.read_value().await.unwrap().is_none());
        let mut writer = amf3::tokio::Writer::new(Vec::new(), &EncodeOptions::DEFAULT);
        writer.write_value(&v).await.unwrap();
        writer.flush().await.unwrap();
        assert_eq!(writer.into_inner(), bytes);
        let e: Result<_> = amf0::tokio::Reader::new(&mut &[0x02, 0x00][..], &opts())
            .read_value()
            .await;
        assert_eq!(e.unwrap_err().kind(), &ErrorKind::UnexpectedEof);
    });
}

/// A futures-io reader that is pending every other poll and returns one
/// byte at a time.
struct Slow<'a> {
    data: &'a [u8],
    pending: bool,
}

impl futures_io::AsyncRead for Slow<'_> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut [u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.pending = !self.pending;
        if self.pending {
            cx.waker().wake_by_ref();
            return std::task::Poll::Pending;
        }
        let n = buf.len().min(1).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        std::task::Poll::Ready(Ok(n))
    }
}

#[test]
fn futures_io_matches_sync() {
    tokio_test::block_on(async {
        let bytes = amf0::encode(&amf0::Value::from(vec![
            amf0::Value::from("hello"),
            amf0::Value::AvmPlus(Box::new(amf3::Value::from("hello"))),
        ]))
        .unwrap();
        let mut r = Slow {
            data: &bytes,
            pending: false,
        };
        let v = amf0::futures_io::Reader::new(&mut r, &opts())
            .read_value()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(v, amf0::decode(&bytes).unwrap());
        let mut writer = amf0::futures_io::Writer::new(Vec::new(), &EncodeOptions::DEFAULT);
        writer.write_value(&v).await.unwrap();
        assert_eq!(writer.into_inner(), bytes);
    });
}
