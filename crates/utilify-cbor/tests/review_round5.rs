//! Regressions for library review round 5: joins checked against limits
//! before allocating, strict reserved payload shapes (nothing written on
//! error), bounded per-poll work for map key sets, deterministic writer
//! teardown and tag-24 text.
#![cfg(feature = "tokio")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::task::{Context, Poll, Waker};

use utilify_cbor::{DecodeOptions, EncodeOptions, ErrorKind, Value};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// Polls `f` to completion, measuring each poll; returns the output, the
/// number of polls, and the largest number of allocations and the largest
/// single allocation of any one poll.
fn polls<F: std::future::Future>(f: F) -> (F::Output, usize, usize, usize) {
    let (v, n, count, largest, _) = polls_frees(f);
    (v, n, count, largest)
}

/// As [`polls`], also returning the largest number of deallocations in
/// one poll.
fn polls_frees<F: std::future::Future>(f: F) -> (F::Output, usize, usize, usize, usize) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    let (mut n, mut count, mut largest, mut frees) = (0, 0, 0, 0);
    loop {
        n += 1;
        let (p, stats) = utilify_alloc_counter::measure(|| f.as_mut().poll(&mut cx));
        count = count.max(stats.count);
        largest = largest.max(stats.largest);
        frees = frees.max(stats.frees);
        if let Poll::Ready(v) = p {
            return (v, n, count, largest, frees);
        }
    }
}

/// The most deallocations one poll may do: one per unit of work, at most
/// 32 steps of 2,048 units per poll.
const MAX_FREES: usize = 65_536;

/// A writer that accepts `left` bytes, then fails.
struct FailAfter {
    left: usize,
}

impl tokio::io::AsyncWrite for FailAfter {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.left == 0 {
            return Poll::Ready(Err(std::io::Error::other("full")));
        }
        let n = buf.len().min(self.left);
        self.left -= n;
        Poll::Ready(Ok(n))
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Finding 2: a decoded map's key-digest set is freed in bounded steps,
/// after success and after an error; finding 3: the deterministic
/// writer's captured keys are freed in bounded steps, after success and
/// after an I/O error.
#[test]
fn frees_per_poll_are_bounded() {
    let v = map(1_000_000);
    let bytes = utilify_cbor::encode(&v);
    let (r, _, _, _, frees) = polls_frees(async {
        let mut r = utilify_cbor::tokio::SequenceReader::new(bytes.as_slice());
        r.read_value().await
    });
    // (The value itself is dropped outside the measured polls.)
    assert!(r.unwrap().is_some());
    assert!(
        frees <= MAX_FREES,
        "{frees} frees in one poll (map decoded)"
    );
    let mut bad = vec![0xbf];
    bad.extend_from_slice(&bytes[5..]);
    bad.push(0x1c);
    let (r, _, _, _, frees) = polls_frees(async {
        let mut r = utilify_cbor::tokio::SequenceReader::new(bad.as_slice());
        r.read_value().await
    });
    assert!(r.is_err());
    assert!(frees <= MAX_FREES, "{frees} frees in one poll (map error)");
    let (r, _, _, _, frees) = polls_frees(utilify_cbor::tokio::write_value(
        tokio::io::sink(),
        &v,
        &EncodeOptions::DETERMINISTIC,
    ));
    r.unwrap();
    assert!(
        frees <= MAX_FREES,
        "{frees} frees in one poll (deterministic write)"
    );
    // The write fails after the keys are captured and sorted, with the
    // ropes still to free.
    let (r, _, _, _, frees) = polls_frees(utilify_cbor::tokio::write_value(
        FailAfter { left: 1000 },
        &v,
        &EncodeOptions::DETERMINISTIC,
    ));
    assert_eq!(r.unwrap_err().kind(), &ErrorKind::Io);
    assert!(
        frees <= MAX_FREES,
        "{frees} frees in one poll (deterministic write, I/O error)"
    );
}

/// Joining a `Value`'s byte chunks (serde passes contiguous bytes only)
/// is refused before allocating when the joined length is over the limit
/// given to `Value::serialize_with`.
#[cfg(feature = "serde")]
#[test]
fn joins_are_checked_before_allocating() {
    let limited = EncodeOptions::PREFERRED.max_item_size(16);
    for v in [
        Value::IndefiniteBytes(vec![vec![1; 8 << 20], vec![2; 8 << 20]]),
        Value::Tag(utilify_cbor::TaggedValue::new(
            2,
            Value::IndefiniteBytes(vec![vec![1; 8 << 20], vec![2; 8 << 20]]),
        )),
    ] {
        let mut w =
            utilify_cbor::tokio::SequenceWriter::new(tokio::io::sink(), EncodeOptions::PREFERRED)
                .max_item_size(16);
        let (r, _, _, largest) = polls(w.serialize(&v.serialize_with(&limited)));
        assert!(r.is_err());
        assert!(largest < 1 << 16, "largest allocation {largest}");
        // Without the limit it is joined.
        let mut w = utilify_cbor::tokio::SequenceWriter::new(Vec::new(), EncodeOptions::PREFERRED);
        let (r, ..) = polls(w.serialize(&v));
        r.unwrap();
    }
}

/// Reserved names accept only their exact payload shape; nothing is
/// written when they fail, and no pending state leaks.
#[cfg(feature = "serde")]
#[test]
fn reserved_shapes_are_strict() {
    use serde::{Serialize, Serializer};
    struct Named<T>(&'static str, T);
    impl<T: Serialize> Serialize for Named<T> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_newtype_struct(self.0, &self.1)
        }
    }
    struct ShortTuple;
    impl Serialize for ShortTuple {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeTuple;
            let mut t = s.serialize_tuple(2)?;
            t.serialize_element(&1u64)?;
            t.end()
        }
    }
    fn fails<T: Serialize>(v: T) {
        let mut s = utilify_cbor::Serializer::new(Vec::new());
        assert!(v.serialize(&mut s).is_err());
        assert!(s.get_ref().is_empty(), "{:02x?}", s.get_ref());
        2u8.serialize(&mut s).unwrap();
        assert_eq!(s.into_inner(), [0x02]);
    }
    fails(Named("$utilify_cbor::Simple", 1u64));
    fails(Named("$utilify_cbor::Undefined", Some(())));
    fails(Named("$utilify_cbor::Tagged", Some((1u64, 2u8))));
    fails(Named(
        "$utilify_cbor::Tagged",
        (1u64, Named("$utilify_cbor::Undefined", 0u8)),
    ));
    fails(Named("$utilify_cbor::Tagged", ShortTuple));
    fails(Named(
        "$utilify_cbor::Tagged",
        (1u64, Named("$utilify_cbor::Tagged", ShortTuple)),
    ));
    // The shapes that are right still work, nested tags included.
    let ok = utilify_cbor::to_vec(&Named(
        "$utilify_cbor::Tagged",
        (1u64, Named("$utilify_cbor::Tagged", (2u64, 3u8))),
    ))
    .unwrap();
    assert_eq!(ok, [0xc1, 0xc2, 0x03]);
    assert_eq!(
        utilify_cbor::to_vec(&Named("$utilify_cbor::Simple", 16u8)).unwrap(),
        [0xf0]
    );
}

fn map(n: u64) -> Value {
    Value::Map(
        (0..n)
            .map(|i| (Value::from(i), Value::Null))
            .collect::<Vec<_>>()
            .into(),
    )
}

/// Decoding a large map (whose key set is freed afterwards) and writing it
/// deterministically (whose captured keys are freed afterwards) do bounded
/// allocation work per poll: at most one allocation per unit of work, and a
/// poll does at most 32 steps of 2,048 units.
#[test]
fn large_maps_take_bounded_steps() {
    let v = map(1_000_000);
    let bytes = utilify_cbor::encode(&v);
    let (r, n, count, _) = polls(async {
        let mut r = utilify_cbor::tokio::SequenceReader::new(bytes.as_slice());
        r.read_value().await
    });
    assert_eq!(r.unwrap().unwrap(), v);
    assert!(n > 30, "{n} polls");
    assert!(count <= 65_536, "{count} allocations in one poll");
    let mut bad = vec![0xbf];
    bad.extend_from_slice(&bytes[5..]);
    bad.push(0x1c);
    let (r, _, count, _) = polls(async {
        let mut r = utilify_cbor::tokio::SequenceReader::new(bad.as_slice());
        r.read_value().await
    });
    assert_eq!(
        r.unwrap_err(),
        DecodeOptions::STRICT.decode(&bad).unwrap_err()
    );
    assert!(count <= 65_536, "{count} allocations in one poll");
    let (r, n, count, _) = polls(utilify_cbor::tokio::write_value(
        tokio::io::sink(),
        &v,
        &EncodeOptions::DETERMINISTIC,
    ));
    r.unwrap();
    assert!(n > 30, "{n} polls");
    assert!(count <= 65_536, "{count} allocations in one poll");
}

/// Tag-24 content holding a long text item is checked in pieces (UTF-8
/// state carried across pieces, a split code point included).
#[test]
fn tag24_text_is_checked_in_pieces() {
    let text = "é".repeat(4 << 20); // 8 MiB of 2-byte code points
    let mut inner = vec![0x7a];
    inner.extend_from_slice(&(text.len() as u32).to_be_bytes());
    inner.extend_from_slice(text.as_bytes());
    let mut outer = vec![0xd8, 0x18, 0x5a];
    outer.extend_from_slice(&(inner.len() as u32).to_be_bytes());
    outer.extend_from_slice(&inner);
    let opts = DecodeOptions::STRICT.max_item_size(64 << 20);
    let (r, n, _, _) = polls(async {
        let mut r =
            utilify_cbor::tokio::SequenceReader::with_options(outer.as_slice(), opts.clone());
        r.read_value().await
    });
    assert!(r.is_ok());
    assert!(n > 100, "{n} polls");
    // Invalid UTF-8 at the very end is still found.
    let last = outer.len() - 1;
    outer[last] = 0xff;
    let (r, ..) = polls(async {
        let mut r =
            utilify_cbor::tokio::SequenceReader::with_options(outer.as_slice(), opts.clone());
        r.read_value().await
    });
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::InvalidTagContent { tag: 24, .. }
    ));
}
