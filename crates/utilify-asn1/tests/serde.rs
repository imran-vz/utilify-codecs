//! serde data format: the documented mapping, round trips, tagging,
//! OPTIONAL, CHOICE, SET OF, borrowing, and an RFC 5280 certificate.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::borrow::Cow;

use common::{decode_hex, is_err};
use serde::{Deserialize, Serialize};
use utilify_asn1::serde::{
    Enumerated, Explicit, Implicit, RawElement, SetOf, from_slice, from_slice_with, to_vec,
    to_vec_with,
};
use utilify_asn1::{
    BitString, CharString, DecodeOptions, EncodeOptions, ErrorKind, Integer, Oid, StringType, Time,
};

fn h(s: &str) -> Vec<u8> {
    decode_hex(s).unwrap()
}

fn same<T>(_: &T, x: T) -> T {
    x
}

macro_rules! round_trip {
    ($v:expr, $hex:expr) => {{
        let v = $v;
        let der = to_vec(v).unwrap();
        assert_eq!(der, h($hex), "{v:?}");
        let back = same(v, from_slice(&der).unwrap());
        assert!(*v == back, "{v:?}");
        for opts in [
            EncodeOptions::cer(),
            EncodeOptions::ber().indefinite_length(true),
        ] {
            let enc = to_vec_with(v, opts).unwrap();
            let dec = DecodeOptions::with_rules(opts.rules);
            let back = same(v, from_slice_with(&enc, &dec).unwrap());
            assert!(*v == back, "{opts:?}");
        }
    }};
}

#[test]
fn primitives() {
    round_trip!(&true, "01 01 FF");
    round_trip!(&-129i32, "02 02 FF 7F");
    round_trip!(&u64::MAX, "02 09 00 FFFFFFFFFFFFFFFF");
    round_trip!(&i128::MIN, "02 10 80000000000000000000000000000000");
    round_trip!(&1.0f64, "09 03 80 00 01");
    round_trip!(&String::from("é"), "0C 02 C3 A9");
    round_trip!(&'x', "0C 01 78");
    round_trip!(&(), "05 00");
    round_trip!(&serde_bytes_buf(b"ab"), "04 02 61 62");
    // Range checks on decode.
    assert!(is_err(
        &from_slice::<u8>(&h("02 02 01 00")),
        ErrorKind::InvalidValue,
        None
    ));
    assert!(is_err(
        &from_slice::<u8>(&h("02 01 FF")),
        ErrorKind::InvalidValue,
        None
    ));
    // Wrong type.
    assert!(is_err(
        &from_slice::<bool>(&h("02 01 00")),
        ErrorKind::UnexpectedTag,
        Some(0)
    ));
    // Strings decode from any validated string type.
    assert_eq!(from_slice::<String>(&h("13 02 41 42")).unwrap(), "AB");
    assert_eq!(from_slice::<String>(&h("1E 02 20 AC")).unwrap(), "€");
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Bytes(#[serde(with = "bytes_as_octets")] Vec<u8>);

fn serde_bytes_buf(b: &[u8]) -> Bytes {
    Bytes(b.to_vec())
}

mod bytes_as_octets {
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E>(self, v: &[u8]) -> Result<Vec<u8>, E> {
                Ok(v.to_vec())
            }
            fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
                Ok(v)
            }
        }
        d.deserialize_bytes(V)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Record<'a> {
    #[serde(borrow)]
    name: &'a str,
    ok: bool,
    tags: Vec<i32>,
}

#[test]
fn structs_and_borrowing() {
    let r = Record {
        name: "Smith",
        ok: true,
        tags: vec![1, 2],
    };
    let der = to_vec(&r).unwrap();
    assert_eq!(
        der,
        h("30 12 0C 05 536D697468 01 01 FF 30 06 02 01 01 02 01 02")
    );
    let back: Record<'_> = from_slice(&der).unwrap();
    assert_eq!(back, r);
    // The &str borrows the input.
    let p = back.name.as_ptr() as usize;
    assert!((der.as_ptr() as usize..der.as_ptr() as usize + der.len()).contains(&p));
    // Extra components are rejected; missing ones too.
    assert!(is_err(
        &from_slice::<(bool,)>(&h("30 06 01 01 FF 01 01 00")),
        ErrorKind::TrailingData,
        Some(5)
    ));
    assert!(is_err(
        &from_slice::<(bool, bool)>(&h("30 03 01 01 FF")),
        ErrorKind::UnexpectedTag,
        None
    ));
    // Trailing input after the element.
    assert!(is_err(
        &from_slice::<()>(&h("05 00 05 00")),
        ErrorKind::TrailingData,
        Some(2)
    ));
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Opt {
    a: i32,
    b: Explicit<Option<bool>, 0>,
    c: Implicit<Option<i32>, 1>,
    d: Option<String>,
}

#[test]
fn optional_components() {
    let full = Opt {
        a: 1,
        b: Explicit(Some(true)),
        c: Implicit(Some(7)),
        d: Some("x".into()),
    };
    round_trip!(&full, "30 0E 02 01 01 A0 03 01 01 FF 81 01 07 0C 01 78");
    let none = Opt {
        a: 1,
        b: Explicit(None),
        c: Implicit(None),
        d: None,
    };
    round_trip!(&none, "30 03 02 01 01");
    let some_c = Opt {
        a: 1,
        b: Explicit(None),
        c: Implicit(Some(-1)),
        d: None,
    };
    round_trip!(&some_c, "30 06 02 01 01 81 01 FF");
    // An absent untagged OPTIONAL before a present component is refused.
    #[derive(Serialize)]
    struct Bad {
        a: Option<i32>,
        b: i32,
    }
    assert!(is_err(
        &to_vec(&Bad { a: None, b: 1 }),
        ErrorKind::InvalidInput,
        None
    ));
    // A missing mandatory tagged component.
    #[derive(Deserialize, Debug)]
    struct Need {
        _a: Explicit<i32, 3>,
    }
    assert!(is_err(
        &from_slice::<Need>(&h("30 00")),
        ErrorKind::UnexpectedTag,
        None
    ));
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
enum Color {
    Red,
    Green,
    Blue,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
enum Choice {
    Num(i32),
    Pair(bool, bool),
    Named { x: i32 },
    Flag,
}

#[test]
fn enums() {
    round_trip!(&Color::Blue, "0A 01 02");
    round_trip!(&Choice::Num(5), "A0 03 02 01 05");
    round_trip!(&Choice::Pair(true, false), "A1 08 30 06 01 01 FF 01 01 00");
    round_trip!(&Choice::Named { x: 1 }, "A2 05 30 03 02 01 01");
    round_trip!(&Choice::Flag, "0A 01 03");
    round_trip!(&Enumerated(-3), "0A 01 FD");
    // IMPLICIT on a CHOICE is not allowed (X.680 31.2.9).
    let v: Implicit<Choice, 4> = Implicit(Choice::Num(1));
    assert!(is_err(&to_vec(&v), ErrorKind::InvalidInput, None));
}

#[test]
fn set_of_is_sorted() {
    let v = SetOf(vec![300i32, 5, -1]);
    let der = to_vec(&v).unwrap();
    assert_eq!(der, h("31 0A 02 01 05 02 01 FF 02 02 01 2C"));
    let back: SetOf<i32> = from_slice(&der).unwrap();
    assert_eq!(back.0, [5, -1, 300]);
    // A SEQUENCE is not a SET.
    assert!(is_err(
        &from_slice::<SetOf<i32>>(&h("30 03 02 01 05")),
        ErrorKind::UnexpectedTag,
        Some(0)
    ));
}

#[test]
fn typed_values() {
    let oid: Oid = "1.2.840.113549.1.1.11".parse().unwrap();
    round_trip!(&oid, "06 09 2A864886F70D01010B");
    let rel = Oid::parse_relative("8571.3.2").unwrap();
    round_trip!(&rel, "0D 04 C2 7B 03 02");
    round_trip!(&Integer::from(-1i8), "02 01 FF");
    let bits = BitString::from_bits(&[0xa0], 3).unwrap();
    round_trip!(&bits, "03 02 05 A0");
    round_trip!(
        &CharString::new(StringType::Printable, "Hi").unwrap(),
        "13 02 48 69"
    );
    round_trip!(
        &CharString::new(StringType::Bmp, "€").unwrap(),
        "1E 02 20 AC"
    );
    let t = Time::new(utilify_asn1::TimeKind::UtcTime, b"240102030405Z".to_vec()).unwrap();
    round_trip!(&t, "17 0D 3234303130323033303430355A");
    round_trip!(&Implicit::<Oid, 0>(oid.clone()), "80 09 2A864886F70D01010B");
    // Raw elements keep their encoding.
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct AlgId<'a> {
        #[serde(borrow)]
        alg: Oid<'a>,
        #[serde(borrow)]
        params: Option<RawElement<'a>>,
    }
    let a = AlgId {
        alg: oid,
        params: Some(RawElement(Cow::Owned(h("05 00")))),
    };
    let der = to_vec(&a).unwrap();
    assert_eq!(der, h("30 0D 06 09 2A864886F70D01010B 05 00"));
    let back: AlgId<'_> = from_slice(&der).unwrap();
    assert_eq!(back, a);
    assert!(matches!(back.params.unwrap().0, Cow::Borrowed(_)));
}

#[test]
fn ber_constructed_strings_are_concatenated() {
    let ber = h("24 80 04 02 61 62 04 01 63 00 00");
    let s: Bytes = from_slice_with(&ber, &DecodeOptions::ber()).unwrap();
    assert_eq!(s.0, b"abc");
    // Implicitly tagged constructed string, with a bad segment tag.
    let bad = h("A0 80 02 01 61 00 00");
    assert!(from_slice_with::<Implicit<Bytes, 0>>(&bad, &DecodeOptions::ber()).is_err());
    let good = h("A0 80 04 01 61 00 00");
    let v: Implicit<Bytes, 0> = from_slice_with(&good, &DecodeOptions::ber()).unwrap();
    assert_eq!(v.0.0, b"a");
    // DER does not allow it.
    assert!(from_slice::<Implicit<Bytes, 0>>(&h("A0 03 04 01 61")).is_err());
    // Implicitly tagged contents are validated as their type.
    assert!(from_slice::<Implicit<i32, 0>>(&h("80 02 00 01")).is_err());
}

#[test]
fn unsupported_and_maps() {
    let mut m = std::collections::BTreeMap::new();
    m.insert(1, 2);
    assert!(is_err(&to_vec(&m), ErrorKind::Unsupported, None));
}

// RFC 5280 4.1, the parts of a certificate that need no extensions model.
#[derive(Deserialize, Serialize, Debug)]
struct Certificate<'a> {
    #[serde(borrow)]
    tbs: Tbs<'a>,
    signature_algorithm: AlgorithmIdentifier<'a>,
    signature: BitString<'a>,
}

#[derive(Deserialize, Serialize, Debug)]
struct Tbs<'a> {
    version: Explicit<Option<i64>, 0>,
    serial: Integer<'a>,
    #[serde(borrow)]
    signature: AlgorithmIdentifier<'a>,
    issuer: Vec<SetOf<Attribute<'a>>>,
    validity: (Time<'a>, Time<'a>),
    subject: Vec<SetOf<Attribute<'a>>>,
    spki: RawElement<'a>,
    issuer_uid: Implicit<Option<BitString<'a>>, 1>,
    subject_uid: Implicit<Option<BitString<'a>>, 2>,
    extensions: Explicit<Option<RawElement<'a>>, 3>,
}

#[derive(Deserialize, Serialize, Debug)]
struct AlgorithmIdentifier<'a> {
    #[serde(borrow)]
    algorithm: Oid<'a>,
    parameters: Option<RawElement<'a>>,
}

#[derive(Deserialize, Serialize, Debug)]
struct Attribute<'a> {
    #[serde(borrow)]
    kind: Oid<'a>,
    value: CharString<'a>,
}

#[test]
fn rfc5280_certificates() {
    for name in [
        "rsa-cert.der",
        "ec256-cert.der",
        "ec384-cert.der",
        "ed25519-cert.der",
    ] {
        let path = format!(
            "{}/tests/fixtures/openssl/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let der = std::fs::read(path).unwrap();
        let cert: Certificate<'_> = from_slice(&der).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(cert.tbs.version.0, Some(2), "{name}");
        assert!(cert.tbs.extensions.0.is_some());
        let cn = cert
            .tbs
            .subject
            .iter()
            .flat_map(|rdn| rdn.0.iter())
            .find(|a| a.kind.to_dotted() == "2.5.4.3")
            .unwrap();
        assert_eq!(cn.value.as_str(), "test.example");
        // Re-serialising reproduces the DER exactly.
        assert_eq!(to_vec(&cert).unwrap(), der, "{name}");
    }
}

#[test]
fn deep_nesting_on_small_stack() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Nest(bool, Option<Box<Nest>>);
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut v = Nest(true, None);
            for _ in 0..99 {
                v = Nest(false, Some(Box::new(v)));
            }
            let der = to_vec(&v).unwrap();
            let back: Nest = from_slice(&der).unwrap();
            assert_eq!(back, v);
            let deeper = Nest(false, Some(Box::new(Nest(false, Some(Box::new(v))))));
            assert!(is_err(&to_vec(&deeper), ErrorKind::DepthLimit, None));
        })
        .unwrap()
        .join()
        .unwrap();
}
