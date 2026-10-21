//! Regression tests for library review rounds 7–8: a failed read hands its
//! open frames to the budgeted cleanup in constant work; `max_value_nodes`
//! bounds every value (partial ones included) and externalizable bodies
//! made of empty parts.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use utilify_amf::{
    DecodeOptions, ErrorKind, Externalizable, ExternalizableRegistry, PartKind, Parts, amf0, amf3,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// Polls `f` to completion; returns its output and the most allocations
/// any single poll made.
fn finish_counting<T>(mut f: Pin<Box<dyn Future<Output = T> + '_>>) -> (T, usize) {
    let mut most = 0;
    loop {
        let (r, stats) = utilify_alloc_counter::measure(|| {
            f.as_mut().poll(&mut Context::from_waker(Waker::noop()))
        });
        most = most.max(stats.count);
        if let Poll::Ready(v) = r {
            return (v, most);
        }
    }
}

// ---------------------------------------------------------------------------
// HIGH: open frames go to the cleanup in constant work.

/// `depth` nested AMF 3 arrays, each opened with one dense element, then
/// the input ends.
fn truncated_arrays(depth: usize) -> Vec<u8> {
    let mut b = Vec::with_capacity(depth * 3);
    for _ in 0..depth {
        b.extend_from_slice(&[0x09, 0x03, 0x01]);
    }
    b
}

#[test]
fn failed_deep_reads_never_take_their_frames_apart_in_one_poll() {
    let depth = 100_000;
    let opts = DecodeOptions::STRICT.max_depth(depth + 1);
    let bytes = truncated_arrays(depth);

    let mut r = amf3::tokio::Reader::new(bytes.as_slice(), &opts);
    let (res, most) = finish_counting(Box::pin(r.read_value()));
    assert_eq!(res.unwrap_err().kind(), &ErrorKind::UnexpectedEof);
    // Reading allocates per token (at most 1024 tokens a poll) and the
    // cleanup per unit; nothing proportional to the depth.
    assert!(most < 20_000, "{most} allocations in one poll");

    let mut b0 = vec![0x11];
    b0.extend_from_slice(&bytes);
    let mut r = amf0::tokio::Reader::new(b0.as_slice(), &opts);
    let (res, most) = finish_counting(Box::pin(r.read_message()));
    assert_eq!(res.unwrap_err().kind(), &ErrorKind::UnexpectedEof);
    assert!(most < 20_000, "{most} allocations in one poll");

    // AMF 0 frames too: nested strict arrays of one element.
    let mut b = Vec::new();
    for _ in 0..depth {
        b.extend_from_slice(&[0x0A, 0, 0, 0, 1]);
    }
    let mut r = amf0::tokio::Reader::new(b.as_slice(), &opts);
    let (res, most) = finish_counting(Box::pin(r.read_value()));
    assert_eq!(res.unwrap_err().kind(), &ErrorKind::UnexpectedEof);
    assert!(most < 20_000, "{most} allocations in one poll");
}

// ---------------------------------------------------------------------------
// MED: max_value_nodes bounds values, partial ones included.

/// An AMF 3 dynamic anonymous object with `n` members (`k0: null`, …),
/// unterminated.
fn open_dynamic(n: usize) -> Vec<u8> {
    let mut b = vec![0x0A, 0x0B, 0x01];
    for i in 0..n {
        let k = format!("k{i}");
        b.push(((k.len() as u8) << 1) | 1);
        b.extend_from_slice(k.as_bytes());
        b.push(0x01);
    }
    b
}

#[test]
fn max_value_nodes_bounds_shallow_unterminated_values() {
    let opts = DecodeOptions::STRICT.max_value_nodes(1000);
    let bytes = open_dynamic(5000);
    let mut r = amf3::tokio::Reader::new(bytes.as_slice(), &opts);
    let (res, _) = finish_counting(Box::pin(r.read_value()));
    assert_eq!(
        res.unwrap_err().kind(),
        &ErrorKind::NodeLimitExceeded { limit: 1000 }
    );
    let err = amf3::read_value(&mut bytes.as_slice(), &opts).unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::NodeLimitExceeded { limit: 1000 });
    let err = amf3::decode_with(&bytes, &opts).unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::NodeLimitExceeded { limit: 1000 });

    // The same members, terminated, within a large enough limit.
    let mut done = open_dynamic(400);
    done.push(0x01);
    assert!(amf3::decode_with(&done, &opts).is_ok());
}

#[test]
fn max_value_nodes_counts_exactly() {
    // A dense array of `n` nulls: each value counts one and each slot of
    // the array (the empty associative part, each element) one more.
    let n = 50;
    let mut b = vec![0x09, ((n << 1) | 1) as u8, 0x01];
    b.extend(std::iter::repeat_n(0x01, n));
    let needed = (1..=1000)
        .find(|&k| amf3::decode_with(&b, &DecodeOptions::STRICT.max_value_nodes(k)).is_ok())
        .unwrap();
    assert_eq!(needed, 2 * n + 2);
    let err =
        amf3::decode_with(&b, &DecodeOptions::STRICT.max_value_nodes(needed - 1)).unwrap_err();
    assert!(matches!(err.kind(), ErrorKind::NodeLimitExceeded { .. }));

    // AMF 0 counts its own steps and its AVM+ values' together.
    let mut b0 = vec![0x0A, 0, 0, 0, 1, 0x11];
    b0.extend_from_slice(&b);
    let needed0 = (needed..needed + 10)
        .find(|&k| amf0::decode_with(&b0, &DecodeOptions::STRICT.max_value_nodes(k)).is_ok())
        .unwrap();
    // The strict array and its slots, the AVM+ switch, then the AMF 3 steps.
    assert!(
        needed0 > needed && needed0 <= needed + 4,
        "{needed0} vs {needed}"
    );
    let tight = DecodeOptions::STRICT.max_value_nodes(needed0 - 1);
    assert!(matches!(
        amf0::decode_with(&b0, &tight).unwrap_err().kind(),
        ErrorKind::NodeLimitExceeded { .. }
    ));
    assert_eq!(utilify_amf::DEFAULT_MAX_VALUE_NODES, 1 << 20);
    assert_eq!(utilify_amf::DEFAULT_MAX_VALUE_BYTES, 1 << 26);
}

// ---------------------------------------------------------------------------
// MED: empty externalizable parts count against the node limit.

/// A handler asking for empty byte parts forever.
struct Endless;

impl Externalizable for Endless {
    fn next_part(&self, _: &str, _: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        Ok(PartKind::Bytes(0))
    }
}

#[test]
fn empty_externalizable_parts_are_bounded_by_the_node_limit() {
    // An 8-byte message: object marker, inline externalizable traits,
    // class name "E"; the body is empty parts only.
    let bytes = [0x0A, 0x07, 0x03, b'E'];
    let registry = ExternalizableRegistry::new().with("E", Endless);
    let opts = DecodeOptions::STRICT
        .externalizable(registry)
        .max_value_nodes(10_000)
        .max_message_len(8);

    let err = amf3::decode_with(&bytes, &opts).unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::NodeLimitExceeded { limit: 10_000 });

    let mut r = amf3::tokio::Reader::new(&bytes[..], &opts);
    let (res, most) = finish_counting(Box::pin(r.read_message()));
    assert_eq!(
        res.unwrap_err().kind(),
        &ErrorKind::NodeLimitExceeded { limit: 10_000 }
    );
    assert!(most < 20_000, "{most} allocations in one poll");

    let mut r = amf3::tokio::Reader::new(&bytes[..], &opts);
    let (res, _) = finish_counting(Box::pin(r.read_value()));
    assert_eq!(
        res.unwrap_err().kind(),
        &ErrorKind::NodeLimitExceeded { limit: 10_000 }
    );
}
