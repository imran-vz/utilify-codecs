//! Streaming (std::io, tokio, futures-io, tokio-util codecs) agrees with
//! slice decoding: values, errors and offsets; limits are enforced before
//! reading.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::io::Read;

use utilify_cbor::io::{SequenceReader, SequenceWriter, read_value};
use utilify_cbor::{
    DecodeOptions, EncodeOptions, Encoder, Error, ErrorKind, Value, decode, diag, encode,
};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A reader returning at most `n` bytes per call, counting what it gave.
struct Trickle<'a> {
    data: &'a [u8],
    n: usize,
    given: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = self.n.min(buf.len()).min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        self.given += k;
        Ok(k)
    }
}

/// Reads all items of `input` with a sync reader in `n`-byte pieces.
fn read_all(input: &[u8], n: usize, opts: &DecodeOptions) -> Result<Vec<Value>, Error> {
    let mut r = SequenceReader::with_options(
        Trickle {
            data: input,
            n,
            given: 0,
        },
        opts.clone(),
    );
    let mut out = Vec::new();
    while let Some(v) = r.read_value()? {
        out.push(v);
    }
    Ok(out)
}

/// Slice and stream results agree; a stream may fail earlier with
/// `ItemTooLarge` where a head shows the item cannot fit the limit.
fn agree(slice: &Result<Vec<Value>, Error>, stream: &Result<Vec<Value>, Error>, what: &str) {
    match (slice, stream) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "{what}"),
        (Err(a), Err(b))
            if matches!(b.kind(), ErrorKind::ItemTooLarge { .. }) && a.offset() >= b.offset() => {}
        (Err(a), Err(b)) => assert_eq!(a, b, "{what}"),
        _ => panic!("{what}: {slice:?} vs {stream:?}"),
    }
}

/// Inputs: valid sequences and every kind of error, with the expected
/// slice result.
fn corpus() -> Vec<Vec<u8>> {
    let mut c: Vec<Vec<u8>> = [
        "",
        "00",
        "01 6161 f6",
        "9f 01 82 02 03 ff bf 6161 01 ff 5f 41aa 40 ff 7f 6161 ff",
        "c2 49 010000000000000000 d9d9f7 a0",
        "fb 3ff199999999999a f8 20",
        // Errors: truncated, malformed, invalid.
        "01 82 01",
        "01 ff",
        "01 1c",
        "01 5f 61 61 ff",
        "01 bf 01 ff",
        "01 f8 01",
        "01 a2 01 02 01 03",
        "01 c1 61 61",
        "01 62 c3 28",
        "01 5a ffffffff 00",
        "01 9a ffffffff 00",
        // Fuzz regression: an invalid key before a head that exceeds the
        // size limit is reported first.
        "92 b2 00 00 00 00 b2 59 a8a8",
        // Fuzz regression: a huge declared count, then a break.
        "00 00 0e bb bbbbbbbbbfd5f12b ff",
    ]
    .iter()
    .map(|h| hex(h))
    .collect();
    // Deep nesting beyond the limit.
    c.push([vec![0x81; 1100], vec![0x00]].concat());
    c
}

#[test]
fn sync_reader_agrees_with_slices() {
    for opts in [
        DecodeOptions::STRICT,
        DecodeOptions::LENIENT,
        DecodeOptions::DETERMINISTIC,
    ] {
        for input in corpus() {
            let want = opts.decode_sequence(&input);
            for n in [1, 2, 3, 7, 64, 1 << 20] {
                let got = read_all(&input, n, &opts);
                agree(&want, &got, &format!("{input:02x?} by {n}"));
            }
        }
    }
}

#[test]
fn readers_stop_at_item_boundaries() {
    let input = hex("82 01 02 6161 ff ff");
    let mut t = Trickle {
        data: &input,
        n: 1 << 20,
        given: 0,
    };
    let mut r = SequenceReader::new(&mut t);
    assert_eq!(r.read_value().unwrap().unwrap().to_string(), "[1, 2]");
    assert_eq!(r.offset(), 3);
    drop(r);
    // Nothing beyond the first item was read.
    assert_eq!(t.given, 3);
    // read_value requires the end of the stream.
    let e = read_value(&input[..5], &DecodeOptions::STRICT).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (&ErrorKind::TrailingData, Some(3)));
    assert_eq!(
        read_value(&input[..3], &DecodeOptions::STRICT).unwrap(),
        decode(&input[..3]).unwrap()
    );
    let e = read_value(&[][..], &DecodeOptions::STRICT).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::UnexpectedEof);
}

#[test]
fn offsets_are_stream_offsets() {
    let input = hex("01 02 a2 01 00 01 00");
    let e = read_all(&input, 1, &DecodeOptions::STRICT).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (&ErrorKind::DuplicateMapKey, Some(5))
    );
    assert_eq!(
        DecodeOptions::STRICT.decode_sequence(&input).unwrap_err(),
        e
    );
}

#[test]
fn hostile_lengths_fail_before_reading() {
    // A 4 GiB string head with 1 byte of payload: rejected without
    // waiting for (or allocating) the payload.
    let input = hex("5a ffffffff 00");
    let mut t = Trickle {
        data: &input,
        n: 1,
        given: 0,
    };
    let e = SequenceReader::new(&mut t).read_value().unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::ItemTooLarge {
            limit: utilify_cbor::DEFAULT_MAX_ITEM_SIZE
        }
    );
    assert_eq!(t.given, 5);
    // An invalid key before the oversized head is reported first, as by
    // the slice decoder (fuzz regression).
    let input = hex("92 b2 00 00 00 00 b2 59 a8a8");
    let small = DecodeOptions::STRICT.max_item_size(4096);
    let e = read_all(&input, 1, &small).unwrap_err();
    assert_eq!(e, small.decode(&input).unwrap_err());
    assert_eq!(
        (e.kind(), e.offset()),
        (&ErrorKind::DuplicateMapKey, Some(4))
    );
    // A smaller limit applies to the whole item.
    let e = read_all(
        &hex("83 63616263 00 00"),
        1,
        &DecodeOptions::STRICT.max_item_size(4),
    )
    .unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::ItemTooLarge { limit: 4 });
    assert_eq!(
        DecodeOptions::STRICT
            .max_item_size(4)
            .decode(&hex("83 63616263 00 00"))
            .unwrap_err()
            .kind(),
        &ErrorKind::ItemTooLarge { limit: 4 }
    );
}

#[test]
fn io_errors_are_kept() {
    struct Failing;
    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "gone",
            ))
        }
    }
    let e = SequenceReader::new(Failing).read_value().unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Io);
    assert_eq!(
        e.io_error().map(std::io::Error::kind),
        Some(std::io::ErrorKind::ConnectionReset)
    );
    assert!(std::error::Error::source(&e).is_some());
    let io: std::io::Error = e.into();
    assert_eq!(io.kind(), std::io::ErrorKind::ConnectionReset);
    let io: std::io::Error = decode(&[0x18]).unwrap_err().into();
    assert_eq!(io.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[test]
fn writer_and_encoder() {
    let values: Vec<Value> = [
        "1",
        "[_ 1, \"a\"]",
        "{\"k\": h'00'}",
        "-1.5",
        "2(h'010000000000000000')",
    ]
    .iter()
    .map(|d| diag::parse(d).unwrap())
    .collect();
    let mut w = SequenceWriter::new(Vec::new(), EncodeOptions::PREFERRED);
    for v in &values {
        w.write_value(v).unwrap();
    }
    w.flush().unwrap();
    let bytes = w.into_inner();
    assert_eq!(
        DecodeOptions::STRICT.decode_sequence(&bytes).unwrap(),
        values
    );
    let it: Vec<Value> = SequenceReader::new(&bytes[..])
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(it, values);

    // The low-level encoder writes the same bytes.
    let mut e = Encoder::new(Vec::new());
    e.unsigned(1).unwrap();
    e.begin_array()
        .unwrap()
        .int(1)
        .unwrap()
        .text("a")
        .unwrap()
        .end()
        .unwrap();
    e.map(1).unwrap().text("k").unwrap().bytes(&[0]).unwrap();
    e.float(-1.5).unwrap();
    e.int128(1 << 64).unwrap();
    assert_eq!(e.into_inner(), bytes);
    let mut e = Encoder::new(Vec::new());
    e.begin_text()
        .unwrap()
        .text("a")
        .unwrap()
        .text("b")
        .unwrap()
        .end()
        .unwrap();
    e.tag(1)
        .unwrap()
        .negative(0)
        .unwrap()
        .undefined()
        .unwrap()
        .null()
        .unwrap()
        .bool(true)
        .unwrap();
    e.simple(utilify_cbor::Simple::new(255).unwrap()).unwrap();
    e.bytes_header(1).unwrap().raw(&[7]).unwrap();
    assert_eq!(
        e.into_inner(),
        encode(&diag::parse("(_ \"a\", \"b\")").unwrap())
            .into_iter()
            .chain(hex("c1 20 f7 f6 f5 f8ff 4107"))
            .collect::<Vec<_>>()
    );
}

#[cfg(feature = "serde")]
#[test]
fn serde_over_streams() {
    let mut w = SequenceWriter::new(Vec::new(), EncodeOptions::DETERMINISTIC);
    w.serialize(&std::collections::HashMap::from([(2u8, "b"), (1, "a")]))
        .unwrap();
    w.serialize(&(1u8, true)).unwrap();
    let bytes = w.into_inner();
    assert_eq!(bytes, hex("a2 01 6161 02 6162 82 01 f5"));
    let mut r = SequenceReader::new(&bytes[..]);
    let m: std::collections::BTreeMap<u8, String> = r.deserialize().unwrap().unwrap();
    assert_eq!(m[&1], "a");
    assert_eq!(r.deserialize::<(u8, bool)>().unwrap(), Some((1, true)));
    assert_eq!(r.deserialize::<u8>().unwrap(), None);
    let e = utilify_cbor::from_reader::<u8, _>(&hex("01 02")[..]).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::TrailingData);
}

#[cfg(feature = "tokio")]
mod tokio_tests {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, ReadBuf};

    /// An async reader returning `n` bytes per poll, pending every other
    /// poll.
    struct Slow<'a> {
        data: &'a [u8],
        n: usize,
        flip: bool,
    }

    impl AsyncRead for Slow<'_> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.flip = !self.flip;
            if self.flip {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let k = self.n.min(buf.remaining()).min(self.data.len());
            let (head, tail) = self.data.split_at(k);
            buf.put_slice(head);
            self.data = tail;
            Poll::Ready(Ok(()))
        }
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    #[test]
    fn tokio_reader_agrees_with_slices() {
        rt().block_on(async {
            for input in corpus() {
                let opts = DecodeOptions::STRICT;
                let want = read_all(&input, 1 << 20, &opts);
                for n in [1, 3, 1 << 20] {
                    let mut r = utilify_cbor::tokio::SequenceReader::with_options(
                        Slow {
                            data: &input,
                            n,
                            flip: false,
                        },
                        opts.clone(),
                    );
                    let mut got = Vec::new();
                    let res = loop {
                        match r.read_value().await {
                            Ok(Some(v)) => got.push(v),
                            Ok(None) => break Ok(got),
                            Err(e) => break Err(e),
                        }
                    };
                    assert_eq!(res, want, "{input:02x?} by {n}");
                }
            }
        });
    }

    #[test]
    fn tokio_writer_and_duplex() {
        rt().block_on(async {
            let (a, b) = tokio::io::duplex(7);
            let writer = async move {
                let mut w = utilify_cbor::tokio::SequenceWriter::new(a, EncodeOptions::PREFERRED);
                for i in 0..100u64 {
                    w.write_value(&Value::from(vec![Value::from(i); i as usize]))
                        .await
                        .unwrap();
                }
                w.flush().await.unwrap();
            };
            let reader = async move {
                let mut r = utilify_cbor::tokio::SequenceReader::new(b);
                let mut n = 0u64;
                while let Some(v) = r.read_value().await.unwrap() {
                    assert_eq!(v.as_array().unwrap().len() as u64, n);
                    n += 1;
                }
                n
            };
            let ((), n) = tokio::join!(writer, reader);
            assert_eq!(n, 100);
            let v = utilify_cbor::tokio::read_value(&hex("820102")[..], &DecodeOptions::STRICT)
                .await
                .unwrap();
            assert_eq!(v.to_string(), "[1, 2]");
            let mut out = Vec::new();
            utilify_cbor::tokio::write_value(&mut out, &v, &EncodeOptions::PREFERRED)
                .await
                .unwrap();
            assert_eq!(out, hex("820102"));
        });
    }

    /// Dropping a read future part-way loses nothing.
    #[test]
    fn tokio_reads_are_cancel_safe() {
        rt().block_on(async {
            let input = hex("83 01 02 03 6161");
            let mut r = utilify_cbor::tokio::SequenceReader::new(Slow {
                data: &input,
                n: 1,
                flip: false,
            });
            let mut got = Vec::new();
            loop {
                let fut = r.read_value();
                tokio::pin!(fut);
                // Poll once, then drop.
                let polled = std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await;
                match polled {
                    Poll::Ready(Ok(Some(v))) => got.push(v),
                    Poll::Ready(Ok(None)) => break,
                    Poll::Ready(Err(e)) => panic!("{e}"),
                    Poll::Pending => {}
                }
            }
            assert_eq!(got, DecodeOptions::STRICT.decode_sequence(&input).unwrap());
        });
    }

    #[cfg(feature = "serde")]
    #[test]
    fn tokio_serde() {
        rt().block_on(async {
            let mut out = Vec::new();
            utilify_cbor::tokio::to_writer(&mut out, &("a", 1u8))
                .await
                .unwrap();
            let v: (String, u8) = utilify_cbor::tokio::from_reader(&out[..]).await.unwrap();
            assert_eq!(v, ("a".into(), 1));
        });
    }
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_reader_agrees_with_slices() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    rt.block_on(async {
        for input in corpus() {
            let want = read_all(&input, 1 << 20, &DecodeOptions::STRICT);
            let mut r =
                utilify_cbor::futures::SequenceReader::new(futures_util::io::Cursor::new(&input));
            let mut got = Vec::new();
            let res = loop {
                match r.read_value().await {
                    Ok(Some(v)) => got.push(v),
                    Ok(None) => break Ok(got),
                    Err(e) => break Err(e),
                }
            };
            assert_eq!(res, want, "{input:02x?}");
        }
        let mut w = utilify_cbor::futures::SequenceWriter::new(
            futures_util::io::Cursor::new(Vec::new()),
            EncodeOptions::PREFERRED,
        );
        w.write_value(&Value::from(1)).await.unwrap();
        w.flush().await.unwrap();
        assert_eq!(w.into_inner().into_inner(), [1]);
    });
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_agrees_with_slices_at_every_split() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder as _};
    use utilify_cbor::codec::CborCodec;

    for input in corpus() {
        let want = DecodeOptions::STRICT.decode_sequence(&input);
        for split in 0..=input.len().min(40) {
            let mut codec = CborCodec::new();
            let mut buf = BytesMut::new();
            let mut got = Vec::new();
            let mut res = Ok(());
            for piece in [&input[..split], &input[split..]] {
                buf.extend_from_slice(piece);
                loop {
                    match codec.decode(&mut buf) {
                        Ok(Some(v)) => got.push(v),
                        Ok(None) => break,
                        Err(e) => {
                            res = Err(e);
                            break;
                        }
                    }
                }
                if res.is_err() {
                    break;
                }
            }
            let res = res.and_then(|()| {
                loop {
                    match codec.decode_eof(&mut buf)? {
                        Some(v) => got.push(v),
                        None => break Ok(()),
                    }
                }
            });
            agree(
                &want,
                &res.map(|()| got),
                &format!("{input:02x?} split {split}"),
            );
        }
    }
    // Encoding.
    let mut codec = CborCodec::new();
    let mut buf = BytesMut::new();
    codec.encode(Value::from(1), &mut buf).unwrap();
    codec.encode(&Value::from("a"), &mut buf).unwrap();
    assert_eq!(&buf[..], hex("01 6161"));
}

#[cfg(all(feature = "tokio-util", feature = "serde"))]
#[test]
fn serde_codec() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder as _};
    use utilify_cbor::codec::SerdeCodec;

    let mut codec: SerdeCodec<(u8, String)> = SerdeCodec::new();
    let mut buf = BytesMut::new();
    codec.encode((1u8, "x"), &mut buf).unwrap();
    codec.encode((2u8, "y"), &mut buf).unwrap();
    assert_eq!(codec.decode(&mut buf).unwrap(), Some((1, "x".into())));
    assert_eq!(codec.decode(&mut buf).unwrap(), Some((2, "y".into())));
    assert_eq!(codec.decode_eof(&mut buf).unwrap(), None);
    buf.extend_from_slice(&hex("82 01"));
    assert_eq!(codec.decode(&mut buf).unwrap(), None);
    assert!(codec.decode_eof(&mut buf).unwrap_err().is_eof());
}
