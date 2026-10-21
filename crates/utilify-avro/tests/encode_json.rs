//! The encoding directions: binary encoding (§ Binary Encoding), the JSON
//! encoding reader (§ JSON Encoding), container writing (§ Object Container
//! Files) and single-object encoding, against the specification's examples
//! and the Apache Avro shared test data.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{bstr, zz};
use utilify_avro::{
    Codec, ContainerReader, ContainerWriter, Datum, DecodeOptions, EncodeOptions, Error,
    JsonReadOptions, Schema, WriterOptions, decode_single_object, encode_datum,
    encode_single_object, from_json, from_json_with, json_values, read_container, write_container,
};

fn s(t: &str) -> Schema {
    Schema::parse(t).unwrap()
}

fn enc(t: &str, d: &Datum) -> Vec<u8> {
    encode_datum(&s(t), d, &EncodeOptions::SPEC).unwrap()
}

/// Every binary example of § Binary Encoding.
#[test]
fn spec_binary_examples() {
    // § Primitive Types: the zig-zag table.
    for (n, b) in [
        (0, vec![0x00]),
        (-1, vec![0x01]),
        (1, vec![0x02]),
        (-2, vec![0x03]),
        (2, vec![0x04]),
        (-64, vec![0x7f]),
        (64, vec![0x80, 0x01]),
    ] {
        assert_eq!(enc("\"long\"", &Datum::Long(n)), b);
        assert_eq!(enc("\"int\"", &Datum::Int(n as i32)), b);
    }
    // The string "foo".
    assert_eq!(
        enc("\"string\"", &Datum::String("foo".into())),
        [0x06, 0x66, 0x6f, 0x6f]
    );
    // § Records: {"a": 27, "b": "foo"}.
    let rec = r#"{"type":"record","name":"test","fields":[{"name":"a","type":"long"},{"name":"b","type":"string"}]}"#;
    assert_eq!(
        enc(
            rec,
            &Datum::Record(vec![Datum::Long(27), Datum::String("foo".into())])
        ),
        [0x36, 0x06, 0x66, 0x6f, 0x6f]
    );
    // § Arrays: [3, 27].
    assert_eq!(
        enc(
            r#"{"type":"array","items":"long"}"#,
            &Datum::Array(vec![Datum::Long(3), Datum::Long(27)])
        ),
        [0x04, 0x06, 0x36, 0x00]
    );
    // § Unions: null and {"string": "a"} in ["null","string"].
    let un = r#"["null","string"]"#;
    assert_eq!(enc(un, &Datum::Union(0, Box::new(Datum::Null))), [0x00]);
    assert_eq!(
        enc(un, &Datum::Union(1, Box::new(Datum::String("a".into())))),
        [0x02, 0x02, 0x61]
    );
    // Booleans, floats, doubles, enums, fixed, maps.
    assert_eq!(enc("\"boolean\"", &Datum::Boolean(true)), [1]);
    assert_eq!(enc("\"float\"", &Datum::Float(1.0)), 1.0f32.to_le_bytes());
    assert_eq!(
        enc("\"double\"", &Datum::Double(-2.5)),
        (-2.5f64).to_le_bytes()
    );
    assert_eq!(
        enc(
            r#"{"type":"enum","name":"E","symbols":["A","B"]}"#,
            &Datum::Enum(1)
        ),
        [2]
    );
    assert_eq!(
        enc(
            r#"{"type":"fixed","name":"F","size":2}"#,
            &Datum::Fixed(vec![9, 8])
        ),
        [9, 8]
    );
    let mut m = zz(1);
    m.extend(bstr(b"k"));
    m.extend(zz(5));
    m.push(0);
    assert_eq!(
        enc(
            r#"{"type":"map","values":"int"}"#,
            &Datum::Map(vec![("k".into(), Datum::Int(5))])
        ),
        m
    );
}

#[test]
fn encoder_rejects_values_that_do_not_match() {
    let rec = s(
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"},{"name":"b","type":{"type":"array","items":{"type":"fixed","name":"F","size":2}}}]}"#,
    );
    let bad = Datum::Record(vec![
        Datum::Int(1),
        Datum::Array(vec![Datum::Fixed(vec![1, 2]), Datum::Fixed(vec![1])]),
    ]);
    match encode_datum(&rec, &bad, &EncodeOptions::SPEC) {
        Err(Error::Mismatch { path, .. }) => assert_eq!(path, "/b/1"),
        other => panic!("{other:?}"),
    }
    assert!(encode_datum(&rec, &Datum::Long(1), &EncodeOptions::SPEC).is_err());
    assert!(
        encode_datum(
            &s(r#"["int"]"#),
            &Datum::Union(1, Box::new(Datum::Int(1))),
            &EncodeOptions::SPEC
        )
        .is_err()
    );
    assert!(
        encode_datum(
            &s(r#"{"type":"enum","name":"E","symbols":["A"]}"#),
            &Datum::Enum(1),
            &EncodeOptions::SPEC
        )
        .is_err()
    );
    // Long, not Int, for long.
    assert!(encode_datum(&s("\"long\""), &Datum::Int(1), &EncodeOptions::SPEC).is_err());
    // The depth limit applies symmetrically to decoding.
    let deep = s(r#"{"type":"array","items":{"type":"array","items":"int"}}"#);
    let d = Datum::Array(vec![Datum::Array(vec![])]);
    assert!(encode_datum(&deep, &d, &EncodeOptions::SPEC.max_depth(1)).is_err());
    let mut out = vec![7];
    assert!(
        utilify_avro::encode_datum_into(
            &mut out,
            &deep,
            deep.root(),
            &d,
            &EncodeOptions::SPEC.max_depth(1)
        )
        .is_err()
    );
    assert_eq!(out, [7]);
}

#[test]
fn single_object_round_trip_and_apache_message() {
    // § Single-object encoding, with the Apache test message's schema.
    let schema_text = String::from_utf8(common::read_fixture(
        "apache-avro/messageV1/test_schema.avsc",
    ))
    .unwrap();
    let schema = s(&schema_text);
    let msg = common::read_fixture("apache-avro/messageV1/test_message.bin");
    let d = decode_single_object(&schema, &msg, &DecodeOptions::SPEC).unwrap();
    let again = encode_single_object(&schema, &d, &EncodeOptions::SPEC).unwrap();
    assert_eq!(again, msg);
}

#[test]
fn weather_reencodes_byte_for_byte() {
    // The Apache weather.avro (null codec): decoding and re-encoding each
    // record gives the same block bytes.
    let file = common::read_fixture("apache-avro/weather.avro");
    let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
    let mut blocks = Vec::new();
    for r in &c.records {
        blocks.extend(encode_datum(&c.schema, r, &EncodeOptions::SPEC).unwrap());
    }
    let pos = file
        .windows(blocks.len())
        .position(|w| w == blocks.as_slice());
    assert!(pos.is_some(), "the encoded records appear in the file");
    // From the JSON encoding too.
    let json = String::from_utf8(common::read_fixture("apache-avro/weather.json")).unwrap();
    let from_text: Vec<Datum> = json_values(&c.schema, &json, &JsonReadOptions::SPEC)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(from_text, c.records);
    // And written as a container with the same sync marker: identical.
    let ours = write_container(
        &c.schema,
        &c.records,
        &WriterOptions::new().sync_marker(c.sync),
    )
    .unwrap();
    let back = read_container(&ours, &DecodeOptions::SPEC).unwrap();
    assert_eq!(back.records, c.records);
}

#[test]
fn json_reader_rules() {
    let rec = s(r#"{"type":"record","name":"ns.R","fields":[
        {"name":"a","type":"long"},
        {"name":"u","type":["null","ns.R2", {"type":"map","values":"bytes"}]},
        {"name":"d","type":"int","default":5}]}"#
        .replace("\"ns.R2\"", r#"{"type":"fixed","name":"R2","size":1}"#)
        .as_str());
    let ok = from_json(&rec, r#"{"a": 1, "u": {"ns.R2": "x"}, "d": 2}"#).unwrap();
    assert_eq!(
        ok,
        Datum::Record(vec![
            Datum::Long(1),
            Datum::Union(1, Box::new(Datum::Fixed(vec![b'x']))),
            Datum::Int(2)
        ])
    );
    let ok = from_json(&rec, r#"{"a": 1, "u": {"map": {"k": "ÿ"}}, "d": 2}"#).unwrap();
    assert!(matches!(
        ok.into_record().unwrap()[1].unwrap_union(),
        Datum::Map(_)
    ));
    // The fullname, not the bare name, names a named branch.
    let e = from_json(&rec, r#"{"a": 1, "u": {"R2": "x"}, "d": 2}"#).unwrap_err();
    assert!(e.to_string().contains("not a branch"), "{e}");
    // Missing fields: an error, or the default when asked.
    let e = from_json(&rec, r#"{"a": 1, "u": null}"#).unwrap_err();
    assert!(matches!(e, Error::Json { .. }), "{e}");
    let o = JsonReadOptions::SPEC.missing_fields_use_defaults(true);
    let d = from_json_with(&rec, rec.root(), r#"{"a": 1, "u": null}"#, &o).unwrap();
    assert_eq!(d.into_record().unwrap()[2], Datum::Int(5));
    assert!(from_json_with(&rec, rec.root(), r#"{"u": null}"#, &o).is_err());
    // Unknown members: an error, or ignored when asked.
    let text = r#"{"a": 1, "u": null, "d": 1, "zz": true}"#;
    let e = from_json(&rec, text).unwrap_err();
    assert_eq!(e.line_column(), Some((1, 35))); // the member's value
    assert!(
        from_json_with(
            &rec,
            rec.root(),
            text,
            &JsonReadOptions::SPEC.ignore_unknown_fields(true)
        )
        .is_ok()
    );
    // Exact longs and ints.
    let long = s("\"long\"");
    assert_eq!(
        from_json(&long, "-9223372036854775808").unwrap(),
        Datum::Long(i64::MIN)
    );
    assert!(from_json(&long, "9223372036854775808").is_err());
    assert!(from_json(&long, "1.5").is_err());
    assert_eq!(from_json(&long, "1e3").unwrap(), Datum::Long(1000));
    assert!(from_json(&s("\"int\""), "2147483648").is_err());
    // bytes are code points up to U+00FF.
    assert!(from_json(&s("\"bytes\""), r#""Ā""#).is_err());
    assert!(from_json(&s("\"string\""), r#""\ud800""#).is_err());
    assert!(from_json(&s(r#"{"type":"fixed","name":"F","size":2}"#), r#""a""#).is_err());
    // Syntax errors carry line and column.
    let e = from_json(&long, "\n  [").unwrap_err();
    assert_eq!(e.line_column(), Some((2, 4))); // the end of the input
    assert!(from_json(&long, "1 2").is_err());
    // A union value is null or a one-member object.
    assert!(from_json(&s(r#"["null","int"]"#), "3").is_err());
    assert!(from_json(&s(r#"["int"]"#), "null").is_err());
}

#[test]
fn json_reader_limits_and_depth() {
    let t = r#"{"type":"record","name":"N","fields":[{"name":"c","type":["null","N"]}]}"#;
    let schema = s(t);
    let n = 200_000;
    let text = r#"{"c":{"N":"#.repeat(n) + r#"{"c":null}"# + &"}}".repeat(n);
    let text2 = text.clone();
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let schema = s(t);
            assert!(matches!(
                from_json(&schema, &text2),
                Err(Error::DepthLimitExceeded { .. })
            ));
            let o = JsonReadOptions::SPEC.max_depth(usize::MAX);
            let d = from_json_with(&schema, schema.root(), &text2, &o).unwrap();
            drop(d);
        })
        .unwrap()
        .join()
        .unwrap();
    // Defaults filled in count against the budget.
    let r = s(
        r#"{"type":"array","items":{"type":"record","name":"R","fields":[{"name":"x","type":{"type":"array","items":"int"},"default":[1,2,3]}]}}"#,
    );
    let text = format!("[{}]", vec!["{}"; 100].join(","));
    let o = JsonReadOptions::SPEC.missing_fields_use_defaults(true);
    assert!(from_json_with(&r, r.root(), &text, &o).is_ok());
    assert!(matches!(
        from_json_with(&r, r.root(), &text, &o.max_zero_size_items(100)),
        Err(Error::LimitExceeded { .. })
    ));
    // A reader is limited to max_input_len.
    let long = r#""x""#.to_string();
    let st = s("\"string\"");
    assert!(
        utilify_avro::from_json_reader(
            &st,
            st.root(),
            long.as_bytes(),
            &JsonReadOptions::SPEC.max_input_len(2)
        )
        .is_err()
    );
    assert!(
        utilify_avro::from_json_reader(
            &st,
            st.root(),
            long.as_bytes(),
            &JsonReadOptions::SPEC.max_input_len(3)
        )
        .is_ok()
    );
    drop(schema);
    drop(text);
}

#[test]
fn writer_options_and_errors() {
    let schema = s("\"int\"");
    // Reserved and repeated metadata keys.
    assert!(matches!(
        write_container(
            &schema,
            &[],
            &WriterOptions::new().metadata("avro.x", b"".to_vec())
        ),
        Err(Error::BadHeader { .. })
    ));
    assert!(
        write_container(
            &schema,
            &[],
            &WriterOptions::new()
                .metadata("k", b"".to_vec())
                .metadata("k", b"".to_vec())
        )
        .is_err()
    );
    // Codecs without their feature.
    for c in [Codec::Snappy, Codec::Zstandard, Codec::Bzip2, Codec::Xz] {
        let r = write_container(&schema, &[Datum::Int(1)], &WriterOptions::new().codec(c));
        assert_eq!(r.is_ok(), c.is_supported(), "{c}");
    }
    // The header holds the full schema text, the codec and the metadata.
    let text = r#"{"type":"record","name":"R","doc":"kept","fields":[{"name":"a","type":"int","default":1}]}"#;
    let rs = s(text);
    let file = write_container(
        &rs,
        &[],
        &WriterOptions::new()
            .codec(Codec::Deflate)
            .metadata("user", b"v".to_vec()),
    )
    .unwrap();
    let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
    assert_eq!(c.metadata("avro.schema"), Some(text.as_bytes()));
    assert_eq!(c.metadata("avro.codec"), Some(&b"deflate"[..]));
    assert_eq!(c.metadata("user"), Some(&b"v"[..]));
    assert_eq!(c.blocks, 0);
    // Blocks by record count; random sync markers differ between files.
    let recs: Vec<Datum> = (0..10).map(Datum::Int).collect();
    let file = write_container(&schema, &recs, &WriterOptions::new().max_block_records(3)).unwrap();
    assert_eq!(
        read_container(&file, &DecodeOptions::SPEC).unwrap().blocks,
        4
    );
    let other =
        write_container(&schema, &recs, &WriterOptions::new().max_block_records(3)).unwrap();
    assert_ne!(
        read_container(&other, &DecodeOptions::SPEC).unwrap().sync,
        read_container(&file, &DecodeOptions::SPEC).unwrap().sync
    );
    // A value that does not match: an error, and nothing is written for it.
    let mut out = Vec::new();
    let mut w = ContainerWriter::new(&mut out, &schema, &WriterOptions::new()).unwrap();
    w.append(&Datum::Int(1)).unwrap();
    assert!(w.append(&Datum::Long(1)).is_err());
    assert_eq!(w.pending(), 1);
    w.append_encoded(&zz(2)).unwrap();
    w.finish().unwrap();
    assert_eq!(
        read_container(&out, &DecodeOptions::SPEC).unwrap().records,
        [Datum::Int(1), Datum::Int(2)]
    );
    // Dropping the writer writes the last block.
    let mut out = Vec::new();
    {
        let mut w = ContainerWriter::new(&mut out, &schema, &WriterOptions::new()).unwrap();
        w.append(&Datum::Int(4)).unwrap();
    }
    assert_eq!(
        read_container(&out, &DecodeOptions::SPEC).unwrap().records,
        [Datum::Int(4)]
    );
}

#[test]
fn streaming_reader_limits_and_truncation() {
    let schema = s("\"string\"");
    let recs: Vec<Datum> = (0..100)
        .map(|i| Datum::String(format!("record {i}")))
        .collect();
    let file = write_container(&schema, &recs, &WriterOptions::new().block_size(64)).unwrap();
    // Truncated: an error, or the complete blocks with allow_truncated.
    let cut = &file[..file.len() - 5];
    let all: Result<Vec<_>, _> = ContainerReader::new(cut, DecodeOptions::SPEC)
        .unwrap()
        .collect();
    assert!(matches!(all, Err(Error::UnexpectedEof { .. })));
    let mut r = ContainerReader::new(cut, DecodeOptions::SPEC.allow_truncated(true)).unwrap();
    let got: Vec<Datum> = r.by_ref().collect::<Result<_, _>>().unwrap();
    assert!(r.truncated());
    assert_eq!(got[..], recs[..got.len()]);
    assert!(got.len() < 100 && got.len() > 50);
    // The header limit bounds the buffer.
    assert!(matches!(
        ContainerReader::new(&file[..], DecodeOptions::SPEC.max_header_size(20)),
        Err(Error::LimitExceeded { .. })
    ));
    // The stored block size is limited before the block is buffered.
    let big = write_container(&schema, &recs, &WriterOptions::new()).unwrap();
    let all: Result<Vec<_>, _> =
        ContainerReader::new(&big[..], DecodeOptions::SPEC.max_compressed_block_size(100))
            .unwrap()
            .collect();
    assert!(matches!(
        all,
        Err(Error::LimitExceeded { block: Some(0), .. })
    ));
    // Errors end the iteration.
    let mut bad = file.clone();
    let n = bad.len();
    bad[n - 1] ^= 1;
    let mut r = ContainerReader::new(&bad[..], DecodeOptions::SPEC).unwrap();
    let mut errors = 0;
    for x in r.by_ref() {
        if x.is_err() {
            errors += 1;
        }
    }
    assert_eq!(errors, 1);
    assert!(r.next().is_none());
    // An I/O error is passed through.
    struct Failing;
    impl std::io::Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("boom"))
        }
    }
    match ContainerReader::new(Failing, DecodeOptions::SPEC) {
        Err(e @ Error::Io(_)) => {
            assert_eq!(e.kind(), utilify_avro::ErrorKind::Io);
            let io: std::io::Error = e.into();
            assert_eq!(io.to_string(), "boom");
        }
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("no error"),
    }
}
