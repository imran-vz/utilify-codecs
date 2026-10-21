//! Regression tests for library review round 7.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::is_err;
use serde::Serialize;
use serde::ser::{Error as _, SerializeTuple};
use utilify_asn1::serde::{Implicit, Serializer, SetOf, from_slice_with};
use utilify_asn1::{DecodeOptions, EncodeOptions, Encoder, ErrorKind, Time};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

struct Bytes;
impl Serialize for Bytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&[0x80])
    }
}

/// A reserved BIT STRING whose payload has the wrong field type.
struct BadBits;
impl Serialize for BadBits {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct("$utilify_asn1::BitString", &(true, Bytes))
    }
}

/// A reserved value whose payload emits its fields, then fails.
struct FailsLate(&'static str);
impl Serialize for FailsLate {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        struct P;
        impl Serialize for P {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let mut t = s.serialize_tuple(2)?;
                t.serialize_element(&0u8)?;
                t.serialize_element(&Bytes)?;
                Err(S::Error::custom("late failure"))
            }
        }
        s.serialize_newtype_struct(self.0, &P)
    }
}

/// A reserved value declaring two fields and sending three.
struct ThreeOfTwo(&'static str);
impl Serialize for ThreeOfTwo {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        struct P(bool);
        impl Serialize for P {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let mut t = s.serialize_tuple(2)?;
                if self.0 {
                    t.serialize_element(&false)?; // Oid: relative flag
                } else {
                    t.serialize_element(&0u8)?; // BitString: unused bits
                }
                t.serialize_element(&Bytes)?;
                t.serialize_element(&0u8)?;
                t.end()
            }
        }
        s.serialize_newtype_struct(self.0, &P(self.0.ends_with("Oid")))
    }
}

// Finding 1: a failing reserved value leaves no trace.
#[test]
fn reserved_dispatch_is_transactional() {
    for opts in [EncodeOptions::der(), EncodeOptions::cer()] {
        // Inside a public SetOf: the SET is rolled back with it.
        let mut e = Encoder::new(opts);
        {
            let mut s = Serializer::new(&mut e);
            assert!(SetOf(vec![BadBits]).serialize(&mut s).is_err());
        }
        assert_eq!(e.depth(), 0);
        e.null().unwrap();
        assert_eq!(e.finish().unwrap(), [5, 0]);
        // Fields emitted, then an error, inside a buffered SEQUENCE.
        let mut e = Encoder::new(opts);
        e.begin(utilify_asn1::Tag::SEQUENCE).unwrap();
        {
            let mut s = Serializer::new(&mut e);
            assert!(
                FailsLate("$utilify_asn1::BitString")
                    .serialize(&mut s)
                    .is_err()
            );
        }
        if opts.rules == utilify_asn1::Rules::Der {
            // Buffered: rolled back.
            e.null().unwrap();
            e.end().unwrap();
            let out = e.finish().unwrap();
            assert!(!out.windows(2).any(|w| w == [3, 2]), "{out:02x?}");
        } else {
            // CER streams the contents out first: poisoned (documented).
            assert!(e.null().is_err());
        }
        // A small payload (OID) declaring 2 fields and sending 3: nothing is
        // written, even at the top level.
        let mut e = Encoder::new(opts);
        {
            let mut s = Serializer::new(&mut e);
            assert!(ThreeOfTwo("$utilify_asn1::Oid").serialize(&mut s).is_err());
        }
        e.null().unwrap();
        assert_eq!(e.finish().unwrap(), [5, 0]);
        // Inside an IMPLICIT wrapper: the pending tag is gone.
        let mut e = Encoder::new(opts);
        {
            let mut s = Serializer::new(&mut e);
            assert!(Implicit::<_, 3>(BadBits).serialize(&mut s).is_err());
        }
        e.boolean(true).unwrap();
        assert_eq!(e.finish().unwrap(), [1, 1, 0xff]);
    }
    // The documented irreversible case: BIT STRING contents streamed at the
    // top level, then a third field: the encoder is poisoned, not corrupt.
    let mut e = Encoder::new(EncodeOptions::der());
    {
        let mut s = Serializer::new(&mut e);
        assert!(
            ThreeOfTwo("$utilify_asn1::BitString")
                .serialize(&mut s)
                .is_err()
        );
    }
    assert!(e.null().is_err() || e.finish().is_err());
}

fn gen_time_body(n: usize) -> Vec<u8> {
    let mut t = b"20240102030405.".to_vec();
    t.extend(std::iter::repeat_n(b'1', n));
    t.push(b'Z');
    t
}

// Finding 2: implicit time values hit the 64 KiB limit before any copy.
#[test]
fn implicit_time_limit_first() {
    let body = gen_time_body(8 << 20);
    // Implicit primitive [0].
    let mut der = vec![0x80, 0x83];
    der.extend(&(body.len() as u32).to_be_bytes()[1..]);
    der.extend(&body);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        from_slice_with::<Implicit<Time<'_>, 0>>(&der, &DecodeOptions::ber()).map(|_| ())
    });
    assert!(is_err(&r, ErrorKind::LengthLimit, Some(0)), "{r:?}");
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // Implicit constructed [0] of 1000-octet OCTET STRING segments (BER).
    let mut segs = Vec::new();
    for chunk in body.chunks(1000) {
        segs.push(0x04);
        segs.push(0x82);
        segs.extend((chunk.len() as u16).to_be_bytes());
        segs.extend(chunk);
    }
    let mut ber = vec![0xa0, 0x80];
    ber.extend(&segs);
    ber.extend([0, 0]);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        from_slice_with::<Implicit<Time<'_>, 0>>(&ber, &DecodeOptions::ber()).map(|_| ())
    });
    assert!(is_err(&r, ErrorKind::LengthLimit, Some(0)), "{r:?}");
    assert!(stats.peak < 256 * 1024, "{stats:?}");
    // A small implicit time still works.
    let small = gen_time_body(3);
    let mut der = vec![0x80, small.len() as u8];
    der.extend(&small);
    let t = from_slice_with::<Implicit<Time<'_>, 0>>(&der, &DecodeOptions::ber()).unwrap();
    assert_eq!(t.0.as_str(), "20240102030405.111Z");
}
