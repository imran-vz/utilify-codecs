//! Streaming: sync readers, the tokio-util codec and the async mirrors.
//! Every reader must consume exactly one object, report stream offsets and
//! respect `max_message_len` before buffering.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::io::{self, Read};

use utilify_msgpack::{
    DecodeErrorKind, DecodeOptions, Extension, Timestamp, Value, ValueReader, decode_from_reader,
    encode,
};

/// A reader that returns at most `n` bytes per call and counts calls.
struct Trickle<'a> {
    data: &'a [u8],
    n: usize,
    reads: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        let k = buf.len().min(self.n).min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        Ok(k)
    }
}

fn sample() -> Vec<Value> {
    let mut m = utilify_msgpack::Map::new();
    m.push(Value::from("k"), Value::Binary(vec![7; 300]));
    m.push(
        Value::from(1),
        Value::from(vec![Value::Nil, Value::from(-1.5)]),
    );
    vec![
        Value::Nil,
        Value::from(u64::MAX),
        Value::from("x".repeat(70_000)),
        Value::Map(m),
        Value::Extension(Extension::new(3, vec![1; 17])),
        Value::Timestamp(Timestamp::new(-5, 1).unwrap()),
        Value::from(Vec::<Value>::new()),
    ]
}

fn stream_bytes() -> Vec<u8> {
    sample().iter().flat_map(|v| encode(v).unwrap()).collect()
}

#[test]
fn reads_each_object_exactly() {
    let bytes = stream_bytes();
    for n in [1, 2, 3, 7, 1000, usize::MAX] {
        let mut r = ValueReader::new(Trickle {
            data: &bytes,
            n,
            reads: 0,
        });
        let mut got = Vec::new();
        while let Some(v) = r.read_value().unwrap() {
            got.push(v);
        }
        assert_eq!(got, sample(), "chunk {n}");
        assert_eq!(r.position(), bytes.len());
    }
    // One object at a time, leaving the rest unread.
    let mut input = &bytes[..];
    for v in sample() {
        assert_eq!(decode_from_reader(&mut input).unwrap(), v);
    }
    assert!(input.is_empty());
    assert_eq!(
        decode_from_reader(&mut input).unwrap_err().kind(),
        DecodeErrorKind::UnexpectedEnd
    );
    // As an iterator.
    let values: Vec<Value> = ValueReader::new(&bytes[..]).map(Result::unwrap).collect();
    assert_eq!(values, sample());
}

#[test]
fn errors_carry_stream_offsets() {
    let mut bytes = encode(&Value::from("abc")).unwrap(); // 4 bytes
    bytes.extend([0x92, 0x01, 0xc1]);
    let mut r = ValueReader::new(&bytes[..]);
    assert!(r.next().unwrap().is_ok());
    let e = r.next().unwrap().unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::ReservedMarker, Some(6))
    );
    assert!(r.next().is_none(), "fused after an error");

    // Truncated: the offset of the object the input ended inside.
    let bytes = [0x01, 0x92, 0xc4, 0x05, 0x01];
    let mut r = ValueReader::new(&bytes[..]);
    assert_eq!(r.read_value().unwrap(), Some(Value::from(1)));
    let e = r.read_value().unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::UnexpectedEnd, Some(2))
    );

    // Decoder errors inside a framed message, shifted too.
    let bytes = [0xc0, 0xa1, 0xff];
    let mut r = ValueReader::new(&bytes[..]);
    r.read_value().unwrap();
    let e = r.read_value().unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::InvalidUtf8, Some(2))
    );

    // I/O errors are wrapped with the position.
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("boom"))
        }
    }
    let e = decode_from_reader(&mut Broken).unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::Io);
    assert_eq!(e.io_error().unwrap().to_string(), "boom");
    assert!(std::error::Error::source(&e).is_some());
    assert_eq!(io::Error::from(e).kind(), io::ErrorKind::Other);
}

#[test]
fn message_limit_applies_before_reading() {
    // A bin 32 header declaring 4 GiB: rejected without reading on.
    let bytes = [0xc6, 0xff, 0xff, 0xff, 0xff, 0x00];
    let mut t = Trickle {
        data: &bytes,
        n: usize::MAX,
        reads: 0,
    };
    let opts = DecodeOptions::new().max_message_len(1 << 20);
    let e = opts.decode_from_reader(&mut t).unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit: 1 << 20 });
    assert_eq!(t.data, [0x00], "only the header was read");
    // Many small objects add up too.
    let mut big = vec![0xdc, 0xff, 0xff];
    big.extend([0xc0; 0xffff]);
    let e = DecodeOptions::new()
        .max_message_len(1000)
        .decode_from_reader(&mut &big[..])
        .unwrap_err();
    assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit: 1000 });
    // The default is finite.
    assert_eq!(
        DecodeOptions::new().message_len_limit(),
        utilify_msgpack::DEFAULT_MAX_MESSAGE_LEN
    );
}

#[test]
fn large_declared_lengths_grow_with_the_data() {
    // A str 32 declaring 2^32-1 bytes followed by 10: the reader allocates
    // for what arrives, then reports the truncation.
    let mut bytes = vec![0xdb, 0xff, 0xff, 0xff, 0xff];
    bytes.extend([b'a'; 10]);
    let opts = DecodeOptions::new().max_message_len(usize::MAX);
    let e = opts.decode_from_reader(&mut &bytes[..]).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (DecodeErrorKind::UnexpectedEnd, Some(0))
    );
}

#[cfg(feature = "tokio-util")]
mod codec {
    use super::*;
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_msgpack::codec::ValueCodec;

    /// The sample holds a 70 KB string: beyond the default frame limit.
    fn big() -> ValueCodec {
        ValueCodec::with_options(DecodeOptions::new(), Default::default())
    }

    #[test]
    fn every_split_point() {
        let bytes = stream_bytes();
        // Splits at every byte for the small objects; the 70 KB string
        // makes a full sweep slow, so step through it.
        let mut cut = 0;
        while cut <= bytes.len() {
            let mut codec = big();
            let mut buf = BytesMut::from(&bytes[..cut]);
            let mut got = Vec::new();
            while let Some(v) = codec.decode(&mut buf).unwrap() {
                got.push(v);
            }
            buf.extend_from_slice(&bytes[cut..]);
            while let Some(v) = codec.decode(&mut buf).unwrap() {
                got.push(v);
            }
            assert_eq!(codec.decode_eof(&mut buf).unwrap(), None);
            assert_eq!(got, sample(), "cut {cut}");
            cut += if cut < 20 || cut + 400 > bytes.len() {
                1
            } else {
                997
            };
        }
    }

    #[test]
    fn byte_at_a_time_is_linear() {
        // 20 000 small objects in one array, fed one byte per call.
        let v = Value::from(vec![Value::from(1); 20_000]);
        let bytes = encode(&v).unwrap();
        let mut codec = ValueCodec::new();
        let mut buf = BytesMut::new();
        let mut out = None;
        for &b in &bytes {
            buf.extend_from_slice(&[b]);
            if let Some(v) = codec.decode(&mut buf).unwrap() {
                out = Some(v);
            }
        }
        assert_eq!(out, Some(v));
    }

    #[test]
    fn errors_and_limits() {
        let mut codec = ValueCodec::new();
        let mut buf = BytesMut::from(&[0xc0, 0x92, 0x01][..]);
        assert_eq!(codec.decode(&mut buf).unwrap(), Some(Value::Nil));
        assert_eq!(codec.decode(&mut buf).unwrap(), None);
        let e = codec.decode_eof(&mut buf).unwrap_err();
        assert_eq!(
            (e.kind(), e.offset()),
            (DecodeErrorKind::UnexpectedEnd, Some(3))
        );

        let mut codec = ValueCodec::with_options(
            DecodeOptions::new().max_message_len(100),
            Default::default(),
        );
        let mut buf = BytesMut::from(&[0xc5, 0x10, 0x00][..]);
        let e = codec.decode(&mut buf).unwrap_err();
        assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit: 100 });
        assert!(
            buf.capacity() < 4096,
            "nothing reserved for the declared length"
        );

        let mut codec = ValueCodec::new();
        let mut buf = BytesMut::from(&[0x01, 0xa1, 0xff][..]);
        codec.decode(&mut buf).unwrap();
        let e = codec.decode(&mut buf).unwrap_err();
        assert_eq!(
            (e.kind(), e.offset()),
            (DecodeErrorKind::InvalidUtf8, Some(2))
        );
    }

    #[test]
    fn encoder() {
        let mut codec = big();
        let mut buf = BytesMut::new();
        for v in sample() {
            codec.encode(&v, &mut buf).unwrap();
        }
        assert_eq!(&buf[..], &stream_bytes()[..]);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_codec() {
        use utilify_msgpack::codec::SerdeCodec;
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct Msg {
            id: u32,
            body: String,
        }
        let mut codec = SerdeCodec::<Msg>::new();
        let mut buf = BytesMut::new();
        for id in 0..3 {
            codec
                .encode(
                    &Msg {
                        id,
                        body: "x".repeat(id as usize),
                    },
                    &mut buf,
                )
                .unwrap();
        }
        for id in 0..3 {
            assert_eq!(codec.decode(&mut buf).unwrap().unwrap().id, id);
        }
        assert_eq!(codec.decode_eof(&mut buf).unwrap(), None);
        let mut buf = BytesMut::from(&b"\x81\xa2id\xa1x"[..]);
        let e = codec.decode(&mut buf).unwrap_err();
        assert_eq!(e.kind(), DecodeErrorKind::Custom);
    }

    #[cfg(feature = "tokio")]
    #[test]
    fn framed_read() {
        use futures_util::StreamExt;
        use tokio_util::codec::FramedRead;
        let bytes = stream_bytes();
        let got: Vec<Value> = tokio_test::block_on(async {
            FramedRead::new(&bytes[..], big())
                .map(Result::unwrap)
                .collect()
                .await
        });
        assert_eq!(got, sample());
    }
}

#[cfg(feature = "tokio")]
mod tokio_io {
    use super::*;
    use utilify_msgpack::tokio as mp;

    #[test]
    fn mirrors_the_sync_api() {
        tokio_test::block_on(async {
            let mut out = Vec::new();
            for v in sample() {
                mp::encode_to_writer(&mut out, &v).await.unwrap();
            }
            assert_eq!(out, stream_bytes());
            // A reader yielding 3 bytes at a time.
            let (client, mut server) = tokio::io::duplex(3);
            let writer = async move {
                tokio::io::AsyncWriteExt::write_all(&mut server, &out)
                    .await
                    .unwrap();
            };
            let reader = async move {
                let mut r = mp::ValueReader::new(client);
                let mut got = Vec::new();
                while let Some(v) = r.read_value().await.unwrap() {
                    got.push(v);
                }
                got
            };
            let ((), got) = tokio::join!(writer, reader);
            assert_eq!(got, sample());

            let mut input: &[u8] = &[0x92, 0x01, 0xc1];
            let e = mp::decode_from_reader(&mut input).await.unwrap_err();
            assert_eq!(
                (e.kind(), e.offset()),
                (DecodeErrorKind::ReservedMarker, Some(2))
            );
            let opts = DecodeOptions::new().max_message_len(10);
            let mut input: &[u8] = &[0xc6, 0, 0, 1, 0];
            let e = mp::decode_from_reader_with(&mut input, &opts)
                .await
                .unwrap_err();
            assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit: 10 });
        });
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde() {
        tokio_test::block_on(async {
            let mut out = Vec::new();
            mp::to_writer(&mut out, &(1u8, "a")).await.unwrap();
            out.push(0xc3);
            let mut input = &out[..];
            let v: (u8, String) = mp::from_reader(&mut input).await.unwrap();
            assert_eq!(v, (1, "a".to_string()));
            assert_eq!(input, [0xc3]);
        });
    }
}

#[cfg(feature = "futures-io")]
mod futures {
    use super::*;
    use utilify_msgpack::futures_io as mp;

    #[test]
    fn mirrors_the_sync_api() {
        tokio_test::block_on(async {
            let mut out = Vec::new();
            for v in sample() {
                mp::encode_to_writer(&mut out, &v).await.unwrap();
            }
            assert_eq!(out, stream_bytes());
            let mut r = mp::ValueReader::new(&out[..]);
            let mut got = Vec::new();
            while let Some(v) = r.read_value().await.unwrap() {
                got.push(v);
            }
            assert_eq!(got, sample());
            assert_eq!(r.position(), out.len());
            let mut input: &[u8] = &[0x01, 0x02];
            assert_eq!(
                mp::decode_from_reader(&mut input).await.unwrap(),
                Value::from(1)
            );
            assert_eq!(input, [0x02]);
        });
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde() {
        tokio_test::block_on(async {
            let mut out = Vec::new();
            mp::to_writer(&mut out, &[1u8, 2]).await.unwrap();
            let v: Vec<u8> = mp::from_reader(&mut &out[..]).await.unwrap();
            assert_eq!(v, [1, 2]);
        });
    }
}
