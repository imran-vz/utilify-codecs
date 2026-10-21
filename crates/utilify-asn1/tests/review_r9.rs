//! Regression tests for library review round 9.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::is_err;
use utilify_asn1::serde::{Implicit, from_slice, to_vec};
use utilify_asn1::{EncodeOptions, Encoder, ErrorKind, Oid, TimeFields};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

// Finding 1: field-based time encoding checks before it allocates.
#[test]
fn time_fields_checked_first() {
    let long = TimeFields::utc(2024, 1, 2, 3, 4, 5).with_fraction("1".repeat(8 << 20));
    let bad = TimeFields::utc(2024, 1, 2, 3, 4, 5).with_fraction("x".repeat(8 << 20));
    for opts in [
        EncodeOptions::der(),
        EncodeOptions::cer(),
        EncodeOptions::ber(),
    ] {
        let opts = opts.max_buffered_len(1024);
        let mut e = Encoder::new(opts);
        let (r, stats) = utilify_alloc_counter::measure(|| e.generalized_time(&long));
        assert!(is_err(&r, ErrorKind::LengthLimit, None), "{r:?}");
        assert!(stats.peak < 4096, "{stats:?}");
        let (r, stats) = utilify_alloc_counter::measure(|| e.generalized_time(&bad));
        assert!(r.is_err());
        assert!(stats.peak < 4096, "{stats:?}");
    }
    // A short invalid fraction is refused before it is written.
    let short = TimeFields::utc(2024, 1, 2, 3, 4, 5).with_fraction("1x");
    let mut e = Encoder::new(EncodeOptions::der());
    assert!(is_err(
        &e.generalized_time(&short),
        ErrorKind::InvalidInput,
        None
    ));
    let ok = TimeFields::utc(2024, 1, 2, 3, 4, 5).with_fraction("25");
    e.generalized_time(&ok).unwrap();
    assert_eq!(e.finish().unwrap(), b"\x18\x1220240102030405.25Z");
}

fn oid_of(len: usize, relative: bool) -> Oid<'static> {
    let mut c = vec![0x2au8];
    c.extend(std::iter::repeat_n(0x01u8, len - 1));
    if relative {
        Oid::new_relative(c).unwrap()
    } else {
        Oid::new(c).unwrap()
    }
}

/// DER of a primitive with `first` identifier octet and `contents`.
fn tlv(first: u8, contents: &[u8]) -> Vec<u8> {
    let mut v = vec![first];
    utilify_asn1::encode_length(contents.len(), &mut v);
    v.extend_from_slice(contents);
    v
}

// Finding 2: the serde OID limit applies in both directions.
#[test]
fn serde_oid_limit_is_symmetric() {
    for relative in [false, true] {
        let tag = if relative { 0x0d } else { 0x06 };
        // 65,536 octets: both ways.
        let ok = oid_of(65_536, relative);
        let der = to_vec(&ok).unwrap();
        assert_eq!(from_slice::<Oid<'_>>(&der).unwrap(), ok);
        let imp = to_vec(&Implicit::<_, 0>(ok.clone())).unwrap();
        let back = from_slice::<Implicit<Oid<'_>, 0>>(&imp).unwrap();
        assert_eq!(back.0.as_bytes(), ok.as_bytes());
        // 65,537 octets: refused both ways.
        let big = oid_of(65_537, relative);
        assert!(is_err(&to_vec(&big), ErrorKind::LengthLimit, None));
        let der = tlv(tag, big.as_bytes());
        assert!(is_err(
            &from_slice::<Oid<'_>>(&der),
            ErrorKind::LengthLimit,
            Some(0)
        ));
        let imp = tlv(0x80, big.as_bytes());
        assert!(is_err(
            &from_slice::<Implicit<Oid<'_>, 0>>(&imp),
            ErrorKind::LengthLimit,
            Some(0)
        ));
        // The core APIs are not bound by the serde limit.
        let mut e = Encoder::new(EncodeOptions::der());
        e.oid(&big).unwrap();
        let out = e.finish().unwrap();
        assert!(utilify_asn1::parse(&out, &utilify_asn1::DecodeOptions::der()).is_ok());
    }
}
