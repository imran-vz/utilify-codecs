//! tokio and futures-io readers and writers, and `FramedRead`/`FramedWrite`
//! with the codecs.
#![cfg(all(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::{hex, ko};
use utilify_tlv::ber::{self, BerOptions, Tag};
use utilify_tlv::fixed::{self, FixedOptions};
use utilify_tlv::{ErrorKind, Field};

fn tag(raw: u32) -> Tag {
    Tag::from_raw(raw).unwrap()
}

fn sample() -> Vec<u8> {
    hex("00 70 07 5A 01 11 9F 36 01 05 00 9F 02 06 00 00 00 00 01 00 00")
}

mod tokio_io {
    use super::*;
    use futures_util::FutureExt;
    use tokio::io::AsyncWriteExt;
    use utilify_tlv::tokio::{BerReader, FixedReader, write_ber, write_fixed};

    #[test]
    fn reads_like_the_sync_reader_with_any_chunking() {
        let data = sample();
        let want = common::read_stream(&data, &BerOptions::EMV).unwrap();
        for chunk in [1, 2, 5, 64] {
            let mut mock = tokio_test::io::Builder::new();
            for part in data.chunks(chunk) {
                mock.read(part);
            }
            let mut reader = BerReader::new(mock.build(), &BerOptions::EMV);
            let got = tokio_test::block_on(async {
                let mut out = Vec::new();
                while let Some(rec) = reader.read_record().await.unwrap() {
                    out.push(rec);
                }
                out
            });
            assert_eq!(got, want);
            assert_eq!(reader.position(), data.len() as u64);
        }
    }

    #[test]
    fn errors_match_the_slice_parser() {
        for (data, opts) in [
            ("70 04 5A 03 11 22 33", BerOptions::EMV),
            ("5A 82 01", BerOptions::EMV),
            ("9F 02 01 00", BerOptions::STRICT),
        ] {
            let data = hex(data);
            let want = ber::parse(&data, &opts).unwrap_err();
            let got = tokio_test::block_on(async {
                let mut reader = BerReader::new(&data[..], &opts);
                loop {
                    match reader.read_record().await {
                        Ok(Some(_)) => {}
                        Ok(None) => panic!("no error"),
                        Err(e) => break e,
                    }
                }
            });
            assert_eq!(got, want);
        }
        let err = tokio_test::block_on(async {
            let mock = tokio_test::io::Builder::new()
                .read(&[0x5A])
                .read_error(std::io::Error::other("link down"))
                .build();
            BerReader::new(mock, &BerOptions::EMV)
                .read_record()
                .await
                .unwrap_err()
        });
        assert_eq!(err.kind(), ErrorKind::Io(std::io::ErrorKind::Other));
        assert_eq!(err.offset(), Some(1));
    }

    #[test]
    fn read_record_is_cancel_safe() {
        tokio_test::block_on(async {
            let (mut tx, rx) = tokio::io::duplex(64);
            let mut reader = BerReader::new(rx, &BerOptions::EMV);
            tx.write_all(&hex("70 07 5A 01")).await.unwrap();
            // Polled once: consumes the 4 bytes, then would wait; dropped.
            assert!(reader.read_record().now_or_never().is_none());
            assert_eq!(reader.position(), 4);
            tx.write_all(&hex("11 9F 36 01 05")).await.unwrap();
            drop(tx);
            let rec = reader.read_record().await.unwrap().unwrap();
            assert_eq!(rec.to_vec(), hex("70 07 5A 01 11 9F 36 01 05"));
            assert!(reader.read_record().await.unwrap().is_none());
        });
    }

    #[test]
    fn writers_and_fixed_reader() {
        tokio_test::block_on(async {
            let mut out = Vec::new();
            write_ber(&mut out, tag(0x9F02), &[0, 0, 0, 0, 1, 0], &BerOptions::EMV)
                .await
                .unwrap();
            assert_eq!(out, hex("9F 02 06 00 00 00 00 01 00"));
            let opts = FixedOptions::new(1, 2);
            let mut out = Vec::new();
            write_fixed(&mut out, 3, b"abc", &opts).await.unwrap();
            write_fixed(&mut out, 4, b"", &opts).await.unwrap();
            assert!(write_fixed(&mut out, 256, b"", &opts).await.is_err());
            let mut reader = FixedReader::new(&out[..], &opts);
            let a = reader.read_record().await.unwrap().unwrap();
            let b = reader.read_record().await.unwrap().unwrap();
            assert_eq!(
                (a.tag, a.value.as_slice(), b.tag, b.offset),
                (3, &b"abc"[..], 4, 6)
            );
            assert!(reader.read_record().await.unwrap().is_none());
            let err = FixedReader::new(&out[..4], &opts)
                .read_record()
                .await
                .unwrap_err();
            assert_eq!(
                ko(err),
                (
                    ErrorKind::TruncatedValue {
                        length: 3,
                        available: 1
                    },
                    Some(0)
                )
            );
            let mut reader = FixedReader::new(&out[..2], &opts);
            assert_eq!(
                ko(reader.read_record().await.unwrap_err()),
                (
                    ErrorKind::UnexpectedEnd {
                        field: Field::Length
                    },
                    Some(2)
                )
            );
            assert!(reader.get_ref().is_empty());
            let _ = reader.get_mut();
            let _ = reader.into_inner();
        });
    }

    #[test]
    fn writer_reports_write_zero() {
        struct Full;
        impl tokio::io::AsyncWrite for Full {
            fn poll_write(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                _: &[u8],
            ) -> std::task::Poll<std::io::Result<usize>> {
                std::task::Poll::Ready(Ok(0))
            }
            fn poll_flush(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Ok(()))
            }
            fn poll_shutdown(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Ok(()))
            }
        }
        let err =
            tokio_test::block_on(write_ber(Full, tag(0x5A), &[1], &BerOptions::EMV)).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Io(std::io::ErrorKind::WriteZero));
    }

    fn assert_send<T: Send>(_: &T) {}

    #[test]
    fn futures_are_send() {
        let mut reader = BerReader::new(&[][..], &BerOptions::EMV);
        assert_send(&reader.read_record());
        assert_send(&write_ber(Vec::new(), tag(0x5A), &[], &BerOptions::EMV));
    }
}

mod futures_io {
    use super::*;
    use utilify_tlv::futures_io::{BerReader, FixedReader, write_ber, write_fixed};

    #[test]
    fn reads_and_writes() {
        let data = sample();
        let want = common::read_stream(&data, &BerOptions::EMV).unwrap();
        tokio_test::block_on(async {
            let mut reader = BerReader::new(futures_util::io::Cursor::new(&data), &BerOptions::EMV);
            let mut got = Vec::new();
            while let Some(rec) = reader.read_record().await.unwrap() {
                got.push(rec);
            }
            assert_eq!(got, want);
            assert_eq!(reader.position(), data.len() as u64);

            let mut out = futures_util::io::Cursor::new(Vec::new());
            for r in &got {
                write_ber(&mut out, r.tag, &r.value, &BerOptions::EMV)
                    .await
                    .unwrap();
            }
            let again = ber::parse(out.get_ref(), &BerOptions::EMV).unwrap();
            assert_eq!(common::root_records(&again).len(), got.len());

            let opts = FixedOptions::new(2, 1).length_includes_header(true);
            let mut out = futures_util::io::Cursor::new(Vec::new());
            write_fixed(&mut out, 0x0A0B, b"xy", &opts).await.unwrap();
            assert_eq!(out.get_ref(), &[0x0A, 0x0B, 5, b'x', b'y']);
            let bytes = out.into_inner();
            let mut reader = FixedReader::new(futures_util::io::Cursor::new(&bytes), &opts);
            assert_eq!(
                reader.read_record().await.unwrap(),
                Some(fixed::Record::new(0x0A0B, b"xy".to_vec()))
            );
            assert!(reader.read_record().await.unwrap().is_none());
            let err = BerReader::new(futures_util::io::Cursor::new(&data[..5]), &BerOptions::EMV)
                .read_record()
                .await
                .unwrap_err();
            assert!(matches!(
                err.kind(),
                ErrorKind::TruncatedValue {
                    length: 7,
                    available: 2
                }
            ));
        });
    }
}

mod framed {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_util::codec::{FramedRead, FramedWrite};
    use utilify_tlv::codec::{BerCodec, FixedCodec};

    #[test]
    fn framed_read_and_write() {
        tokio_test::block_on(async {
            let data = sample();
            let mut mock = tokio_test::io::Builder::new();
            for part in data.chunks(3) {
                mock.read(part);
            }
            let mut stream = FramedRead::new(mock.build(), BerCodec::new(&BerOptions::EMV));
            let mut got = Vec::new();
            while let Some(rec) = stream.next().await {
                got.push(rec.unwrap().map_value(|b| b.to_vec()));
            }
            assert_eq!(got, common::read_stream(&data, &BerOptions::EMV).unwrap());

            let mut sink = FramedWrite::new(Vec::new(), BerCodec::new(&BerOptions::EMV));
            for r in &got {
                sink.send(r.clone()).await.unwrap();
            }
            let out = sink.into_inner();
            assert_eq!(
                out,
                hex("70 07 5A 01 11 9F 36 01 05 9F 02 06 00 00 00 00 01 00")
            );

            // A truncated stream ends with the positioned error.
            let mut stream = FramedRead::new(&data[..8], BerCodec::new(&BerOptions::EMV));
            let err = stream.next().await.unwrap().unwrap_err();
            assert!(matches!(
                err.kind(),
                ErrorKind::TruncatedValue {
                    length: 7,
                    available: 5
                }
            ));
            assert_eq!(err.offset(), Some(1));

            let opts = FixedOptions::new(1, 1);
            let mut sink = FramedWrite::new(Vec::new(), FixedCodec::new(&opts));
            sink.send((1u64, vec![1, 2])).await.unwrap();
            let out = sink.into_inner();
            let mut stream = FramedRead::new(&out[..], FixedCodec::new(&opts));
            let rec = stream.next().await.unwrap().unwrap();
            assert_eq!((rec.tag, &rec.value[..]), (1, &[1, 2][..]));
            assert!(stream.next().await.is_none());
        });
    }
}

mod cooperative {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    #[test]
    fn padding_runs_yield_to_the_executor() {
        // 100 000 bytes of always-ready padding and no record.
        let data = vec![0u8; 100_000];
        let mut reader = utilify_tlv::tokio::BerReader::new(&data[..], &BerOptions::EMV);
        let mut fut = pin!(reader.read_record());
        let mut cx = Context::from_waker(Waker::noop());
        let mut pending = 0;
        let result = loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Pending => pending += 1,
                Poll::Ready(r) => break r,
            }
        };
        assert!(result.unwrap().is_none());
        assert!(pending >= 100_000 / 128 - 1, "{pending}");

        let mut reader = utilify_tlv::futures_io::BerReader::new(
            futures_util::io::Cursor::new(&data),
            &BerOptions::EMV,
        );
        let mut fut = pin!(reader.read_record());
        let mut pending = 0;
        let result = loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Pending => pending += 1,
                Poll::Ready(r) => break r,
            }
        };
        assert!(result.unwrap().is_none());
        assert!(pending > 100);
    }
}

mod round2 {
    use super::*;
    use futures_util::StreamExt;
    use std::future::Future;
    use std::pin::{Pin, pin};
    use std::task::{Context, Poll, Waker};
    use tokio_util::codec::{Decoder, FramedRead};
    use utilify_tlv::codec::{BerCodec, DEFAULT_MAX_PADDING_RUN};

    /// Always-ready reader of endless padding, counting reads.
    struct Zeros(usize);

    impl tokio::io::AsyncRead for Zeros {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.0 += 1;
            let n = buf.remaining().min(16);
            buf.put_slice(&[0; 16][..n]);
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn framed_read_padding_is_bounded() {
        let mut framed = FramedRead::new(Zeros(0), BerCodec::new(&BerOptions::EMV));
        let err = tokio_test::block_on(framed.next()).unwrap().unwrap_err();
        assert_eq!(
            ko(err.clone()),
            (
                ErrorKind::PaddingLimit {
                    limit: DEFAULT_MAX_PADDING_RUN
                },
                Some(DEFAULT_MAX_PADDING_RUN as u64)
            )
        );
        assert!(framed.get_ref().0 <= DEFAULT_MAX_PADDING_RUN / 16 + 2);
        // A smaller limit, and padding between records resets the run.
        let mut codec = BerCodec::new(&BerOptions::EMV).max_padding_run(4);
        let mut buf = bytes::BytesMut::from(&hex("00 00 00 5A 00 00 00 00 00 5A 00")[..]);
        assert!(codec.decode(&mut buf).unwrap().is_some());
        assert!(codec.decode(&mut buf).unwrap().is_some());
        assert!(codec.decode(&mut buf).unwrap().is_none());
        let mut buf2 = bytes::BytesMut::from(&hex("00 00 00 00 00")[..]);
        let err = codec.decode(&mut buf2).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::PaddingLimit { limit: 4 });
        // Errors are sticky.
        let mut fresh = bytes::BytesMut::from(&hex("5A 00")[..]);
        assert_eq!(codec.decode(&mut fresh).unwrap_err(), err);
        assert_eq!(codec.decode_eof(&mut fresh).unwrap_err(), err);
        assert_eq!(fresh.len(), 2);
        let mut fc = utilify_tlv::codec::FixedCodec::new(&FixedOptions::new(1, 1));
        let mut b = bytes::BytesMut::from(&[1u8, 5, 0][..]);
        let e = fc.decode_eof(&mut b).unwrap_err();
        let mut b = bytes::BytesMut::from(&[1u8, 0][..]);
        assert_eq!(fc.decode(&mut b).unwrap_err(), e);
    }

    /// Always-ready writer that is interrupted `left` times.
    struct Interrupting(usize, Vec<u8>);

    impl tokio::io::AsyncWrite for Interrupting {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if self.0 > 0 {
                self.0 -= 1;
                return Poll::Ready(Err(std::io::ErrorKind::Interrupted.into()));
            }
            self.1.extend_from_slice(b);
            Poll::Ready(Ok(b.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn writers_yield_on_endless_interrupts() {
        let mut w = Interrupting(10_000, Vec::new());
        let pending = {
            let opts = BerOptions::EMV;
            let mut fut = pin!(utilify_tlv::tokio::write_ber(
                &mut w,
                tag(0x5A),
                &[1],
                &opts
            ));
            let mut cx = Context::from_waker(Waker::noop());
            let mut pending = 0;
            let r = loop {
                match fut.as_mut().poll(&mut cx) {
                    Poll::Pending => pending += 1,
                    Poll::Ready(r) => break r,
                }
            };
            r.unwrap();
            pending
        };
        assert!(pending >= 10_000 / 128 - 1, "{pending}");
        assert_eq!(w.1, [0x5A, 0x01, 0x01]);
    }

    /// Always-ready writer accepting one byte per call, counting calls.
    struct OneByteWriter(std::rc::Rc<std::cell::Cell<usize>>, Vec<u8>);

    impl tokio::io::AsyncWrite for OneByteWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.0.set(self.0.get() + 1);
            self.1.push(b[0]);
            Poll::Ready(Ok(1))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn write_budget_is_shared_by_header_and_value() {
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut w = OneByteWriter(calls.clone(), Vec::new());
        let value = [7u8; 1000];
        let opts = BerOptions::STRICT;
        let mut most_per_poll = 0;
        {
            let mut fut = pin!(utilify_tlv::tokio::write_ber(
                &mut w,
                tag(0x04),
                &value,
                &opts
            ));
            let mut cx = Context::from_waker(Waker::noop());
            loop {
                let before = calls.get();
                let r = fut.as_mut().poll(&mut cx);
                most_per_poll = most_per_poll.max(calls.get() - before);
                if let Poll::Ready(r) = r {
                    r.unwrap();
                    break;
                }
            }
        }
        assert_eq!(w.1.len(), 1004);
        assert!(most_per_poll <= 128, "{most_per_poll}");
    }

    #[test]
    fn padding_scan_stops_after_the_allowance() {
        let mut codec = BerCodec::new(&BerOptions::EMV).max_padding_run(10);
        let mut buf = bytes::BytesMut::from(&vec![0u8; 1 << 20][..]);
        let err = codec.decode(&mut buf).unwrap_err();
        assert_eq!(ko(err), (ErrorKind::PaddingLimit { limit: 10 }, Some(10)));
        assert_eq!(buf.len(), (1 << 20) - 10);
    }
}
