//! The document `Serializer`'s error contract, method by method: (a) a
//! stored data error is returned first, before any payload is visited or a
//! shape is refused; (b) a record left open by `write_field` is refused;
//! and every compound method and finaliser keeps reporting the first
//! error.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::cell::Cell;

use serde::ser::{
    Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeTuple, SerializeTupleStruct,
    Serializer as _,
};
use utilify_csv::{Error, ErrorKind, Result, Serializer, WriteOptions, Writer};

/// A payload that records whether it was visited.
struct Probe<'a>(&'a Cell<bool>);

impl Serialize for Probe<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        self.0.set(true);
        s.serialize_str("payload")
    }
}

type Call = for<'w> fn(Serializer<'w, Vec<u8>>, &Cell<bool>) -> Result<()>;

fn calls() -> Vec<(&'static str, Call)> {
    vec![
        ("bool", |s, _| s.serialize_bool(true)),
        ("i8", |s, _| s.serialize_i8(1)),
        ("i16", |s, _| s.serialize_i16(1)),
        ("i32", |s, _| s.serialize_i32(1)),
        ("i64", |s, _| s.serialize_i64(1)),
        ("i128", |s, _| s.serialize_i128(1)),
        ("u8", |s, _| s.serialize_u8(1)),
        ("u16", |s, _| s.serialize_u16(1)),
        ("u32", |s, _| s.serialize_u32(1)),
        ("u64", |s, _| s.serialize_u64(1)),
        ("u128", |s, _| s.serialize_u128(1)),
        ("f32", |s, _| s.serialize_f32(1.0)),
        ("f64", |s, _| s.serialize_f64(1.0)),
        ("char", |s, _| s.serialize_char('c')),
        ("str", |s, _| s.serialize_str("s")),
        ("bytes", |s, _| s.serialize_bytes(b"b")),
        ("none", |s, _| s.serialize_none()),
        ("some", |s, v| s.serialize_some(&Probe(v))),
        ("unit", |s, _| s.serialize_unit()),
        ("unit_struct", |s, _| s.serialize_unit_struct("U")),
        ("unit_variant", |s, _| s.serialize_unit_variant("E", 0, "A")),
        ("newtype_struct", |s, v| {
            s.serialize_newtype_struct("N", &Probe(v))
        }),
        ("newtype_variant", |s, v| {
            s.serialize_newtype_variant("E", 0, "A", &Probe(v))
        }),
        ("seq", |s, _| s.serialize_seq(None).map(|_| ())),
        ("tuple", |s, _| s.serialize_tuple(1).map(|_| ())),
        ("tuple_struct", |s, _| {
            s.serialize_tuple_struct("T", 1).map(|_| ())
        }),
        ("tuple_variant", |s, _| {
            s.serialize_tuple_variant("E", 0, "A", 1).map(|_| ())
        }),
        ("map", |s, _| s.serialize_map(None).map(|_| ())),
        ("struct", |s, _| s.serialize_struct("S", 1).map(|_| ())),
        ("struct_variant", |s, _| {
            s.serialize_struct_variant("E", 0, "A", 1).map(|_| ())
        }),
        ("collect_str", |s, _| s.collect_str(&"text")),
    ]
}

fn poisoned() -> (Writer<Vec<u8>>, Error) {
    let mut w = Writer::from_writer(Vec::new());
    let e = w.serialize(&("a", "\0")).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }));
    (w, e)
}

/// (a) For every method, a stored error is returned first, and no payload
/// is visited.
#[test]
fn stored_error_first_for_every_method() {
    for (name, call) in calls() {
        let (mut w, e) = poisoned();
        let visited = Cell::new(false);
        let r = call(Serializer::new(&mut w), &visited);
        assert_eq!(r.unwrap_err(), e, "{name}");
        assert!(!visited.get(), "{name}: payload visited");
        assert_eq!(w.flush().unwrap_err(), e, "{name}: flush");
    }
}

/// (b) For every method, an open record is refused (stickily), and no
/// payload is visited.
#[test]
fn open_record_refused_for_every_method() {
    let opts = WriteOptions::RFC4180.has_headers(false).flexible(true);
    for (name, call) in calls() {
        let mut w = Writer::new(Vec::new(), &opts).unwrap();
        w.write_field("open").unwrap();
        let visited = Cell::new(false);
        let e = call(Serializer::new(&mut w), &visited).unwrap_err();
        assert!(e.to_string().contains("already open"), "{name}: {e}");
        assert!(!visited.get(), "{name}: payload visited");
        assert_eq!(w.end_record().unwrap_err(), e, "{name}: end_record");
        assert_eq!(w.write_field("x").unwrap_err(), e, "{name}: write_field");
        assert_eq!(w.flush().unwrap_err(), e, "{name}: flush");
    }
}

/// Sequences, tuples and tuple structs: after an element fails, every later
/// element and the finaliser return that error.
#[test]
fn sequence_finalisers_report_the_error() {
    let mut w = Writer::from_writer(Vec::new());
    let mut seq = Serializer::new(&mut w).serialize_seq(None).unwrap();
    let e = SerializeSeq::serialize_element(&mut seq, &("a", "\0")).unwrap_err();
    assert_eq!(
        SerializeSeq::serialize_element(&mut seq, &("b",)).unwrap_err(),
        e
    );
    assert_eq!(SerializeSeq::end(seq).unwrap_err(), e);
    assert_eq!(w.flush().unwrap_err(), e);

    let mut w = Writer::from_writer(Vec::new());
    let mut t = Serializer::new(&mut w).serialize_tuple(2).unwrap();
    let e = SerializeTuple::serialize_element(&mut t, &("a", "\0")).unwrap_err();
    assert_eq!(
        SerializeTuple::serialize_element(&mut t, &("b",)).unwrap_err(),
        e
    );
    assert_eq!(SerializeTuple::end(t).unwrap_err(), e);

    let mut w = Writer::from_writer(Vec::new());
    let mut t = Serializer::new(&mut w)
        .serialize_tuple_struct("T", 2)
        .unwrap();
    let e = SerializeTupleStruct::serialize_field(&mut t, &("a", "\0")).unwrap_err();
    assert_eq!(
        SerializeTupleStruct::serialize_field(&mut t, &("b",)).unwrap_err(),
        e
    );
    assert_eq!(SerializeTupleStruct::end(t).unwrap_err(), e);
}

/// Maps and structs: a field that fails while gathered is stored in the
/// writer: every later method, the finaliser, flush and the next document
/// return it, and nothing is written.
#[test]
fn gathering_failures_are_sticky() {
    let opts = WriteOptions::RFC4180.max_record_len(4).has_headers(false);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    let mut m = Serializer::new(&mut w).serialize_map(None).unwrap();
    m.serialize_key("x").unwrap();
    let e = m.serialize_value("12345").unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::LimitExceeded { .. }));
    assert!(e.position().is_some());
    assert_eq!(m.serialize_key("y").unwrap_err(), e);
    assert_eq!(m.serialize_value("1").unwrap_err(), e);
    assert_eq!(m.serialize_entry("z", "1").unwrap_err(), e);
    assert_eq!(SerializeMap::end(m).unwrap_err(), e);
    assert_eq!(w.flush().unwrap_err(), e);
    let next = std::collections::BTreeMap::from([("k", "1")]);
    assert_eq!(next.serialize(Serializer::new(&mut w)).unwrap_err(), e);
    let out = w.into_inner().unwrap_err().into_writer();
    drop(out);

    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    let mut st = Serializer::new(&mut w).serialize_struct("S", 2).unwrap();
    let e = st.serialize_field("x", "12345").unwrap_err();
    assert_eq!(st.serialize_field("y", "1").unwrap_err(), e);
    assert_eq!(st.skip_field("z").unwrap_err(), e);
    assert_eq!(SerializeStruct::end(st).unwrap_err(), e);
    assert_eq!(w.flush().unwrap_err(), e);
}

/// The reviewer's three reproducers.
#[test]
fn review_round7_reproducers() {
    #[derive(serde::Serialize)]
    struct X<'a> {
        x: &'a str,
    }
    let opts = WriteOptions::RFC4180.max_record_len(4).has_headers(false);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    let e = X { x: "12345" }
        .serialize(Serializer::new(&mut w))
        .unwrap_err();
    assert_eq!(
        X { x: "1" }.serialize(Serializer::new(&mut w)).unwrap_err(),
        e
    );
    assert_eq!(w.flush().unwrap_err(), e);

    let (mut w, e) = poisoned();
    let visited = Cell::new(false);
    assert_eq!(
        Some(Probe(&visited))
            .serialize(Serializer::new(&mut w))
            .unwrap_err(),
        e
    );
    assert!(!visited.get());
}
