//! Regression tests for library review round 9: serde slice decoding
//! charges externalizable bookkeeping; `max_value_bytes` bounds the memory
//! of every value; limits are checked before a token's work starts.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::io::Read;
use std::task::{Context, Poll, Waker};

use serde::de::IgnoredAny;
use utilify_alloc_counter::measure;
use utilify_amf::{
    DecodeOptions, ErrorKind, Externalizable, ExternalizableRegistry, PartKind, Parts, amf0, amf3,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn block_on<T>(f: impl Future<Output = T>) -> T {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
    }
}

/// A handler asking for `200_000` empty byte parts, then the end.
struct Counted;

impl Externalizable for Counted {
    fn next_part(&self, _: &str, parts: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        Ok(if parts.len() < 200_000 {
            PartKind::Bytes(0)
        } else {
            PartKind::End
        })
    }
}

/// An externalizable object of class "E" whose body is only empty parts.
const EMPTY_BODY: [u8; 4] = [0x0A, 0x07, 0x03, b'E'];

fn with_counted(opts: DecodeOptions) -> DecodeOptions {
    opts.externalizable(ExternalizableRegistry::new().with("E", Counted))
}

// ---------------------------------------------------------------------------
// HIGH: serde slice decoding charges every externalizable part.

#[test]
fn serde_slices_charge_empty_externalizable_parts() {
    let mut avm = vec![0x11];
    avm.extend_from_slice(&EMPTY_BODY);

    let nodes = with_counted(DecodeOptions::STRICT.max_value_nodes(1000));
    let (r, stats) = measure(|| amf3::from_slice_with::<IgnoredAny>(&EMPTY_BODY, &nodes));
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::NodeLimitExceeded { limit: 1000 }
    );
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    let r = amf0::from_slice_with::<IgnoredAny>(&avm, &nodes);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::NodeLimitExceeded { limit: 1000 }
    );

    let bytes = with_counted(DecodeOptions::STRICT.max_value_bytes(4096));
    let (r, stats) = measure(|| amf3::from_slice_with::<IgnoredAny>(&EMPTY_BODY, &bytes));
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::ValueSizeLimitExceeded { limit: 4096 }
    );
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    let r = amf0::from_slice_with::<IgnoredAny>(&avm, &bytes);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::ValueSizeLimitExceeded { limit: 4096 }
    );

    // Within the limits the same body deserialises.
    let roomy = with_counted(DecodeOptions::STRICT);
    assert!(amf3::from_slice_with::<IgnoredAny>(&EMPTY_BODY, &roomy).is_ok());
}

// ---------------------------------------------------------------------------
// HIGH: max_value_bytes bounds what a value retains.

#[test]
fn value_decoders_bound_memory_by_max_value_bytes() {
    // Empty parts in the value decoders: slots and decisions are charged.
    let opts = with_counted(DecodeOptions::STRICT.max_value_bytes(1 << 20));
    let (r, stats) = measure(|| amf3::decode_with(&EMPTY_BODY, &opts));
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::ValueSizeLimitExceeded { limit: 1 << 20 }
    );
    assert!(stats.peak < 4 << 20, "{stats:?}");
    let mut r3 = amf3::tokio::Reader::new(&EMPTY_BODY[..], &opts);
    let (r, stats) = measure(|| block_on(r3.read_message()));
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::ValueSizeLimitExceeded { limit: 1 << 20 }
    );
    assert!(stats.peak < 4 << 20, "{stats:?}");

    // A numeric vector declaring 2^27 doubles (1 GiB) with 8 bytes present
    // is refused by default before any element is read.
    let mut v = vec![0x0F, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    v.extend([0; 8]);
    let (r, stats) = measure(|| amf3::read_value(&mut v.as_slice(), &DecodeOptions::STRICT));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::ValueSizeLimitExceeded { .. }
    ));
    assert!(stats.peak < 64 * 1024, "{stats:?}");

    // Many payloads: their total counts.
    let mut many = vec![0x0A, 0, 0, 0, 4];
    for _ in 0..4 {
        many.push(0x0C);
        many.extend_from_slice(&(1u32 << 20).to_be_bytes());
        many.extend(std::iter::repeat_n(b'a', 1 << 20));
    }
    let tight = DecodeOptions::STRICT.max_value_bytes(3 << 20);
    let (r, stats) = measure(|| amf0::decode_with(&many, &tight));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::ValueSizeLimitExceeded { .. }
    ));
    assert!(stats.peak < 4 << 20, "{stats:?}");
    assert!(amf0::decode_with(&many, &DecodeOptions::STRICT).is_ok());
}

// ---------------------------------------------------------------------------
// MED: limits are checked before a token's work starts.

/// A reader counting the bytes taken from it.
struct Counting<'a> {
    data: &'a [u8],
    taken: usize,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.read(buf)?;
        self.taken += n;
        Ok(n)
    }
}

fn long_string(len: usize) -> Vec<u8> {
    let mut b = vec![0x0C];
    b.extend_from_slice(&(len as u32).to_be_bytes());
    b.extend(std::iter::repeat_n(b'a', len));
    b
}

#[test]
fn exhausted_limits_stop_before_reading_a_payload() {
    let big = long_string(8 << 20);
    for opts in [
        DecodeOptions::STRICT.max_value_nodes(0),
        DecodeOptions::STRICT.max_value_bytes(1000),
    ] {
        let (r, stats) = measure(|| amf0::decode_with(&big, &opts));
        assert!(r.is_err());
        assert!(stats.peak < 64 * 1024, "slice {stats:?}");

        let mut src = Counting {
            data: &big,
            taken: 0,
        };
        let (r, stats) = measure(|| amf0::read_value(&mut src, &opts));
        assert!(r.is_err());
        assert!(stats.peak < 64 * 1024, "sync {stats:?}");
        // At most the marker and the length field.
        assert!(src.taken <= 5, "read {} bytes", src.taken);

        let mut reader = amf0::tokio::Reader::new(&big[..], &opts);
        let (r, stats) = measure(|| block_on(reader.read_value()));
        assert!(r.is_err());
        assert!(stats.peak < 64 * 1024, "async {stats:?}");
    }
}

#[test]
fn resumed_tokens_are_charged_once() {
    // A 100 KiB string (read in pieces) arriving a byte at a time costs the
    // same as arriving at once: exactly enough budget succeeds either way.
    let s = long_string(100 * 1024);
    let need = (100 * 1024..100 * 1024 + 4096)
        .find(|&k| amf0::decode_with(&s, &DecodeOptions::STRICT.max_value_bytes(k)).is_ok())
        .unwrap();
    let opts = DecodeOptions::STRICT.max_value_bytes(need);
    struct Trickle<'a>(&'a [u8]);
    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(1).min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    assert!(amf0::read_value(&mut Trickle(&s), &opts).unwrap().is_some());
    let mut reader = amf0::tokio::Reader::new(&s[..], &opts);
    assert!(block_on(reader.read_value()).unwrap().is_some());
    let less = DecodeOptions::STRICT.max_value_bytes(need - 1);
    assert!(amf0::read_value(&mut Trickle(&s), &less).is_err());
}

// ---------------------------------------------------------------------------
// Cleanup: deallocations per poll are bounded (the budgeted queue).

/// Polls `f` to completion; returns its output and the most deallocations
/// any single poll made.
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

/// An AMF 3 array of `n` distinct inline strings.
fn strings(n: u32) -> Vec<u8> {
    // U29 of (n << 1) | 1 for 2^13 <= n < 2^20: three bytes.
    let h = (n << 1) | 1;
    let mut b = vec![
        0x09,
        0x80 | (h >> 14) as u8,
        0x80 | ((h >> 7) & 0x7F) as u8,
        (h & 0x7F) as u8,
    ];
    b.push(0x01);
    for i in 0..n {
        let s = format!("{i:06}");
        b.push(0x06);
        b.push(((s.len() as u8) << 1) | 1);
        b.extend_from_slice(s.as_bytes());
    }
    b
}

#[test]
fn freeing_a_message_is_bounded_per_poll() {
    let n = 100_000;
    let bytes = strings(n);
    assert!(amf3::decode(&bytes).is_ok());
    let opts = DecodeOptions::STRICT;
    // read_message frees the value and the string table: 2n frees in all,
    // at most 64 × 256 (+ small change) in any poll.
    let mut r = amf3::tokio::Reader::new(&bytes[..], &opts);
    let (m, most) = most_frees(r.read_message());
    assert_eq!(m.unwrap().unwrap(), bytes);
    assert!(most < 20_000, "{most} frees in one poll");

    // A failed value (a bad marker at the end) the same.
    let mut bad = bytes.clone();
    let last = bad.len() - 8;
    bad[last] = 0xFF;
    let mut r = amf3::tokio::Reader::new(&bad[..], &opts);
    let (m, most) = most_frees(r.read_value());
    assert!(m.is_err());
    assert!(most < 20_000, "{most} frees in one poll");
}
