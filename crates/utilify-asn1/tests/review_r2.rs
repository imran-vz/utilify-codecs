//! Regression tests for library review round 2.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use common::is_err;
use utilify_asn1::serde::{Implicit, from_slice};
use utilify_asn1::{
    DecodeOptions, EncodeOptions, Encoder, ErrorKind, IoOutput, StringType, Tag, parse,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

// Finding 1: a SEQUENCE OF element must consume input.
#[test]
fn seq_of_absent_elements_rejected() {
    let r = from_slice::<Vec<Implicit<Option<u8>, 0>>>(&[0x30, 3, 2, 1, 7]);
    assert!(is_err(&r, ErrorKind::InvalidValue, Some(2)));
    let r = from_slice::<Vec<utilify_asn1::serde::Explicit<Option<u8>, 0>>>(&[0x30, 3, 2, 1, 7]);
    assert!(is_err(&r, ErrorKind::InvalidValue, Some(2)));
    let ok = from_slice::<Vec<Implicit<Option<u8>, 0>>>(&[0x30, 3, 0x80, 1, 7]).unwrap();
    assert_eq!(ok, [Implicit(Some(7))]);
}

/// Accepts one byte, then fails once with WouldBlock, then accepts all.
struct Flaky {
    out: Vec<u8>,
    calls: usize,
    largest: usize,
}

impl std::io::Write for Flaky {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.calls += 1;
        self.largest = self.largest.max(b.len());
        match self.calls {
            1 => {
                self.out.push(b[0]);
                Ok(1)
            }
            2 => Err(std::io::ErrorKind::WouldBlock.into()),
            _ => {
                self.out.extend_from_slice(b);
                Ok(b.len())
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn flaky() -> Flaky {
    Flaky {
        out: Vec::new(),
        calls: 0,
        largest: 0,
    }
}

// Finding 2: output errors never lose or duplicate bytes.
#[test]
fn output_errors_retry_only_the_rest() {
    for opts in [EncodeOptions::der(), EncodeOptions::cer()] {
        // Top-level primitive, written straight through.
        let mut e = Encoder::with_output(IoOutput(flaky()), opts);
        e.integer(1).unwrap(); // accepted: 1 byte written, the rest pending
        e.integer(2).unwrap(); // the output works again: everything goes out
        e.integer(3).unwrap();
        let out = e.finish().unwrap().0.out;
        assert_eq!(out, [2, 1, 1, 2, 1, 2, 2, 1, 3]);
        // Inside a buffered element.
        let mut e = Encoder::with_output(IoOutput(flaky()), opts);
        e.sequence(|e| e.integer(257)).unwrap();
        assert!(e.close().is_ok());
        let out = e.into_output().0.out;
        let want = if opts.rules == utilify_asn1::Rules::Der {
            vec![0x30, 4, 2, 2, 1, 1]
        } else {
            vec![0x30, 0x80, 2, 2, 1, 1, 0, 0]
        };
        assert_eq!(out, want);
        // An error before anything is accepted: the call has no effect.
        struct Never;
        impl std::io::Write for Never {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut e = Encoder::with_output(IoOutput(Never), opts.max_buffered_len(8));
        e.integer(1).unwrap(); // held pending
        // Retries keep failing with the output's error, never Ok.
        assert!(is_err(&e.close(), ErrorKind::Io, None));
        assert!(is_err(&e.close(), ErrorKind::Io, None));
        // With the buffer full of pending bytes, new elements are refused.
        e.integer(2).unwrap();
        assert!(is_err(&e.octet_string(&[0; 16]), ErrorKind::Io, None));
    }
}

/// Yields `04 02`, then is pending until `ready`, then `05 00`.
struct Gate {
    step: u8,
    ready: bool,
}

impl tokio::io::AsyncRead for Gate {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match (self.step, self.ready) {
            (0, _) => {
                buf.put_slice(&[0x04, 0x02]);
                self.step = 1;
                Poll::Ready(Ok(()))
            }
            (1, false) => Poll::Pending,
            (1, true) => {
                buf.put_slice(&[0x05, 0x00]);
                self.step = 2;
                Poll::Ready(Ok(()))
            }
            _ => Poll::Ready(Ok(())),
        }
    }
}

impl futures_io::AsyncRead for Gate {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        match (self.step, self.ready) {
            (0, _) => {
                buf[..2].copy_from_slice(&[0x04, 0x02]);
                self.step = 1;
                Poll::Ready(Ok(2))
            }
            (1, false) => Poll::Pending,
            (1, true) => {
                buf[..2].copy_from_slice(&[0x05, 0x00]);
                self.step = 2;
                Poll::Ready(Ok(2))
            }
            _ => Poll::Ready(Ok(0)),
        }
    }
}

// Finding 3: read_element keeps its progress in the reader.
#[test]
fn async_read_element_is_cancel_safe() {
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut r = utilify_asn1::tokio::StreamReader::new(
        Gate {
            step: 0,
            ready: false,
        },
        &DecodeOptions::der(),
    );
    {
        let mut f = Box::pin(r.read_element());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    r.get_mut().ready = true;
    let mut f = Box::pin(r.read_element());
    let got = loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            break v;
        }
    };
    assert_eq!(got.unwrap().as_deref(), Some(&[0x04, 0x02, 0x05, 0x00][..]));
    drop(f);
    let mut r = utilify_asn1::futures::StreamReader::new(
        Gate {
            step: 0,
            ready: false,
        },
        &DecodeOptions::der(),
    );
    {
        let mut f = Box::pin(r.read_element());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    r.get_mut().ready = true;
    let mut f = Box::pin(r.read_element());
    let got = loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            break v;
        }
    };
    assert_eq!(got.unwrap().as_deref(), Some(&[0x04, 0x02, 0x05, 0x00][..]));
}

struct Interrupted(usize);

impl tokio::io::AsyncRead for Interrupted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.0 += 1;
        Poll::Ready(Err(std::io::ErrorKind::Interrupted.into()))
    }
}

impl futures_io::AsyncRead for Interrupted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        self.0 += 1;
        Poll::Ready(Err(std::io::ErrorKind::Interrupted.into()))
    }
}

// Finding 4: Interrupted reads are charged to the budget.
#[test]
fn interrupted_reads_yield() {
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut r = utilify_asn1::tokio::StreamReader::new(Interrupted(0), &DecodeOptions::der());
    {
        let mut f = Box::pin(r.next());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    assert!(r.get_ref().0 <= 300, "{}", r.get_ref().0);
    {
        let mut f = Box::pin(r.read_element());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    assert!(r.get_ref().0 <= 600, "{}", r.get_ref().0);
    let mut r = utilify_asn1::futures::StreamReader::new(Interrupted(0), &DecodeOptions::der());
    let mut f = Box::pin(r.next());
    assert!(f.as_mut().poll(&mut cx).is_pending());
    drop(f);
    assert!(r.get_ref().0 <= 300);
}

// Finding 5: the generic methods cannot produce invalid encodings.
#[test]
fn generic_methods_refuse_invalid_structures() {
    for opts in [
        EncodeOptions::der(),
        EncodeOptions::cer(),
        EncodeOptions::ber(),
    ] {
        let mut e = Encoder::new(opts);
        assert!(e.begin(Tag::universal(12, true)).is_err()); // UTF8String
        assert!(e.begin(Tag::OCTET_STRING).is_err());
        assert!(is_err(
            &e.explicit(Tag::context(0, true), |_| Ok(())),
            ErrorKind::InvalidInput,
            None
        ));
        e.null().unwrap();
        assert_eq!(e.finish().unwrap(), [5, 0]);
    }
    let mut e = Encoder::new(EncodeOptions::der());
    assert!(e.begin(Tag::SET).is_err());
    let mut e = Encoder::new(EncodeOptions::ber());
    e.begin(Tag::SET).unwrap();
    e.integer(2).unwrap();
    e.integer(1).unwrap();
    e.end().unwrap();
    assert_eq!(e.finish().unwrap(), [0x31, 6, 2, 1, 2, 2, 1, 1]);
    // Every output decodes under the same rules.
    let mut e = Encoder::new(EncodeOptions::cer());
    e.string(StringType::Utf8, &"é".repeat(600)).unwrap();
    let out = e.finish().unwrap();
    assert!(parse(&out, &DecodeOptions::cer()).is_ok());
}

// Finding 6: the codec does not grow the buffer from a claimed length.
#[test]
fn codec_does_not_reserve_from_header() {
    use tokio_util::codec::Decoder;
    let mut codec =
        utilify_asn1::codec::ElementCodec::new(DecodeOptions::der().max_element_len(8 << 20));
    let mut buf = bytes::BytesMut::with_capacity(1 << 20);
    buf.extend_from_slice(&[0x04, 0x83, 0x20, 0x00, 0x00]); // claims 2 MiB
    buf.extend_from_slice(&vec![0u8; (1 << 20) - 5]);
    let cap = buf.capacity();
    assert!(codec.decode(&mut buf).unwrap().is_none());
    assert_eq!(buf.capacity(), cap);
}

// Finding 7: invalid text is rejected before anything is allocated for it.
#[test]
fn bmp_encoder_validates_first() {
    let text = format!("\u{1F600}{}", "a".repeat(1 << 20));
    let (r, stats) = utilify_alloc_counter::measure(|| StringType::Bmp.encode(&text).map(|_| ()));
    assert!(r.is_err());
    assert!(stats.total < 4096, "{stats:?}");
    let text = format!("\u{1b}{}", "a".repeat(1 << 20));
    let (r, stats) =
        utilify_alloc_counter::measure(|| StringType::Universal.encode(&text).map(|_| ()));
    assert!(r.is_err());
    assert!(stats.total < 4096, "{stats:?}");
}

/// Records the largest write.
struct Sink {
    total: usize,
    largest: usize,
}

impl std::io::Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.total += b.len();
        self.largest = self.largest.max(b.len());
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// Finding 8: primitives and CER fragments stream through bounded buffers;
// buffered elements have a finite limit.
#[test]
fn encoder_streams_large_values() {
    let data = vec![7u8; 4 << 20];
    for opts in [
        EncodeOptions::der(),
        EncodeOptions::cer(),
        EncodeOptions::ber(),
    ] {
        let (sink, stats) = utilify_alloc_counter::measure(|| {
            let mut e = Encoder::with_output(
                IoOutput(Sink {
                    total: 0,
                    largest: 0,
                }),
                opts,
            );
            e.octet_string(&data).unwrap();
            e.finish().unwrap().0
        });
        assert!(sink.total > data.len());
        assert!(sink.largest <= 64 * 1024, "{opts:?} {}", sink.largest);
        assert!(stats.peak < 256 * 1024, "{opts:?} {stats:?}");
    }
    // CER structure streams too.
    let (_, stats) = utilify_alloc_counter::measure(|| {
        let mut e = Encoder::with_output(
            IoOutput(Sink {
                total: 0,
                largest: 0,
            }),
            EncodeOptions::cer(),
        );
        e.sequence(|e| e.octet_string(&data)).unwrap();
        e.finish().unwrap();
    });
    assert!(stats.peak < 256 * 1024, "{stats:?}");
    // DER constructed values are buffered within a finite limit.
    let mut e = Encoder::new(EncodeOptions::der().max_buffered_len(1 << 20));
    let r = e.sequence(|e| e.octet_string(&data));
    assert!(is_err(&r, ErrorKind::LengthLimit, None));
    assert_eq!(e.depth(), 0);
    e.null().unwrap();
    assert_eq!(e.finish().unwrap(), [5, 0]);
}

// Finding 9: the codec encoder applies the decoder's limit first.
#[test]
fn codec_encoder_checks_limit() {
    use tokio_util::codec::Encoder as _;
    let mut codec = utilify_asn1::codec::ElementCodec::new(DecodeOptions::der().max_element_len(2));
    let mut dst = bytes::BytesMut::new();
    assert!(is_err(
        &codec.encode(&[4u8, 1, 0][..], &mut dst),
        ErrorKind::LengthLimit,
        None
    ));
    assert!(dst.is_empty());
    codec.encode(&[5u8, 0][..], &mut dst).unwrap();
    assert_eq!(&dst[..], [5, 0]);
}
