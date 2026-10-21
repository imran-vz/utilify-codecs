//! The serde deserializer never panics on arbitrary bytes, into typed and
//! self-describing targets, and agrees with the Datum decoder.
#![no_main]
use libfuzzer_sys::fuzz_target;
use serde::Deserialize;
use utilify_avro::{Datum, Schema, decode_datum_exact};

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct LongList {
    value: i64,
    next: Option<Box<LongList>>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
enum U {
    Null,
    Boolean(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Bytes(serde_bytes::ByteBuf),
    String(String),
    Array(Vec<i32>),
    Map(std::collections::BTreeMap<String, String>),
    E(String),
    F([u8; 3]),
}

const LIST: &str = r#"{"type":"record","name":"LongList","fields":[{"name":"value","type":"long"},{"name":"next","type":["null","LongList"]}]}"#;
const UNION: &str = r#"["null","boolean","int","long","float","double","bytes","string",{"type":"array","items":"int"},{"type":"map","values":"string"},{"type":"enum","name":"E","symbols":["A","B"]},{"type":"fixed","name":"F","size":3}]"#;

fuzz_target!(|data: &[u8]| {
    let list = Schema::parse(LIST).expect("schema");
    let union = Schema::parse(UNION).expect("schema");
    let _ = utilify_avro::serde::from_slice::<LongList>(data, &list);
    let typed = utilify_avro::serde::from_slice::<U>(data, &union);
    let any = utilify_avro::serde::from_slice::<Datum>(data, &union);
    let datum = decode_datum_exact(&union, data, &utilify_avro::serde::SERDE_DECODE_OPTIONS);
    assert_eq!(any.is_ok(), datum.is_ok());
    if datum.is_ok() {
        assert!(typed.is_ok(), "{typed:?}");
    }
});
