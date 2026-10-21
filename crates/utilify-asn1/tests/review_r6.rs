//! Regression tests for library review round 6.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::future::Future;
use std::task::{Context, Poll};

use common::{decode_hex, is_err};
use serde::Serialize;
use utilify_asn1::serde::{Implicit, from_slice, to_vec};
use utilify_asn1::{
    DecodeOptions, EncodeOptions, Encoder, ErrorKind, Event, Oid, Reader, Real, StreamReader, Tag,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn events(data: &[u8], opts: &DecodeOptions) -> Result<usize, ErrorKind> {
    let mut r = Reader::new(data, opts);
    let mut n = 0;
    loop {
        match r.next() {
            Ok(None) => return Ok(n),
            Ok(Some(_)) => n += 1,
            Err(e) => return Err(e.kind()),
        }
    }
}

fn stream_events(data: &[u8], opts: &DecodeOptions) -> Result<usize, ErrorKind> {
    struct One<'a>(&'a [u8]);
    impl std::io::Read for One<'_> {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            match (self.0.split_first(), b.first_mut()) {
                (Some((&x, rest)), Some(s)) => {
                    *s = x;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }
    let mut r = StreamReader::new(One(data), opts);
    let mut n = 0;
    loop {
        match r.next() {
            Ok(None) => return Ok(n),
            Ok(Some(Event::Chunk(_))) => {}
            Ok(Some(_)) => n += 1,
            Err(e) => return Err(e.kind()),
        }
    }
}

// Finding 1: UCS-4 / UCS-2 / UTF-8 carries survive feeds of any size (the
// stream fuzzer's input is the first case).
#[test]
fn split_characters_across_segments() {
    let fuzz = decode_hex("3c 80 04 04 24 04 00 00 00 00").unwrap();
    let opts = DecodeOptions::ber().max_buffered_len(3);
    assert_eq!(stream_events(&fuzz, &opts), events(&fuzz, &opts));
    // Two UCS-4 bytes are not a character.
    let half = decode_hex("3c 80 04 01 00 04 01 00 00 00").unwrap();
    assert!(is_err(
        &utilify_asn1::parse(&half, &DecodeOptions::ber()),
        ErrorKind::InvalidValue,
        Some(0)
    ));
    // "A" split 1, 1, 2 bytes is valid.
    let a = decode_hex("3c 80 04 01 00 04 01 00 04 02 00 41 00 00").unwrap();
    assert!(utilify_asn1::parse(&a, &DecodeOptions::ber()).is_ok());
    // BMP "A" and UTF-8 "é" split at every byte.
    for hex in [
        "3e 80 04 01 00 04 01 41 00 00",
        "2c 80 04 01 c3 04 01 a9 00 00",
    ] {
        let v = decode_hex(hex).unwrap();
        assert!(
            utilify_asn1::parse(&v, &DecodeOptions::ber()).is_ok(),
            "{hex}"
        );
        for buffered in [1, 2, 3, 64] {
            let o = DecodeOptions::ber().max_buffered_len(buffered);
            assert_eq!(stream_events(&v, &o), events(&v, &o), "{hex} {buffered}");
        }
    }
}

// Finding 2: human-readable forms are lossless.
#[test]
fn human_readable_is_lossless() {
    for r in [
        Real::from_f64(f64::INFINITY),
        Real::from_f64(f64::NAN),
        Real::from_f64(-0.0),
        Real::new(vec![0x80, 0x00, 0x20, 0, 0, 0, 0, 0, 1]).unwrap(), // 2^53 + 1
        Real::new(b"\x03 1.5E+0".to_vec()).unwrap(),
    ] {
        let json = serde_json::to_string(&r).unwrap();
        let back: Real<'_> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r, "{json}");
    }
    for text in [
        "2.340282366920938463463374607431768211456.1",
        "1.2.115792089237316195423570985008687907853269984665640564039457584007913129639936",
    ] {
        let oid: Oid = text.parse().unwrap();
        assert_eq!(oid.to_string(), text);
        let json = serde_json::to_string(&oid).unwrap();
        let back: Oid<'_> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, oid);
    }
    // Arcs wider than 1024 bits are written and read as hex.
    let mut wide = vec![0x81u8];
    wide.extend(std::iter::repeat_n(0x80, 200));
    wide.push(0x01);
    let mut contents = vec![0x2a];
    contents.extend(&wide);
    let oid = Oid::new(contents).unwrap();
    let text = oid.to_string();
    assert!(text.contains("0x"));
    assert_eq!(text.parse::<Oid>().unwrap(), oid);
    assert_eq!(
        serde_json::from_str::<Oid<'_>>(&serde_json::to_string(&oid).unwrap()).unwrap(),
        oid
    );
    let rel = Oid::parse_relative("340282366920938463463374607431768211456.7").unwrap();
    assert_eq!(rel.to_string(), "340282366920938463463374607431768211456.7");
}

/// A user type with a reserved name and a wrong field type.
#[derive(Serialize)]
#[serde(rename = "$utilify_asn1::BitString")]
struct BadBits((bool, &'static [u8]));

#[derive(Serialize)]
#[serde(rename = "$utilify_asn1::BitString")]
struct TooMany((u8, Bytes, u8));

struct Bytes;
impl Serialize for Bytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&[0x80])
    }
}

#[derive(Serialize)]
struct Wrapped(Implicit<TooMany, 3>, bool);

// Finding 3: payload shapes are strict, and errors leave no state behind.
#[test]
fn payload_shape_is_strict_and_transactional() {
    assert!(is_err(
        &to_vec(&BadBits((true, &[1]))),
        ErrorKind::InvalidInput,
        None
    ));
    let mut e = Encoder::new(EncodeOptions::der());
    {
        let mut s = utilify_asn1::serde::Serializer::new(&mut e);
        assert!(TooMany((0, Bytes, 1)).serialize(&mut s).is_err());
    }
    assert_eq!(e.depth(), 0);
    e.boolean(true).unwrap();
    assert_eq!(e.finish().unwrap(), [1, 1, 0xff]); // nothing written, no tag pending
    let mut e = Encoder::new(EncodeOptions::der());
    {
        let mut s = utilify_asn1::serde::Serializer::new(&mut e);
        assert!(
            Implicit::<_, 3>(TooMany((0, Bytes, 1)))
                .serialize(&mut s)
                .is_err()
        );
    }
    e.boolean(true).unwrap();
    assert_eq!(e.finish().unwrap(), [1, 1, 0xff]);
    assert!(to_vec(&Wrapped(Implicit(TooMany((0, Bytes, 1))), true)).is_err());
}

// Finding 4: the 64 KiB REAL / time limit holds on every path.
#[test]
fn scalar_limit_everywhere() {
    let mut big = vec![0x80, 0x00];
    big.extend(std::iter::repeat_n(0xffu8, 65_535)); // odd mantissa: canonical
    let r = Real::new(big).unwrap();
    let mut e = Encoder::new(EncodeOptions::der());
    assert!(is_err(&e.real_value(&r), ErrorKind::LengthLimit, None));
    let mut e = Encoder::new(EncodeOptions::ber());
    assert!(is_err(
        &e.implicit(Tag::context(0, false)).real_value(&r),
        ErrorKind::LengthLimit,
        None
    ));
    // An implicitly tagged REAL is limited when decoded too.
    let mut der = vec![0x80, 0x83, 0x01, 0x00, 0x01, 0x80, 0x00];
    der.extend(std::iter::repeat_n(0xffu8, 65_535));
    assert!(is_err(
        &from_slice::<Implicit<Real<'_>, 0>>(&der),
        ErrorKind::LengthLimit,
        Some(0)
    ));
}

// Finding 5: SET OF comparisons are budgeted; read_element hands over its
// buffer.
#[test]
fn set_comparison_is_cooperative() {
    let n = 4usize << 20;
    let mut comp = vec![0x04, 0x83];
    comp.extend(&(n as u32).to_be_bytes()[1..]);
    comp.extend(std::iter::repeat_n(7u8, n));
    let body_len = 2 * comp.len();
    let mut der = vec![0x31, 0x83];
    der.extend(&(body_len as u32).to_be_bytes()[1..]);
    der.extend(&comp);
    der.extend(&comp);
    let opts = DecodeOptions::der()
        .max_buffered_len(16 << 20)
        .max_element_len(32 << 20);
    assert!(utilify_asn1::parse(&der, &opts).is_ok());
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut r = utilify_asn1::tokio::StreamReader::new(&der[..], &opts);
    let mut pendings = 0;
    loop {
        let mut f = Box::pin(r.next());
        let done = loop {
            match f.as_mut().poll(&mut cx) {
                Poll::Ready(v) => break v.unwrap().is_none(),
                Poll::Pending => pendings += 1,
            }
        };
        if done {
            break;
        }
    }
    assert!(pendings > 8, "{pendings}");
    // Out of order: the second component smaller.
    let last = der.len() - 1;
    der[last] = 0;
    assert!(is_err(
        &utilify_asn1::parse(&der, &DecodeOptions::der()),
        ErrorKind::NotCanonical,
        None
    ));
    // read_element hands over its buffer: about one copy of the element.
    let good = {
        let mut v = der.clone();
        v[last] = 7;
        v
    };
    let (got, stats) = utilify_alloc_counter::measure(|| {
        let mut r = StreamReader::new(&good[..], &opts);
        r.read_element().unwrap().unwrap().len()
    });
    assert_eq!(got, good.len());
    assert!(stats.peak < 2 * good.len() + (1 << 20), "{stats:?}");
}
