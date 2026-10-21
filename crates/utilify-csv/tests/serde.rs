//! Serde: rows into structs by header name or position (borrowing from
//! slice input), structs into rows with a header, and errors with the
//! record and field.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use utilify_csv::{
    ByteRecord, Deserializer, ErrorKind, Position, QuoteStyle, ReadOptions, Reader, SliceReader,
    StringRecord, WriteOptions, Writer, from_reader, from_slice, from_str, to_string, to_vec,
};

#[derive(Debug, PartialEq, Serialize, Deserialize, Clone)]
#[serde(rename_all = "lowercase")]
enum Color {
    Red,
    Green,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, Clone)]
struct Row {
    id: u32,
    name: String,
    price: f64,
    ok: bool,
    note: Option<String>,
    color: Color,
}

const TABLE: &str = "id,name,price,ok,note,color\r\n\
                     1,Widget,2.5,true,,red\r\n\
                     2,\"Gadget, XL\",10,false,fragile,green\r\n";

fn rows() -> Vec<Row> {
    vec![
        Row {
            id: 1,
            name: "Widget".into(),
            price: 2.5,
            ok: true,
            note: None,
            color: Color::Red,
        },
        Row {
            id: 2,
            name: "Gadget, XL".into(),
            price: 10.0,
            ok: false,
            note: Some("fragile".into()),
            color: Color::Green,
        },
    ]
}

#[test]
fn round_trip_by_name() {
    let got: Vec<Row> = from_str(TABLE).unwrap();
    assert_eq!(got, rows());
    assert_eq!(to_string(&rows()).unwrap(), TABLE);
    let back: Vec<Row> = from_str(&to_string(&rows()).unwrap()).unwrap();
    assert_eq!(back, rows());
    let from_io: Vec<Row> = from_reader(TABLE.as_bytes()).unwrap();
    assert_eq!(from_io, rows());
    assert_eq!(from_slice::<Vec<Row>>(TABLE.as_bytes()).unwrap(), rows());
}

#[test]
fn header_order_does_not_matter() {
    #[derive(Deserialize, Debug, PartialEq)]
    struct P {
        a: u8,
        b: u8,
    }
    let got: Vec<P> = from_str("b,x,a\r\n2,9,1\r\n").unwrap();
    assert_eq!(got, [P { a: 1, b: 2 }]);
    // A missing column is an error, unless the field is optional.
    let e = from_str::<Vec<P>>("a\r\n1\r\n").unwrap_err();
    assert!(e.to_string().contains("missing field `b`"), "{e}");
    #[derive(Deserialize, Debug, PartialEq)]
    struct Q {
        a: u8,
        b: Option<u8>,
    }
    assert_eq!(
        from_str::<Vec<Q>>("a\r\n1\r\n").unwrap(),
        [Q { a: 1, b: None }]
    );
}

#[test]
fn by_position_without_headers() {
    let opts = ReadOptions::RFC4180.has_headers(false);
    let mut de = Deserializer::from_str("1,x\r\n2,y\r\n", &opts).unwrap();
    let got = Vec::<(u8, String)>::deserialize(&mut de).unwrap();
    assert_eq!(got, [(1, "x".to_owned()), (2, "y".to_owned())]);
    #[derive(Deserialize, Debug, PartialEq)]
    struct P {
        a: u8,
        b: char,
    }
    let mut de = Deserializer::from_str("1,x\r\n", &opts).unwrap();
    assert_eq!(
        Vec::<P>::deserialize(&mut de).unwrap(),
        [P { a: 1, b: 'x' }]
    );
    // A map needs a header.
    let mut de = Deserializer::from_str("1,x\r\n", &opts).unwrap();
    assert!(Vec::<HashMap<String, String>>::deserialize(&mut de).is_err());
    // A single scalar from a one-field record.
    let mut de = Deserializer::from_str("5\r\n6\r\n", &opts).unwrap();
    assert_eq!(Vec::<u64>::deserialize(&mut de).unwrap(), [5, 6]);
}

#[test]
fn borrowed_fields() {
    #[derive(Deserialize, Debug)]
    struct B<'a> {
        #[serde(borrow)]
        name: Cow<'a, str>,
        raw: &'a [u8],
    }
    let text = "name,raw\r\nplain,x\r\n\"say \"\"hi\"\"\",\"q,r\"\r\n";
    let got: Vec<B> = from_str(text).unwrap();
    // Contiguous fields borrow, doubled quotes are unescaped into an owned
    // string.
    assert!(matches!(got[0].name, Cow::Borrowed("plain")));
    assert!(matches!(&got[1].name, Cow::Owned(s) if s == "say \"hi\""));
    assert_eq!(got[1].raw, b"q,r");
    // `&str` borrows too; a field that needs unescaping cannot.
    #[derive(Deserialize, Debug)]
    struct S<'a> {
        name: &'a str,
    }
    let ok: Vec<S> = from_str("name\r\n\"a,b\"\r\n").unwrap();
    assert_eq!(ok[0].name, "a,b");
    assert!(from_str::<Vec<S>>("name\r\n\"a\"\"b\"\r\n").is_err());
    // Borrowed maps, header names included.
    let m: Vec<BTreeMap<&str, &str>> = from_str("k,v\r\n1,2\r\n").unwrap();
    assert_eq!(m[0]["k"], "1");
}

#[test]
fn errors_carry_record_and_field() {
    let e = from_str::<Vec<Row>>(
        "id,name,price,ok,note,color\r\n1,a,1,true,,red\r\n2,b,x,true,,red\r\n",
    )
    .unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Deserialize { .. }));
    let at = e.position().unwrap();
    assert_eq!((at.record, at.field, at.line), (2, 2, 3));
    assert!(e.to_string().contains("expected f64"), "{e}");
    let e = from_str::<Vec<Row>>("id,name,price,ok,note,color\r\n1,a,1,yes,,red\r\n").unwrap_err();
    assert_eq!(e.position().unwrap().field, 3);
    let e =
        from_str::<Vec<Row>>("id,name,price,ok,note,color\r\n1,a,1,true,,blue\r\n").unwrap_err();
    assert_eq!(e.position().unwrap().field, 5);
    // Read errors keep their own position.
    let e = from_str::<Vec<Row>>("id\r\n1\"\r\n").unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::QuoteInUnquotedField);
    assert_eq!(e.position(), Some(Position::new(5, 2, 2, 1, 0)));
    // Strings must be UTF-8; bytes need not be.
    let e = from_slice::<Vec<(String,)>>(b"h\r\n\xff\r\n").unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
    let ok = from_slice::<Vec<(serde_bytes_like::Buf,)>>(b"h\r\n\xff\r\n").unwrap();
    assert_eq!(ok[0].0.0, b"\xff");
    // A document is a sequence.
    assert!(from_str::<Row>(TABLE).is_err());
    // A tuple of records must take them all.
    assert!(from_str::<(Row,)>(TABLE).is_err());
}

mod serde_bytes_like {
    /// Deserializes from bytes.
    #[derive(Debug)]
    pub struct Buf(pub Vec<u8>);
    impl<'de> serde::Deserialize<'de> for Buf {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl serde::de::Visitor<'_> for V {
                type Value = Buf;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("bytes")
                }
                fn visit_bytes<E>(self, v: &[u8]) -> Result<Buf, E> {
                    Ok(Buf(v.to_vec()))
                }
            }
            d.deserialize_bytes(V)
        }
    }
}

#[test]
fn streaming_deserialize() {
    let mut r = Reader::from_reader(TABLE.as_bytes());
    let got: Vec<Row> = r.deserialize().collect::<Result<_, _>>().unwrap();
    assert_eq!(got, rows());
    // A bad record gives an error; the iteration goes on.
    let text = "a\r\n1\r\nx\r\n3\r\n";
    let mut r = Reader::from_reader(text.as_bytes());
    let got: Vec<Result<(u8,), _>> = r.deserialize().collect();
    assert_eq!(got.len(), 3);
    assert!(got[1].is_err());
    assert_eq!(got[2].as_ref().unwrap().0, 3);
    // The slice reader borrows.
    let mut s = SliceReader::from_str(TABLE, &ReadOptions::RFC4180).unwrap();
    let names: Vec<&str> =
        std::iter::from_fn(|| s.deserialize_next::<BTreeMap<&str, &str>>().unwrap())
            .map(|m| m["name"])
            .collect();
    assert_eq!(names, ["Widget", "Gadget, XL"]);
    // Records deserialize directly.
    let h = StringRecord::from(vec!["x", "y"]);
    let r = StringRecord::from(vec!["1", "2"]);
    let m: HashMap<String, u8> = r.deserialize(Some(&h)).unwrap();
    assert_eq!(m["y"], 2);
    let b = ByteRecord::from(vec!["7"]);
    assert_eq!(b.deserialize::<u8>(None).unwrap(), 7);
}

#[test]
fn flatten_and_untagged() {
    #[derive(Deserialize, Serialize, Debug, PartialEq)]
    struct Inner {
        x: String,
    }
    #[derive(Deserialize, Serialize, Debug, PartialEq)]
    struct Outer {
        id: String,
        #[serde(flatten)]
        inner: Inner,
    }
    let v = vec![Outer {
        id: "1".into(),
        inner: Inner { x: "a".into() },
    }];
    let text = to_string(&v).unwrap();
    assert_eq!(text, "id,x\r\n1,a\r\n");
    assert_eq!(from_str::<Vec<Outer>>(&text).unwrap(), v);
    // deserialize_any gives text: untagged enums see strings.
    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum U {
        S(String),
    }
    assert_eq!(
        from_str::<Vec<(U,)>>("h\r\n12\r\n").unwrap(),
        [(U::S("12".into()),)]
    );
}

#[test]
fn serialize_shapes() {
    // Tuples and sequences: no header.
    assert_eq!(
        to_string(&[(1, "a"), (2, "b,c")]).unwrap(),
        "1,a\r\n2,\"b,c\"\r\n"
    );
    assert_eq!(to_string(&vec![vec![1.5, -0.0]]).unwrap(), "1.5,-0\r\n");
    // One struct: a header and a record.
    assert_eq!(
        to_string(&rows()[0]).unwrap(),
        "id,name,price,ok,note,color\r\n1,Widget,2.5,true,,red\r\n"
    );
    // Maps: keys are the header.
    let mut m = BTreeMap::new();
    m.insert("b", 2);
    m.insert("a", 1);
    assert_eq!(to_string(&[m]).unwrap(), "a,b\r\n1,2\r\n");
    // Scalars and unit.
    assert_eq!(to_string(&5).unwrap(), "5\r\n");
    assert_eq!(to_string(&[None::<u8>, Some(3)]).unwrap(), "\"\"\r\n3\r\n");
    assert_eq!(to_string(&()).unwrap(), "");
    // Nested containers in a field are refused, with the position.
    #[derive(Serialize)]
    struct Bad {
        a: u8,
        b: Vec<u8>,
    }
    let e = to_string(&[Bad { a: 1, b: vec![1] }]).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Serialize { .. }));
    let at = e.position().unwrap();
    assert_eq!((at.record, at.field), (1, 1));
    // Bytes that are not UTF-8: to_vec works, to_string does not.
    #[derive(Serialize)]
    struct Raw<'a>(#[serde(with = "raw_bytes")] &'a [u8]);
    mod raw_bytes {
        pub fn serialize<S: serde::Serializer>(b: &&[u8], s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(b)
        }
    }
    assert_eq!(to_vec(&[(Raw(b"\xff"),)]).unwrap(), b"\xff\r\n");
    assert!(to_string(&[(Raw(b"\xff"),)]).is_err());
}

#[test]
fn writer_serialize_options() {
    let opts = WriteOptions::RFC4180
        .has_headers(false)
        .quote_style(QuoteStyle::NonNumeric);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    for r in rows() {
        w.serialize(&r).unwrap();
    }
    assert_eq!(
        String::from_utf8(w.into_inner().unwrap()).unwrap(),
        "1,\"Widget\",2.5,\"true\",\"\",\"red\"\r\n2,\"Gadget, XL\",10,\"false\",\"fragile\",\"green\"\r\n"
    );
    // A record whose names differ from the header's is refused (never
    // written into the wrong columns), and the error is sticky.
    #[derive(Serialize)]
    struct S {
        a: u8,
        #[serde(skip_serializing_if = "Option::is_none")]
        b: Option<u8>,
    }
    let mut w = Writer::from_writer(Vec::new());
    w.serialize(&S { a: 1, b: Some(2) }).unwrap();
    let e = w.serialize(&S { a: 1, b: None }).unwrap_err();
    assert!(e.to_string().contains("differ from the header"), "{e}");
    assert_eq!(e.position().unwrap().record, 2);
    assert_eq!(w.serialize(&S { a: 3, b: Some(4) }).unwrap_err(), e);
    assert_eq!(w.flush().unwrap_err(), e);
    // Maps with other keys too.
    let maps = [BTreeMap::from([("a", 1)]), BTreeMap::from([("b", 2)])];
    assert!(to_string(&maps).is_err());
    let same = [BTreeMap::from([("a", 1)]), BTreeMap::from([("a", 2)])];
    assert_eq!(to_string(&same).unwrap(), "a\r\n1\r\n2\r\n");
    // Without a header, records are positional and names are not checked.
    let mut w = Writer::new(
        Vec::new(),
        &WriteOptions::RFC4180.has_headers(false).flexible(true),
    )
    .unwrap();
    w.serialize(&S { a: 1, b: Some(2) }).unwrap();
    w.serialize(&S { a: 1, b: None }).unwrap();
    assert_eq!(w.into_inner().unwrap(), b"1,2\r\n1\r\n");
}

#[derive(Debug, PartialEq, Serialize, Deserialize, Clone)]
struct Prop {
    s: String,
    n: i64,
    f: Option<u16>,
    b: bool,
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    #[test]
    fn struct_round_trip(rows in prop::collection::vec(
        ("[a-z,\"\r\n é]{0,6}", any::<i64>(), any::<Option<u16>>(), any::<bool>())
            .prop_map(|(s, n, f, b)| Prop { s, n, f, b }),
        0..6,
    )) {
        let text = to_string(&rows).unwrap();
        let back: Vec<Prop> = from_str(&text).unwrap();
        prop_assert_eq!(&back, &rows);
        let streamed: Vec<Prop> = Reader::from_reader(text.as_bytes())
            .deserialize()
            .collect::<Result<_, _>>()
            .unwrap();
        prop_assert_eq!(streamed, rows);
    }

    #[test]
    fn deserializing_arbitrary_text_never_panics(text in "[a-z0-9,\"\r\n\\-.]{0,40}") {
        let _ = from_str::<Vec<Prop>>(&text);
        let _ = from_str::<Vec<HashMap<String, String>>>(&text);
        let _ = from_str::<Vec<(i8, f32, char)>>(&text);
        let _ = from_str::<Vec<Option<Color>>>(&text);
    }
}
