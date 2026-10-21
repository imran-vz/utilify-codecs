//! Regressions for library review round 6: per-poll work and frees after
//! a rejected value, framer closures and writer teardown; no join limit
//! leaking into other serializers; staged tag heads scoped to their
//! payload; bignum join limits on the magnitude only.
#![cfg(feature = "tokio")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::task::{Context, Poll, Waker};

use utilify_cbor::{DecodeOptions, EncodeOptions, ErrorKind, Map, Value};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// One deallocation per unit of work, at most 32 steps of 2,048 units.
const MAX_FREES: usize = 65_536;

/// Polls `f` to completion; returns the output, the number of polls and
/// the most deallocations in one poll.
fn polls<F: std::future::Future>(f: F) -> (F::Output, usize, usize) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    let (mut n, mut frees) = (0, 0);
    loop {
        n += 1;
        let (p, stats) = utilify_alloc_counter::measure(|| f.as_mut().poll(&mut cx));
        frees = frees.max(stats.frees);
        if let Poll::Ready(v) = p {
            return (v, n, frees);
        }
    }
}

/// A value rejected by the end-of-stream check is dropped in bounded steps
/// (tokio and futures).
#[test]
fn values_rejected_by_the_end_check_drop_in_steps() {
    let v = Value::from(vec![Value::from("x"); 200_000]);
    let mut input = utilify_cbor::encode(&v);
    input.push(0x01);
    let (r, _, frees) = polls(utilify_cbor::tokio::read_value(
        &input[..],
        &DecodeOptions::STRICT,
    ));
    assert_eq!(r.unwrap_err().kind(), &ErrorKind::TrailingData);
    assert!(frees <= MAX_FREES, "{frees} frees in one poll");
    #[cfg(feature = "futures-io")]
    {
        let (r, _, frees) = polls(utilify_cbor::futures::read_value(
            &input[..],
            &DecodeOptions::STRICT,
        ));
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::TrailingData);
        assert!(frees <= MAX_FREES, "{frees} frees in one poll");
    }
}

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

/// Deterministic teardown frees pending sort state too: 100,000 nested
/// two-entry maps, the writer failing near the end.
#[test]
fn deterministic_teardown_frees_tasks_in_steps() {
    let mut v = Value::Null;
    for i in 0..100_000u64 {
        let mut m = Map::new();
        m.push(Value::from(i), v);
        m.push(Value::from("k"), 0);
        v = Value::Map(m);
    }
    let len = EncodeOptions::DETERMINISTIC.encode(&v).len();
    let (r, _, frees) = polls(utilify_cbor::tokio::write_value(
        FailAfter { left: len - 1 },
        &v,
        &EncodeOptions::DETERMINISTIC,
    ));
    assert_eq!(r.unwrap_err().kind(), &ErrorKind::Io);
    assert!(frees <= MAX_FREES, "{frees} frees in one poll");
}

/// Deeply nested input (with the depth limit raised) is framed with a
/// bounded number of closures per poll.
#[test]
fn framer_closures_are_bounded() {
    let depth = 1_000_000;
    let mut input = vec![0x81; depth];
    input.push(0x00);
    let opts = DecodeOptions::LENIENT.max_depth(usize::MAX);
    let (r, n, frees) = polls(async {
        let mut r = utilify_cbor::tokio::SequenceReader::with_options(&input[..], opts.clone());
        r.read_raw().await
    });
    assert_eq!(r.unwrap().unwrap().0.len(), depth + 1);
    assert!(n > depth / 65_536, "{n} polls");
    assert!(frees <= MAX_FREES, "{frees} frees in one poll");
}

/// The join limit is an argument (`serialize_with`), not ambient state:
/// other serializers inside a limited serialization are unaffected.
#[cfg(all(feature = "serde", feature = "serde_json"))]
#[test]
fn join_limits_do_not_leak() {
    struct Inner;
    impl serde::Serialize for Inner {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let v = Value::IndefiniteBytes(vec![vec![1; 24], vec![2; 24]]);
            // Unrelated serializations inside this one.
            serde_json::to_vec(&v).map_err(serde::ser::Error::custom)?;
            utilify_cbor::to_vec(&v).map_err(serde::ser::Error::custom)?;
            s.serialize_u8(1)
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut w = utilify_cbor::tokio::SequenceWriter::new(Vec::new(), EncodeOptions::PREFERRED)
        .max_item_size(16);
    rt.block_on(w.serialize(&Inner)).unwrap();
    assert_eq!(w.into_inner(), [0x01]);
}

/// Staged tag heads are dropped when their payload fails, however it
/// fails.
#[cfg(feature = "serde")]
#[test]
fn staged_tag_heads_are_scoped() {
    use serde::Serialize;
    struct Abort;
    impl Serialize for Abort {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeTuple;
            let mut t = s.serialize_tuple(2)?;
            t.serialize_element(&1u64)?;
            Err(serde::ser::Error::custom("aborted before content"))
        }
    }
    struct Named<T>(&'static str, T);
    impl<T: Serialize> Serialize for Named<T> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_newtype_struct(self.0, &self.1)
        }
    }
    let mut ser = utilify_cbor::Serializer::new(Vec::new());
    assert!(
        Named("$utilify_cbor::Tagged", Abort)
            .serialize(&mut ser)
            .is_err()
    );
    assert!(ser.get_ref().is_empty());
    2u8.serialize(&mut ser).unwrap();
    assert_eq!(ser.into_inner(), [0x02]);
}

/// A chunked bignum's limit counts only the magnitude actually joined
/// (leading zeros dropped, §3.4.3).
#[cfg(feature = "serde")]
#[test]
fn bignum_limits_count_the_magnitude() {
    let mut mag = vec![0u8; 32];
    mag.extend(1..=17u8);
    let opts = EncodeOptions::PREFERRED.max_item_size(32);
    let definite = Value::Tag(utilify_cbor::TaggedValue::new(2, Value::Bytes(mag.clone())));
    let chunked = Value::Tag(utilify_cbor::TaggedValue::new(
        2,
        Value::IndefiniteBytes(vec![mag[..20].to_vec(), mag[20..].to_vec()]),
    ));
    let a = utilify_cbor::to_vec(&definite.serialize_with(&opts)).unwrap();
    let b = utilify_cbor::to_vec(&chunked.serialize_with(&opts)).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.len(), 1 + 1 + 17); // tag, length, magnitude
    let tiny = EncodeOptions::PREFERRED.max_item_size(16);
    assert!(utilify_cbor::to_vec(&chunked.serialize_with(&tiny)).is_err());
}
