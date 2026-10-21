//! Work and allocation per poll and per call (LIBRARY_STANDARD §3):
//! frame writers encode as the sink accepts, never a whole frame at once;
//! `CobsCodec` bounds its delimiter search, skipped empty frames and
//! discarded input per call.

#![cfg(all(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::io;
use std::pin::{Pin, pin};
use std::task::{Context, Poll};

use bytes::BytesMut;
use tokio_util::codec::Decoder as _;
use utilify_alloc_counter::{Counting, measure};
use utilify_cobs::{CobsCodec, ErrorKind, FrameReader, Options, encode_with};

#[global_allocator]
static A: Counting = Counting;

/// The write buffer: about 8 KiB of encoded output.
const WRITE_BUF: usize = 9 * 1024;

const BIG: usize = 8 << 20;

fn cx() -> Context<'static> {
    Context::from_waker(futures_util::task::noop_waker_ref())
}

fn wire(payload: &[u8]) -> Vec<u8> {
    encode_with(payload, &Options::STANDARD.delimiter(true))
}

/// Accepts up to `chunk` bytes per call, or nothing (`Pending`) when
/// `pending`. Counts calls.
struct Sink {
    chunk: usize,
    pending: bool,
    calls: usize,
    out: Vec<u8>,
}

impl Sink {
    fn new(chunk: usize) -> Self {
        Self {
            chunk,
            pending: false,
            calls: 0,
            out: Vec::new(),
        }
    }

    fn write(&mut self, b: &[u8]) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.pending {
            return Poll::Pending;
        }
        let n = b.len().min(self.chunk);
        self.out.extend_from_slice(&b[..n]);
        Poll::Ready(Ok(n))
    }
}

impl ::tokio::io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl ::futures_io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

macro_rules! writer_tests {
    ($module:ident) => {
        mod $module {
            use super::*;
            use utilify_cobs::$module::FrameWriter;

            /// A pending sink: the first poll encodes one small piece, not
            /// the 8 MiB frame.
            #[test]
            fn first_poll_encodes_one_piece() {
                let payload = vec![1u8; BIG];
                let opts = Options::STANDARD.max_frame_len(BIG);
                let mut sink = Sink::new(usize::MAX);
                sink.pending = true;
                let mut w = FrameWriter::new(sink, opts);
                {
                    let mut fut = pin!(w.write_frame(&payload));
                    let (r, stats) = measure(|| fut.as_mut().poll(&mut cx()));
                    assert!(r.is_pending());
                    assert!(stats.total <= WRITE_BUF, "{stats:?}");
                }
                assert!(w.pending().len() <= WRITE_BUF);
                assert!(w.has_pending());
            }

            /// A sink that takes everything: every poll stays within the
            /// byte budget and allocates nothing after the write buffer.
            #[test]
            fn every_poll_is_bounded() {
                let payload: Vec<u8> = (0..BIG).map(|i| (i % 251) as u8).collect();
                let opts = Options::STANDARD.max_frame_len(BIG);
                let expect = wire(&payload);
                let mut w = FrameWriter::new(Sink::new(usize::MAX), opts);
                // The test sink's own storage is not the writer's.
                w.get_mut().out.reserve(expect.len());
                let mut polls = 0;
                {
                    let mut fut = pin!(w.write_frame(&payload));
                    loop {
                        let (r, stats) = measure(|| fut.as_mut().poll(&mut cx()));
                        let limit = if polls == 0 { WRITE_BUF } else { 0 };
                        assert!(stats.total <= limit, "poll {polls}: {stats:?}");
                        polls += 1;
                        if r.is_ready() {
                            break;
                        }
                    }
                }
                assert_eq!(w.get_ref().out, expect);
                assert_eq!(polls, expect.len().div_ceil(64 * 1024));
            }

            /// Cancelled part-way through a large frame: the unencoded rest
            /// is retained (one copy, at most the payload), the next calls
            /// finish the frame first, and no torn frame reaches the wire.
            #[test]
            fn cancelled_frame_is_finished_whole() {
                let payload: Vec<u8> = (0..1 << 20).map(|i| (i % 7) as u8).collect();
                let mut w = FrameWriter::new(Sink::new(1000), Options::STANDARD);
                let ((), stats) = measure(|| {
                    let mut fut = pin!(w.write_frame(&payload));
                    assert!(fut.as_mut().poll(&mut cx()).is_pending());
                });
                assert!(w.get_ref().out.len() <= 16 * 1000);
                assert!(stats.largest <= payload.len(), "{stats:?}");
                assert!(w.has_pending());
                tokio_test::block_on(async {
                    w.write_frame(b"next").await.unwrap();
                    w.flush().await.unwrap();
                });
                assert!(!w.has_pending());
                let back: Vec<Vec<u8>> = FrameReader::new(&w.get_ref().out[..], Options::STANDARD)
                    .collect::<Result<_, _>>()
                    .unwrap();
                assert_eq!(back, [payload, b"next".to_vec()]);
            }

            /// Flushing a retained frame keeps to the per-poll budget.
            #[test]
            fn flush_of_retained_frame_is_bounded() {
                let payload = vec![9u8; 1 << 20];
                let mut w = FrameWriter::new(Sink::new(1), Options::STANDARD);
                {
                    let mut fut = pin!(w.write_frame(&payload));
                    assert!(fut.as_mut().poll(&mut cx()).is_pending());
                }
                w.get_mut().chunk = usize::MAX;
                w.get_mut().out.reserve(payload.len() * 2);
                let mut polls = 0;
                loop {
                    let before = w.get_ref().out.len();
                    let calls = w.get_ref().calls;
                    let (r, stats) = measure(|| pin!(w.flush()).poll(&mut cx()));
                    assert!(w.get_ref().out.len() - before <= 64 * 1024);
                    assert!(w.get_ref().calls - calls <= 16);
                    assert_eq!(stats.total, 0, "{stats:?}");
                    polls += 1;
                    if let Poll::Ready(r) = r {
                        r.unwrap();
                        break;
                    }
                }
                assert!(polls > 1);
                assert_eq!(w.get_ref().out, wire(&payload));
            }
        }
    };
}

writer_tests!(tokio);
writer_tests!(futures_io);

/// The sync writer streams too: an 8 MiB frame takes one write buffer, and
/// a writer failing part-way keeps the rest for the next call.
#[test]
fn sync_writer_streams() {
    let payload = vec![3u8; BIG];
    let opts = Options::STANDARD.max_frame_len(BIG);
    let mut w = utilify_cobs::FrameWriter::new(io::sink(), opts);
    let (r, stats) = measure(|| w.write_frame(&payload));
    r.unwrap();
    assert!(stats.total <= WRITE_BUF, "{stats:?}");

    /// Fails once after `budget` bytes.
    struct Flaky {
        budget: usize,
        out: Vec<u8>,
    }
    impl io::Write for Flaky {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.budget == 0 {
                self.budget = usize::MAX;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let n = b.len().min(self.budget);
            self.budget -= n;
            self.out.extend_from_slice(&b[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let payload: Vec<u8> = (0..100_000).map(|i| (i % 5) as u8).collect();
    let flaky = Flaky {
        budget: 20_000,
        out: Vec::new(),
    };
    let mut w = utilify_cobs::FrameWriter::new(flaky, Options::STANDARD);
    w.write_frame(&payload).unwrap();
    assert!(w.has_pending());
    assert_eq!(
        w.flush().unwrap_err().kind(),
        ErrorKind::Io(io::ErrorKind::WouldBlock)
    );
    w.flush().unwrap();
    assert!(!w.has_pending());
    assert_eq!(w.get_ref().out, wire(&payload));
}

/// The delimiter search window of the default limit, as documented.
fn window(max: usize) -> usize {
    max + max / 254 + 2
}

/// Empty frames: at most `MAX_SKIPPED_EMPTY_FRAMES` skipped per call, then
/// one is returned; nothing allocated.
#[test]
fn codec_skips_a_bounded_number_of_empty_frames() {
    let limit = CobsCodec::MAX_SKIPPED_EMPTY_FRAMES;
    let mut codec = CobsCodec::new(Options::STANDARD.skip_empty_frames(true));
    let mut buf = BytesMut::from(&vec![0u8; BIG][..]);
    let mut calls = 0;
    loop {
        let before = buf.len();
        let (r, stats) = measure(|| codec.decode(&mut buf));
        assert_eq!(stats.total, 0);
        assert!(before - buf.len() <= limit + 1);
        calls += 1;
        match r.unwrap() {
            Some(f) => assert!(f.is_empty()),
            None => break,
        }
    }
    assert!(buf.is_empty());
    assert_eq!(calls, BIG / (limit + 1) + 1);

    // A few empty frames before a frame are skipped as usual, at the end
    // of input too.
    let mut buf = BytesMut::from(&b"\x00\x00\x00\x02a\x00\x00\x00"[..]);
    assert_eq!(&codec.decode(&mut buf).unwrap().unwrap()[..], b"a");
    assert_eq!(codec.decode_eof(&mut buf).unwrap(), None);

    // At the end of input, a long run is still worked through call by
    // call: the frame after it is not lost.
    let mut stream = vec![0u8; 3 * limit];
    stream.extend_from_slice(b"\x02b\x00");
    let mut buf = BytesMut::from(&stream[..]);
    let mut frames = Vec::new();
    while let Some(f) = codec.decode_eof(&mut buf).unwrap() {
        frames.push(f.to_vec());
    }
    assert_eq!(frames.last().unwrap(), b"b");
    assert!(frames[..frames.len() - 1].iter().all(Vec::is_empty));
}

/// An over-long frame is detected within the search window, and its rest
/// is discarded at most one window per call.
#[test]
fn codec_bounds_the_delimiter_search() {
    let max = utilify_cobs::DEFAULT_MAX_FRAME_LEN;
    let w = window(max);
    let mut codec = CobsCodec::new(Options::STANDARD);
    let mut stream = vec![0x05u8; BIG];
    stream.extend_from_slice(b"\x00\x02z\x00");
    let mut buf = BytesMut::from(&stream[..]);
    let mut errors = 0;
    let frame = loop {
        let before = buf.len();
        let (r, stats) = measure(|| codec.decode(&mut buf));
        // At most `bytes` sharing the buffer for a split-off frame.
        assert!(stats.total <= 64, "{stats:?}");
        assert!(before - buf.len() <= 2 * w + 3);
        match r {
            Err(e) => {
                assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: max });
                errors += 1;
            }
            Ok(f) => break f,
        }
    };
    assert_eq!(&frame.unwrap()[..], b"z");
    assert!(errors >= 2 && errors <= BIG / w + 1, "{errors}");

    // A small limit: rejected after its 12-byte window, then up to 64 KiB
    // discarded per call.
    let mut codec = CobsCodec::new(Options::STANDARD.max_frame_len(10));
    let mut buf = BytesMut::from(&[0x05u8; 1000][..]);
    let e = codec.decode(&mut buf).unwrap_err();
    assert_eq!(e.position(), Some(12));
    assert!(buf.is_empty());
    let mut codec = CobsCodec::new(Options::STANDARD.max_frame_len(10));
    let mut buf = BytesMut::from(&[0x05u8; 200 << 10][..]);
    let e = codec.decode(&mut buf).unwrap_err();
    assert_eq!(e.position(), Some(12));
    assert_eq!(buf.len(), (200 << 10) - 12 - (64 << 10));
    let e = codec.decode(&mut buf).unwrap_err();
    assert_eq!(e.position(), None);
    assert_eq!(buf.len(), (200 << 10) - 12 - (128 << 10));
}

/// The window is exact: the longest encodings of payloads within the limit
/// decode; one byte more is refused by both sides.
#[test]
fn codec_window_is_exact() {
    for opts in [Options::STANDARD, Options::COBS_R, Options::PAPER_LISTING] {
        for max in [0, 1, 2, 253, 254, 255, 256, 507, 508, 509, 762, 1000, 4096] {
            let o = opts.max_frame_len(max);
            let mut codec = CobsCodec::new(o);
            for fill in [0x01u8, 0xFF, 0x00] {
                let payload = vec![fill; max];
                let mut buf = BytesMut::new();
                tokio_util::codec::Encoder::encode(&mut codec, &payload[..], &mut buf).unwrap();
                let f = codec.decode(&mut buf).unwrap().unwrap();
                assert_eq!(&f[..], &payload[..], "{o:?} {fill}");
                let long = vec![fill; max + 1];
                let mut buf = BytesMut::new();
                let e = tokio_util::codec::Encoder::encode(&mut codec, &long[..], &mut buf);
                assert_eq!(
                    e.unwrap_err().kind(),
                    ErrorKind::FrameTooLong { limit: max }
                );
                // Encoded by a codec without the limit: refused on decode.
                let wire = encode_with(&long, &o.delimiter(true));
                let mut buf = BytesMut::from(&wire[..]);
                let e = codec.decode(&mut buf).unwrap_err();
                assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: max });
                assert_eq!(codec.decode(&mut buf).unwrap(), None);
                assert!(buf.is_empty());
            }
        }
    }
}
