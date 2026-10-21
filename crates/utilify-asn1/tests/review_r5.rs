//! Regression tests for library review round 5: the private serde protocol
//! (foreign formats round-trip), streaming capture, I/O retry, cooperative
//! validation.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::borrow::Cow;
use std::future::Future;
use std::io::Read;
use std::task::{Context, Poll};

use common::is_err;
use serde::{Deserialize, Serialize};
use utilify_asn1::serde::{APPLICATION, Enumerated, Explicit, Implicit, RawElement, SetOf, to_vec};
use utilify_asn1::{
    BitString, CharString, DecodeOptions, ErrorKind, Integer, Oid, Real, StreamReader, StringType,
    Time, TimeKind,
};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct All<'a> {
    #[serde(borrow)]
    bits3: BitString<'a>,
    #[serde(borrow)]
    bits8: BitString<'a>,
    #[serde(borrow)]
    utf8: CharString<'a>,
    #[serde(borrow)]
    printable: CharString<'a>,
    #[serde(borrow)]
    bmp: CharString<'a>,
    #[serde(borrow)]
    teletex: CharString<'a>,
    #[serde(borrow)]
    big: Integer<'a>,
    #[serde(borrow)]
    oid: Oid<'a>,
    #[serde(borrow)]
    rel: Oid<'a>,
    #[serde(borrow)]
    real: Real<'a>,
    #[serde(borrow)]
    utc: Time<'a>,
    #[serde(borrow)]
    gen_time: Time<'a>,
    en: Enumerated,
    #[serde(borrow)]
    raw: RawElement<'a>,
    set: SetOf<u8>,
    some: Explicit<Option<u8>, 5>,
    app: Implicit<u16, 7, APPLICATION>,
    none: Explicit<Option<u8>, 6>,
}

fn sample() -> All<'static> {
    All {
        bits3: BitString::from_bits(&[0xa0], 3).unwrap(),
        bits8: BitString::from_bytes(vec![0xa0]),
        utf8: CharString::new(StringType::Utf8, "é").unwrap(),
        printable: CharString::new(StringType::Printable, "Hi").unwrap(),
        bmp: CharString::new(StringType::Bmp, "€").unwrap(),
        teletex: CharString::new(StringType::Teletex, "ab").unwrap(),
        big: Integer::from(i128::MIN),
        oid: "1.2.840.113549".parse().unwrap(),
        rel: Oid::parse_relative("8571.3.2").unwrap(),
        real: Real::from_f64(1.5),
        utc: Time::new(TimeKind::UtcTime, b"240102030405Z".to_vec()).unwrap(),
        gen_time: Time::new(TimeKind::GeneralizedTime, b"20240102030405Z".to_vec()).unwrap(),
        en: Enumerated(-3),
        raw: RawElement(Cow::Owned(vec![5, 0])),
        set: SetOf(vec![1, 2]),
        some: Explicit(Some(9)),
        app: Implicit(300),
        none: Explicit(None),
    }
}

// Finding 1: every value type round-trips through foreign formats, with its
// metadata (BIT STRING unused bits, string types, OID kind, time kind).
#[test]
fn foreign_formats_round_trip() {
    let v = sample();
    let json = serde_json::to_string(&v).unwrap();
    let back: All<'_> = serde_json::from_str(&json).unwrap();
    assert_eq!(back, v, "{json}");
    let bin = bincode::serialize(&v).unwrap();
    let back: All<'_> = bincode::deserialize(&bin).unwrap();
    assert_eq!(back, v);
    // And through this crate (TeletexString is not validated, so DER needs
    // the opt-in on both sides).
    let der = utilify_asn1::serde::to_vec_with(
        &v,
        utilify_asn1::EncodeOptions::der().allow_unvalidated_strings(true),
    )
    .unwrap();
    let back: All<'_> = utilify_asn1::serde::from_slice_with(
        &der,
        &DecodeOptions::der().allow_unvalidated_strings(true),
    )
    .unwrap();
    assert_eq!(back, v);
    assert!(to_vec(&v).is_err());
    // 3-bit and 8-bit BIT STRINGs stay distinct everywhere.
    assert_ne!(
        bincode::serialize(&v.bits3).unwrap(),
        bincode::serialize(&v.bits8).unwrap()
    );
    assert_ne!(
        serde_json::to_string(&v.bits3).unwrap(),
        serde_json::to_string(&v.bits8).unwrap()
    );
}

/// A user type that misuses the reserved prefix.
#[derive(Serialize)]
#[serde(rename = "$utilify_asn1::bits::5")]
struct FakeBits(#[serde(with = "serde_bytes_compat")] Vec<u8>);

/// A user type that copies a reserved name with the wrong payload.
#[derive(Serialize)]
#[serde(rename = "$utilify_asn1::BitString")]
struct FakeBitString(bool);

mod serde_bytes_compat {
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }
}

#[derive(Serialize)]
struct Holder {
    fake: FakeBitString,
    #[serde(with = "serde_bytes_compat")]
    data: Vec<u8>,
}

// Finding 5: reserved names are checked; nothing leaks.
#[test]
fn reserved_names_are_checked() {
    assert!(is_err(
        &to_vec(&FakeBits(vec![1, 2])),
        ErrorKind::InvalidInput,
        None
    ));
    assert!(is_err(
        &to_vec(&FakeBitString(true)),
        ErrorKind::InvalidInput,
        None
    ));
    let h = Holder {
        fake: FakeBitString(true),
        data: vec![1],
    };
    assert!(is_err(&to_vec(&h), ErrorKind::InvalidInput, None));
    // Foreign formats see an ordinary newtype.
    assert_eq!(serde_json::to_string(&FakeBitString(true)).unwrap(), "true");
}

// Finding 2: the capture limit counts only the element, not read-ahead.
#[test]
fn capture_counts_only_the_element() {
    let data: Vec<u8> = std::iter::repeat_n([5u8, 0], 100).flatten().collect();
    let opts = DecodeOptions::der().max_element_len(16);
    let mut r = StreamReader::new(&data[..], &opts);
    for _ in 0..100 {
        assert_eq!(r.read_element().unwrap().as_deref(), Some(&[5u8, 0][..]));
    }
    assert_eq!(r.read_element().unwrap(), None);
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut r = utilify_asn1::tokio::StreamReader::new(&data[..], &opts);
    for _ in 0..100 {
        let mut f = Box::pin(r.read_element());
        let got = loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                break v;
            }
        };
        assert_eq!(got.unwrap().as_deref(), Some(&[5u8, 0][..]));
    }
    // A long element is still refused.
    let mut long = vec![4u8, 20];
    long.extend([0u8; 20]);
    let mut r = StreamReader::new(&long[..], &opts);
    assert!(is_err(&r.read_element(), ErrorKind::LengthLimit, None));
}

/// `30 80`, then one WouldBlock, then `05 00 00 00`.
struct Hiccup {
    step: u8,
}

impl Read for Hiccup {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.step += 1;
        let chunk: &[u8] = match self.step {
            1 => &[0x30, 0x80],
            2 => return Err(std::io::ErrorKind::WouldBlock.into()),
            3 => &[5, 0, 0, 0],
            _ => &[],
        };
        buf[..chunk.len()].copy_from_slice(chunk);
        Ok(chunk.len())
    }
}

// Finding 3: I/O errors are retryable.
#[test]
fn io_errors_are_retryable() {
    let mut r = StreamReader::new(Hiccup { step: 0 }, &DecodeOptions::ber());
    assert!(is_err(&r.read_element(), ErrorKind::Io, None));
    assert_eq!(
        r.read_element().unwrap().as_deref(),
        Some(&[0x30, 0x80, 5, 0, 0, 0][..])
    );
    let mut r = StreamReader::new(Hiccup { step: 0 }, &DecodeOptions::ber());
    assert!(r.next().unwrap().is_some()); // Start
    assert!(is_err(&r.next(), ErrorKind::Io, None));
    assert!(r.next().unwrap().is_some()); // NULL
    // Malformed data stays an error.
    let mut r = StreamReader::new(&[0x02u8, 0][..], &DecodeOptions::der());
    assert!(r.next().is_err());
    assert!(r.next().is_err());
}

// Finding 4: validating a long string yields to the executor.
#[test]
fn long_validation_is_cooperative() {
    let mut der = vec![0x13, 0x83];
    let n = 8usize << 20;
    der.extend(&(n as u32).to_be_bytes()[1..]);
    der.extend(std::iter::repeat_n(b'A', n));
    let opts = DecodeOptions::der().max_buffered_len(16 << 20);
    let mut cx = Context::from_waker(std::task::Waker::noop());
    {
        let mut r = utilify_asn1::tokio::StreamReader::new(&der[..], &opts);
        let mut f = Box::pin(r.next());
        let mut pendings = 0;
        let got = loop {
            match f.as_mut().poll(&mut cx) {
                Poll::Ready(v) => break v,
                Poll::Pending => pendings += 1,
            }
        };
        assert!(
            matches!(got, Ok(Some(utilify_asn1::Event::Primitive(_, c))) if c.len() == n),
            "{:?}",
            got.as_ref()
                .map(|e| e.as_ref().map(|e| e.header().copied()))
        );
        assert!(pendings > 0);
    }
    // The slice reader gives the same result.
    assert!(utilify_asn1::parse(&der, &DecodeOptions::der()).is_ok());
    // An invalid byte far into the string is still found.
    let last = der.len() - 1;
    der[last] = b'@';
    assert!(is_err(
        &utilify_asn1::parse(&der, &DecodeOptions::der()),
        ErrorKind::InvalidValue,
        Some(0)
    ));
}
