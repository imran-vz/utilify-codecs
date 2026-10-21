//! Work per poll of the async readers and writers, and per call of the
//! codec: large constructed values are checked a bounded amount per poll
//! (reads and writes, tokio and futures-io), value buffers are initialised
//! in bounded steps, and the codec bounds the record it checks in one call.
#![cfg(all(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::ko;
use core::future::Future;
use core::pin::Pin;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use utilify_tlv::ber::{self, BerOptions, Padding, Record, Tag};
use utilify_tlv::fixed::FixedOptions;
use utilify_tlv::{Error, ErrorKind};

/// Nested objects checked per poll at most (the crate's work budget).
const WORK_BUDGET: usize = 32 * 1024;
/// Most bytes of value buffer initialised in one step.
const INIT_STEP: usize = 64 * 1024;
/// Inner I/O calls per poll at most.
const CALL_BUDGET: usize = 128;
const MIB: usize = 1024 * 1024;

fn tag(raw: u32) -> Tag {
    Tag::from_raw(raw).unwrap()
}

struct CountWake(AtomicUsize);

impl Wake for CountWake {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// Polls `f` to completion; every `Pending` must have woken the task (the
/// futures here only yield cooperatively). Calls `after_poll` after each
/// poll. Returns the output and the number of polls.
fn drive<F: Future>(f: F, mut after_poll: impl FnMut()) -> (F::Output, usize) {
    let wakes = Arc::new(CountWake(AtomicUsize::new(0)));
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    let mut f = core::pin::pin!(f);
    let mut polls = 0;
    loop {
        polls += 1;
        let before = wakes.0.load(Ordering::Relaxed);
        let p = f.as_mut().poll(&mut cx);
        after_poll();
        match p {
            Poll::Ready(v) => return (v, polls),
            Poll::Pending => assert_eq!(wakes.0.load(Ordering::Relaxed), before + 1),
        }
    }
}

/// An always-ready source that fills every buffer offered, recording the
/// buffer sizes (each offered buffer is newly initialised space when the
/// source fills it completely).
#[derive(Default)]
struct Source {
    data: Vec<u8>,
    pos: usize,
    max_buf: usize,
    calls: usize,
    offered: usize,
}

impl Source {
    fn new(data: Vec<u8>) -> Self {
        Source {
            data,
            ..Source::default()
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> usize {
        self.calls += 1;
        self.max_buf = self.max_buf.max(buf.len());
        self.offered += buf.len();
        let n = buf.len().min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        n
    }
}

impl tokio::io::AsyncRead for Source {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let n = this.read(buf.initialize_unfilled());
        buf.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl futures_io::AsyncRead for Source {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(self.get_mut().read(buf)))
    }
}

impl io::Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(Source::read(self, buf))
    }
}

/// A sink that counts write attempts; `pending` makes every write pend.
#[derive(Default)]
struct Sink {
    calls: usize,
    written: Vec<u8>,
    pending: bool,
}

impl Sink {
    fn write(&mut self, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.pending {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.written.extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
}

impl tokio::io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(cx, b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl futures_io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(cx, b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// A constructed value of `n` bytes made of two-byte primitive objects:
/// the most objects per byte.
fn many_children(n: usize) -> Vec<u8> {
    [0x5A, 0x00].repeat(n / 2)
}

fn opts_for(n: usize) -> BerOptions {
    BerOptions::STRICT.max_value_len(n)
}

/// Runs the same scenario on the tokio and futures-io readers.
macro_rules! both_readers {
    ($body:ident) => {
        $body!(utilify_tlv::tokio::BerReader<Source>);
        $body!(utilify_tlv::futures_io::BerReader<Source>);
    };
}

#[test]
fn reads_check_large_constructed_values_across_polls() {
    let value = many_children(MIB);
    let objects = value.len() / 2;
    let wire = ber::encode(tag(0x70), &value);
    let want = Record::new(tag(0x70), value.clone());
    macro_rules! case {
        ($reader:ty) => {{
            let mut reader = <$reader>::new(Source::new(wire.clone()), &opts_for(MIB));
            let (rec, polls) = drive(reader.read_record(), || {});
            assert_eq!(rec.unwrap().unwrap(), want);
            // At most one budget of objects per poll.
            assert!(polls > objects / WORK_BUDGET, "{polls} polls");
            let (end, _) = drive(reader.read_record(), || {});
            assert!(end.unwrap().is_none());
        }};
    }
    both_readers!(case);
}

#[test]
fn reads_charge_padding_inside_constructed_values() {
    // 1 MiB of padding inside a template, then one object.
    let opts = BerOptions::STRICT
        .padding(Padding::Zero)
        .padding_in_constructed(true)
        .max_value_len(2 * MIB);
    let mut value = vec![0u8; MIB];
    value.extend_from_slice(&[0x5A, 0x00]);
    let wire = ber::encode(tag(0x70), &value);
    macro_rules! case {
        ($reader:ty) => {{
            let mut reader = <$reader>::new(Source::new(wire.clone()), &opts);
            let (rec, polls) = drive(reader.read_record(), || {});
            assert_eq!(rec.unwrap().unwrap().value, value);
            // 8 padding bytes per unit.
            assert!(polls > MIB / 8 / WORK_BUDGET, "{polls} polls");
        }};
    }
    both_readers!(case);
}

#[test]
fn read_errors_late_in_a_large_value_match_the_slice_parser() {
    let mut value = many_children(MIB);
    let n = value.len();
    value[n - 1] = 0x05; // the last child announces 5 bytes
    let wire = ber::encode(tag(0x70), &value);
    let want = ber::parse(&wire, &opts_for(MIB)).unwrap_err();
    assert!(matches!(want.kind(), ErrorKind::TruncatedValue { .. }));
    macro_rules! case {
        ($reader:ty) => {{
            let mut reader = <$reader>::new(Source::new(wire.clone()), &opts_for(MIB));
            let (err, polls) = drive(reader.read_record(), || {});
            assert_eq!(err.unwrap_err(), want);
            assert!(polls > 1);
            // Final.
            let (again, _) = drive(reader.read_record(), || {});
            assert_eq!(again.unwrap_err(), want);
        }};
    }
    both_readers!(case);
}

#[test]
fn cancelling_during_the_check_loses_nothing() {
    let value = many_children(MIB);
    let wire = ber::encode(tag(0x70), &value);
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    macro_rules! case {
        ($reader:ty) => {{
            let mut reader = <$reader>::new(Source::new(wire.clone()), &opts_for(MIB));
            for _ in 0..3 {
                // Poll a few times, then drop the future mid-check.
                let mut f = Box::pin(reader.read_record());
                for _ in 0..3 {
                    assert!(f.as_mut().poll(&mut cx).is_pending());
                }
            }
            assert_eq!(reader.position(), wire.len() as u64);
            let (rec, _) = drive(reader.read_record(), || {});
            assert_eq!(rec.unwrap().unwrap().value, value);
        }};
    }
    both_readers!(case);
}

#[test]
fn value_buffers_are_initialised_in_bounded_steps() {
    let len = 8 * MIB;
    let wire = ber::encode(tag(0x04), &vec![7u8; len]);
    let opts = opts_for(len);
    let fixed_opts = FixedOptions::new(1, 4).max_value_len(len);
    let mut fixed_wire = vec![0x01];
    fixed_wire.extend_from_slice(&(len as u32).to_be_bytes());
    fixed_wire.resize(5 + len, 7);
    // Per poll: at most one work budget of zeroing (64 bytes per unit) plus
    // the step that spent it.
    let per_poll = WORK_BUDGET * 64 + INIT_STEP;
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    macro_rules! case {
        ($reader:ty, $wire:expr, $opts:expr) => {{
            let mut reader = <$reader>::new(Source::new($wire.clone()), $opts);
            // Bytes offered (= bytes initialised: the source fills every
            // buffer) and read calls, per poll. A new future per poll: the
            // readers are cancel-safe.
            let mut prev = (0, 0);
            let mut polls = 0;
            let rec = loop {
                polls += 1;
                let p = Box::pin(reader.read_record()).as_mut().poll(&mut cx);
                let now = (reader.get_ref().offered, reader.get_ref().calls);
                assert!(now.0 - prev.0 <= per_poll, "{} bytes", now.0 - prev.0);
                assert!(now.1 - prev.1 <= CALL_BUDGET, "{} calls", now.1 - prev.1);
                prev = now;
                if let Poll::Ready(r) = p {
                    break r;
                }
            };
            assert_eq!(rec.unwrap().unwrap().value.len(), len);
            assert!(reader.get_ref().max_buf <= INIT_STEP);
            assert!(polls >= len / per_poll, "{polls} polls");
        }};
    }
    case!(utilify_tlv::tokio::BerReader<Source>, wire, &opts);
    case!(utilify_tlv::futures_io::BerReader<Source>, wire, &opts);
    case!(
        utilify_tlv::tokio::FixedReader<Source>,
        fixed_wire,
        &fixed_opts
    );
    case!(
        utilify_tlv::futures_io::FixedReader<Source>,
        fixed_wire,
        &fixed_opts
    );
    // The blocking reader initialises in the same steps.
    let mut reader = utilify_tlv::io::BerReader::new(Source::new(wire.clone()), &opts);
    assert_eq!(reader.read_record().unwrap().unwrap().value.len(), len);
    assert!(reader.get_ref().max_buf <= INIT_STEP);
}

/// Runs the same scenario on the tokio and futures-io writers.
macro_rules! both_writers {
    ($body:ident) => {
        $body!(utilify_tlv::tokio::write_ber);
        $body!(utilify_tlv::futures_io::write_ber);
    };
}

#[test]
fn writes_check_large_constructed_values_across_polls_before_writing() {
    let value = many_children(MIB);
    let objects = value.len() / 2;
    let opts = opts_for(MIB);
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    macro_rules! case {
        ($write:path) => {{
            // The first poll checks one budget and yields before touching a
            // pending sink.
            let mut sink = Sink {
                pending: true,
                ..Sink::default()
            };
            {
                let mut f = Box::pin($write(&mut sink, tag(0x70), &value, &opts));
                assert!(f.as_mut().poll(&mut cx).is_pending());
            }
            assert_eq!(sink.calls, 0);
            // Driven to the end: many polls, then the whole record.
            let mut sink = Sink::default();
            let (r, polls) = drive($write(&mut sink, tag(0x70), &value, &opts), || {});
            r.unwrap();
            assert!(polls > objects / WORK_BUDGET, "{polls} polls");
            assert_eq!(sink.written, ber::encode(tag(0x70), &value));
            // A bad last child: an error after the check, nothing written.
            let mut bad = value.clone();
            let n = bad.len();
            bad[n - 1] = 0x05;
            let mut sink = Sink::default();
            let (r, _) = drive($write(&mut sink, tag(0x70), &bad, &opts), || {});
            assert!(matches!(
                r.unwrap_err().kind(),
                ErrorKind::TruncatedValue { .. }
            ));
            assert_eq!(sink.calls, 0);
        }};
    }
    both_writers!(case);
}

mod codec {
    use super::*;
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_tlv::codec::{BerCodec, DEFAULT_MAX_FRAME_LEN};

    /// The largest constructed record within the default frame limit.
    fn at_limit() -> Vec<u8> {
        // 70 83 xx xx xx: a 5-byte header.
        let value = many_children(DEFAULT_MAX_FRAME_LEN - 5);
        let wire = ber::encode(tag(0x70), &value);
        assert!(wire.len() <= DEFAULT_MAX_FRAME_LEN);
        wire
    }

    #[test]
    fn default_frame_limit_bounds_decoding() {
        assert_eq!(DEFAULT_MAX_FRAME_LEN, MIB);
        let wire = at_limit();
        let mut codec = BerCodec::default();
        assert_eq!(codec.frame_limit(), DEFAULT_MAX_FRAME_LEN);
        let mut buf = BytesMut::from(&wire[..]);
        let rec = codec.decode(&mut buf).unwrap().unwrap();
        assert_eq!(rec.value.len(), wire.len() - 5);

        // One byte more: refused from the header alone, before the value
        // arrives; final.
        let over = ber::encode(tag(0x70), &many_children(DEFAULT_MAX_FRAME_LEN));
        let mut codec = BerCodec::default();
        let mut buf = BytesMut::from(&over[..8]);
        let err = codec.decode(&mut buf).unwrap_err();
        let want = (
            ErrorKind::FrameLimit {
                length: over.len() as u64,
                limit: DEFAULT_MAX_FRAME_LEN,
            },
            Some(0),
        );
        assert_eq!(ko(err), want);
        assert_eq!(ko(codec.decode(&mut buf).unwrap_err()), want);

        // The limit counts the header; after padding the offset moves.
        let mut codec = BerCodec::new(&BerOptions::EMV).max_frame_len(4);
        let mut buf = BytesMut::from(&[0x00, 0x00, 0x5A, 0x03, 0x11][..]);
        let err = codec.decode(&mut buf).unwrap_err();
        assert_eq!(
            ko(err),
            (
                ErrorKind::FrameLimit {
                    length: 5,
                    limit: 4
                },
                Some(2)
            )
        );
    }

    #[test]
    fn encoder_refuses_what_its_decoder_refuses() {
        let value = many_children(DEFAULT_MAX_FRAME_LEN);
        let mut codec = BerCodec::default();
        let mut dst = BytesMut::from(&b"keep"[..]);
        let err = codec.encode((tag(0x70), &value[..]), &mut dst).unwrap_err();
        assert!(matches!(err.kind(), ErrorKind::FrameLimit { limit, .. } if limit == MIB));
        assert_eq!(err.offset(), None);
        assert_eq!(&dst[..], b"keep");
        // Primitive records too: the limit is the encoded size.
        let mut codec = BerCodec::default().max_frame_len(10);
        assert!(codec.encode((tag(0x04), &[0u8; 8][..]), &mut dst).is_ok());
        assert!(codec.encode((tag(0x04), &[0u8; 9][..]), &mut dst).is_err());
        assert_eq!(dst.len(), 4 + 10);
    }

    #[test]
    fn frame_only_codec_frames_without_checking() {
        let len = 8 * MIB;
        let opts = BerOptions::STRICT.max_value_len(len);
        let mut value = many_children(len);
        value[len - 1] = 0x05; // malformed: only a checking codec notices
        let wire = ber::encode(tag(0x70), &value);
        let mut codec = BerCodec::frame_only(&opts);
        assert_eq!(codec.frame_limit(), usize::MAX);
        assert!(!codec.options().parse_constructed);
        let mut buf = BytesMut::from(&wire[..]);
        let rec = codec.decode(&mut buf).unwrap().unwrap();
        assert_eq!(&rec.value[..], &value[..]);
        assert!(buf.is_empty());
        // The raw record can be checked elsewhere.
        assert!(ber::validate(&rec.to_vec(), &opts).is_err());
        // Its encoder does not check either, and what it writes it reads.
        let mut dst = BytesMut::new();
        codec.encode(rec.clone(), &mut dst).unwrap();
        assert_eq!(
            codec.decode(&mut dst).unwrap().unwrap(),
            rec.with_offset(wire.len() as u64)
        );
        // max_value_len still applies.
        let mut codec = BerCodec::frame_only(&BerOptions::STRICT.max_value_len(len - 1));
        let err: Error = codec.decode(&mut BytesMut::from(&wire[..])).unwrap_err();
        assert!(matches!(err.kind(), ErrorKind::ValueLimit { .. }));
    }

    /// A header declaring a length near `u64::MAX` must not wrap the
    /// encoded size below the frame limit: both codecs refuse it from the
    /// header, and the refusal is final.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn huge_declared_length_does_not_wrap() {
        let opts = BerOptions::STRICT
            .max_length_bytes(8)
            .max_value_len(usize::MAX);
        let header = [0x5A, 0x88, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        for mut codec in [BerCodec::new(&opts), BerCodec::frame_only(&opts)] {
            let mut buf = BytesMut::from(&header[..]);
            let err = codec.decode(&mut buf).unwrap_err();
            assert!(
                matches!(
                    err.kind(),
                    ErrorKind::FrameLimit {
                        length: u64::MAX,
                        ..
                    }
                ),
                "{err:?}"
            );
            assert_eq!(err.offset(), Some(0));
            assert_eq!(codec.decode(&mut buf).unwrap_err().kind(), err.kind());
        }
    }
}
