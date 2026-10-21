//! Regression tests for library review round 8: serde staging validates and
//! bounds before copying.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::is_err;
use utilify_asn1::serde::to_writer_with;
use utilify_asn1::{EncodeOptions, ErrorKind, Oid, Time, TimeKind};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn opts_all() -> [EncodeOptions; 3] {
    [
        EncodeOptions::der().max_buffered_len(1024),
        EncodeOptions::cer().max_buffered_len(1024),
        EncodeOptions::ber().max_buffered_len(1024),
    ]
}

#[test]
fn oversized_time_is_refused_before_copying() {
    let mut raw = b"20240102030405.".to_vec();
    raw.extend(std::iter::repeat_n(b'x', 8 << 20)); // invalid and too long
    let t = Time {
        kind: TimeKind::GeneralizedTime,
        raw: raw.into(),
    };
    for opts in opts_all() {
        let (r, stats) =
            utilify_alloc_counter::measure(|| to_writer_with(std::io::sink(), &t, opts));
        assert!(is_err(&r, ErrorKind::LengthLimit, None), "{r:?}");
        assert!(stats.peak < 64 * 1024, "{opts:?} {stats:?}");
    }
}

#[test]
fn invalid_oid_is_refused_before_copying() {
    // Contents ending in an incomplete subidentifier: invalid, 8 MiB.
    let bad = Oid::from_contents(Box::leak(vec![0x81u8; 8 << 20].into_boxed_slice()));
    for opts in opts_all() {
        let (r, stats) =
            utilify_alloc_counter::measure(|| to_writer_with(std::io::sink(), &bad, opts));
        assert!(r.is_err());
        assert!(stats.peak < 64 * 1024, "{opts:?} {stats:?}");
    }
    // A small invalid OID is refused by validation, not by the limit.
    let small = Oid::from_contents(&[0x2a, 0x81]);
    let r = to_writer_with(std::io::sink(), &small, EncodeOptions::der());
    assert!(is_err(&r, ErrorKind::InvalidValue, None), "{r:?}");
}

#[test]
fn large_valid_oid_hits_the_staging_limit() {
    let mut contents = vec![0x2au8];
    contents.extend(std::iter::repeat_n(0x01u8, 32 << 20));
    let oid = Oid::new(contents).unwrap();
    for opts in opts_all() {
        let (r, stats) =
            utilify_alloc_counter::measure(|| to_writer_with(std::io::sink(), &oid, opts));
        assert!(is_err(&r, ErrorKind::LengthLimit, None), "{r:?}");
        assert!(stats.peak < 64 * 1024, "{opts:?} {stats:?}");
    }
    // Up to 64 KiB goes through and round-trips.
    let mut contents = vec![0x2au8];
    contents.extend(std::iter::repeat_n(0x01u8, 60 * 1024));
    let oid = Oid::new(contents).unwrap();
    let der = utilify_asn1::serde::to_vec(&oid).unwrap();
    assert_eq!(
        utilify_asn1::serde::from_slice::<Oid<'_>>(&der).unwrap(),
        oid
    );
}
