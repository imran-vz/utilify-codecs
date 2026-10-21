//! Regression tests for library review round 10: numeric vectors charge
//! decoding steps by element index, so every chunking of the input gets
//! the same verdict; a traits entry that cannot be paid for leaves its
//! names to the budgeted cleanup.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use tokio_util::codec::Decoder;
use utilify_alloc_counter::measure;
use utilify_amf::{DecodeOptions, EncodeOptions, ErrorKind, amf3};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn u29(n: u32, b: &mut Vec<u8>) {
    if n < 0x80 {
        b.push(n as u8);
    } else if n < 0x4000 {
        b.extend_from_slice(&[0x80 | (n >> 7) as u8, (n & 0x7F) as u8]);
    } else if n < 0x20_0000 {
        b.extend_from_slice(&[
            0x80 | (n >> 14) as u8,
            0x80 | ((n >> 7) & 0x7F) as u8,
            (n & 0x7F) as u8,
        ]);
    } else {
        b.extend_from_slice(&[
            0x80 | (n >> 22) as u8,
            0x80 | ((n >> 15) & 0x7F) as u8,
            0x80 | ((n >> 8) & 0x7F) as u8,
            n as u8,
        ]);
    }
}

/// A `Vector.<int>` of `n` zeros.
fn int_vector(n: u32) -> Vec<u8> {
    let mut b = vec![0x0D];
    u29((n << 1) | 1, &mut b);
    b.push(0x00);
    b.extend(std::iter::repeat_n(0, n as usize * 4));
    b
}

/// Delivers one byte per read.
struct OneByte<'a>(&'a [u8]);

impl Read for OneByte<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(1).min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

impl tokio::io::AsyncRead for OneByte<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let n = buf.remaining().min(1).min(self.0.len());
        buf.put_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Poll::Ready(Ok(()))
    }
}

fn block_on<T>(f: impl Future<Output = T>) -> T {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
    }
}

/// The verdict of every entry point: `Ok` or the error kind.
fn verdicts(bytes: &[u8], opts: &DecodeOptions) -> Vec<Result<(), ErrorKind>> {
    let kind = |r: Result<(), utilify_amf::Error>| r.map_err(|e| e.kind().clone());
    let slice = kind(amf3::decode_with(bytes, opts).map(drop));
    let sync = kind(amf3::read_value(&mut &bytes[..], opts).map(drop));
    let sync1 = kind(amf3::read_value(&mut OneByte(bytes), opts).map(drop));
    let mut r = amf3::tokio::Reader::new(bytes, opts);
    let whole = kind(block_on(r.read_value()).map(drop));
    let mut r = amf3::tokio::Reader::new(OneByte(bytes), opts);
    let async1 = kind(block_on(r.read_value()).map(drop));
    // (Frames up to `max_message_len`: the vectors here pass 1 MiB.)
    let mut codec =
        amf3::Codec::new(opts.clone(), EncodeOptions::DEFAULT).max_frame_len(usize::MAX);
    let mut buf = bytes::BytesMut::new();
    let mut codec1 = Err(ErrorKind::UnexpectedEof);
    for &b in bytes {
        buf.extend_from_slice(&[b]);
        match codec.decode(&mut buf) {
            Ok(Some(_)) => {
                codec1 = Ok(());
                break;
            }
            Ok(None) => {}
            Err(e) => {
                codec1 = Err(e.kind().clone());
                break;
            }
        }
    }
    vec![slice, sync, sync1, whole, async1, codec1]
}

#[test]
fn numeric_vectors_get_one_verdict_for_every_chunking() {
    for n in [0u32, 1, 4, 1023, 1024, 1025, 3000] {
        let bytes = int_vector(n);
        // Steps: the vector, one per block of 1024 elements, the end.
        let steps = 1 + n.div_ceil(1024) as usize + 1;
        for limit in steps.saturating_sub(2)..=steps + 1 {
            let opts = DecodeOptions::STRICT.max_value_nodes(limit);
            let v = verdicts(&bytes, &opts);
            assert!(v.iter().all(|x| *x == v[0]), "n={n} limit={limit}: {v:?}");
            assert_eq!(v[0].is_ok(), limit >= steps, "n={n} limit={limit}: {v:?}");
        }
    }
    // The reviewer's case: 2^20 zeros within the default limit, any way.
    let bytes = int_vector(1 << 20);
    let v = verdicts(&bytes, &DecodeOptions::STRICT);
    assert!(v.iter().all(Result::is_ok), "{v:?}");
}

/// Most deallocations any single poll of `f` made.
fn most_frees<T>(f: impl Future<Output = T>) -> (T, usize) {
    let mut f = std::pin::pin!(f);
    let mut most = 0;
    loop {
        let (r, stats) = measure(|| f.as_mut().poll(&mut Context::from_waker(Waker::noop())));
        most = most.max(stats.frees);
        if let Poll::Ready(v) = r {
            return (v, most);
        }
    }
}

#[test]
fn unpaid_traits_leave_their_names_to_the_cleanup() {
    // Inline traits with `n` empty sealed names, anonymous, then nothing.
    let n = 300_000u32;
    let mut b = vec![0x0A];
    u29((n << 4) | 0b0011, &mut b);
    b.push(0x01);
    b.extend(std::iter::repeat_n(0x01, n as usize));
    // Enough for the object and the names' slots, not for the traits entry.
    let probe = DecodeOptions::STRICT.max_value_bytes(usize::MAX);
    assert!(amf3::decode_with(&b, &probe).unwrap_err().is_eof());
    let slot_and_names = (1..=64usize)
        .map(|k| k * 1024 * 1024)
        .find(|&k| {
            !matches!(
                amf3::decode_with(&b, &DecodeOptions::STRICT.max_value_bytes(k))
                    .unwrap_err()
                    .kind(),
                ErrorKind::ValueSizeLimitExceeded { .. }
            )
        })
        .unwrap();
    // Search down to the exact point where only the traits entry fails.
    let mut lo = 0;
    let mut hi = slot_and_names;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        let fails_on_size = matches!(
            amf3::decode_with(&b, &DecodeOptions::STRICT.max_value_bytes(mid))
                .unwrap_err()
                .kind(),
            ErrorKind::ValueSizeLimitExceeded { .. }
        );
        if fails_on_size { lo = mid } else { hi = mid }
    }
    // `lo` fails at the last charge: the traits entry, after every name.
    let opts = DecodeOptions::STRICT.max_value_bytes(lo);
    let mut r = amf3::tokio::Reader::new(&b[..], &opts);
    let (res, most) = most_frees(r.read_value());
    assert!(matches!(
        res.unwrap_err().kind(),
        ErrorKind::ValueSizeLimitExceeded { .. }
    ));
    assert!(most < 20_000, "{most} frees in one poll");
}
