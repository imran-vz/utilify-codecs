//! § Schema Resolution: each rule of the specification, the deferred
//! errors, defaults, and the compatibility check.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_avro::{
    Datum, DecodeOptions, EncodeOptions, Error, ReadOptions, Resolution, ResolveOptions, Schema,
    SchemaError, WriterOptions, check_compatibility, encode_datum, read_container_with,
    write_container,
};

fn s(t: &str) -> Schema {
    Schema::parse(t).unwrap()
}

fn plan(w: &str, r: &str) -> Result<Resolution, SchemaError> {
    Resolution::new(&s(w), &s(r), &ResolveOptions::SPEC)
}

fn read(w: &str, r: &str, d: &Datum) -> Result<Datum, Error> {
    let ws = s(w);
    let bytes = encode_datum(&ws, d, &EncodeOptions::SPEC).unwrap();
    plan(w, r).unwrap().decode(&bytes, &DecodeOptions::SPEC)
}

fn u(i: u32, d: Datum) -> Datum {
    Datum::Union(i, Box::new(d))
}

#[test]
fn promotions() {
    let cases: Vec<(&str, Datum, &str, Datum)> = vec![
        ("\"int\"", Datum::Int(-3), "\"long\"", Datum::Long(-3)),
        ("\"int\"", Datum::Int(3), "\"float\"", Datum::Float(3.0)),
        ("\"int\"", Datum::Int(3), "\"double\"", Datum::Double(3.0)),
        (
            "\"long\"",
            Datum::Long(1 << 40),
            "\"float\"",
            Datum::Float((1u64 << 40) as f32),
        ),
        ("\"long\"", Datum::Long(5), "\"double\"", Datum::Double(5.0)),
        (
            "\"float\"",
            Datum::Float(0.5),
            "\"double\"",
            Datum::Double(0.5),
        ),
        (
            "\"string\"",
            Datum::String("é".into()),
            "\"bytes\"",
            Datum::Bytes("é".into()),
        ),
        (
            "\"bytes\"",
            Datum::Bytes(b"ok".to_vec()),
            "\"string\"",
            Datum::String("ok".into()),
        ),
    ];
    for (w, d, r, expected) in cases {
        assert_eq!(read(w, r, &d).unwrap(), expected, "{w} -> {r}");
    }
    // No demotion.
    assert!(matches!(
        plan("\"long\"", "\"int\""),
        Err(SchemaError::Incompatible { .. })
    ));
    assert!(plan("\"double\"", "\"float\"").is_err());
    // Bytes that are not UTF-8 cannot be read as a string.
    assert!(read("\"bytes\"", "\"string\"", &Datum::Bytes(vec![0xff])).is_err());
}

#[test]
fn records_by_field_name_with_defaults_and_aliases() {
    let w = r#"{"type":"record","name":"a.R","fields":[
        {"name":"x","type":"int"},{"name":"gone","type":"string"},{"name":"old","type":"long"}]}"#;
    // The unqualified name matches (1.12); fields are matched by name, a
    // reader alias matches a writer field, reader-only fields take their
    // default, writer-only fields are skipped, reader order wins.
    let r = r#"{"type":"record","name":"b.R","fields":[
        {"name":"new","aliases":["old"],"type":"long"},
        {"name":"added","type":{"type":"array","items":"int"},"default":[1,2]},
        {"name":"x","type":"long"}]}"#;
    let d = Datum::Record(vec![
        Datum::Int(7),
        Datum::String("drop".into()),
        Datum::Long(9),
    ]);
    assert_eq!(
        read(w, r, &d).unwrap(),
        Datum::Record(vec![
            Datum::Long(9),
            Datum::Array(vec![Datum::Int(1), Datum::Int(2)]),
            Datum::Long(7)
        ])
    );
    // A reader field without a default that the writer lacks: incompatible.
    let r = r#"{"type":"record","name":"R","fields":[{"name":"y","type":"int"}]}"#;
    let e = plan(w, r).unwrap_err();
    assert!(e.to_string().contains("\"y\""), "{e}");
    // Different names do not match; a record alias does.
    let r = r#"{"type":"record","name":"Other","fields":[]}"#;
    assert!(plan(w, r).is_err());
    let r = r#"{"type":"record","name":"Other","aliases":["a.R"],"fields":[]}"#;
    assert_eq!(read(w, r, &d).unwrap(), Datum::Record(vec![]));
}

#[test]
fn enums_and_their_default() {
    let w = r#"{"type":"enum","name":"E","symbols":["A","B","C"]}"#;
    let r = r#"{"type":"enum","name":"E","symbols":["C","A"]}"#;
    assert_eq!(read(w, r, &Datum::Enum(0)).unwrap(), Datum::Enum(1));
    assert_eq!(read(w, r, &Datum::Enum(2)).unwrap(), Datum::Enum(0));
    // A symbol the reader lacks is an error when it occurs …
    assert!(matches!(
        read(w, r, &Datum::Enum(1)),
        Err(Error::Mismatch { .. })
    ));
    assert!(check_compatibility(&s(w), &s(r), &ResolveOptions::SPEC).is_err());
    // … unless the reader has a default.
    let r = r#"{"type":"enum","name":"E","symbols":["C","A","Z"],"default":"Z"}"#;
    assert_eq!(read(w, r, &Datum::Enum(1)).unwrap(), Datum::Enum(2));
    check_compatibility(&s(w), &s(r), &ResolveOptions::SPEC).unwrap();
}

#[test]
fn fixed_arrays_maps() {
    assert!(
        plan(
            r#"{"type":"fixed","name":"F","size":2}"#,
            r#"{"type":"fixed","name":"F","size":3}"#
        )
        .is_err()
    );
    let d = Datum::Fixed(vec![1, 2]);
    assert_eq!(
        read(
            r#"{"type":"fixed","name":"F","size":2}"#,
            r#"{"type":"fixed","name":"F","size":2}"#,
            &d
        )
        .unwrap(),
        d
    );
    let d = Datum::Array(vec![Datum::Int(1)]);
    assert_eq!(
        read(
            r#"{"type":"array","items":"int"}"#,
            r#"{"type":"array","items":"double"}"#,
            &d
        )
        .unwrap(),
        Datum::Array(vec![Datum::Double(1.0)])
    );
    let d = Datum::Map(vec![("k".into(), Datum::Int(1))]);
    assert_eq!(
        read(
            r#"{"type":"map","values":"int"}"#,
            r#"{"type":"map","values":"long"}"#,
            &d
        )
        .unwrap(),
        Datum::Map(vec![("k".into(), Datum::Long(1))])
    );
    assert!(
        plan(
            r#"{"type":"array","items":"int"}"#,
            r#"{"type":"map","values":"int"}"#
        )
        .is_err()
    );
    // § Logical Types: decimals match when precision and scale do.
    let dec = |p: u32, sc: u32| {
        format!(r#"{{"type":"bytes","logicalType":"decimal","precision":{p},"scale":{sc}}}"#)
    };
    assert!(plan(&dec(4, 2), &dec(4, 2)).is_ok());
    assert!(plan(&dec(4, 2), &dec(5, 2)).is_err());
}

#[test]
fn unions_on_either_side() {
    // Writer union, reader union: the first reader branch that matches.
    let w = r#"["null","int","string"]"#;
    let r = r#"["string","long","null"]"#;
    assert_eq!(
        read(w, r, &u(1, Datum::Int(4))).unwrap(),
        u(1, Datum::Long(4))
    );
    assert_eq!(read(w, r, &u(0, Datum::Null)).unwrap(), u(2, Datum::Null));
    // The first match, promotions included (§ Schema Resolution) …
    assert_eq!(
        read(r#"["int"]"#, r#"["long","int"]"#, &u(0, Datum::Int(1))).unwrap(),
        u(0, Datum::Long(1))
    );
    // … so a schema resolved against itself can change values …
    assert_eq!(
        read(
            r#"["float","long"]"#,
            r#"["float","long"]"#,
            &u(1, Datum::Long(3))
        )
        .unwrap(),
        u(0, Datum::Float(3.0))
    );
    // … unless exact matches are preferred (the Java rule).
    let ws = s(r#"["float","long"]"#);
    let bytes = encode_datum(&ws, &u(1, Datum::Long(3)), &EncodeOptions::SPEC).unwrap();
    let java = Resolution::new(&ws, &ws, &ResolveOptions::JAVA_COMPAT).unwrap();
    assert_eq!(
        java.decode(&bytes, &DecodeOptions::SPEC).unwrap(),
        u(1, Datum::Long(3))
    );
    // Failures behind a writer union branch wait until that branch occurs.
    let w = r#"[{"type":"array","items":"long"},"int"]"#;
    let r = r#"[{"type":"array","items":"string"},"int"]"#;
    assert_eq!(
        read(w, r, &u(1, Datum::Int(5))).unwrap(),
        u(1, Datum::Int(5))
    );
    assert!(matches!(
        read(w, r, &u(0, Datum::Array(vec![]))),
        Err(Error::Mismatch { .. })
    ));
    assert!(check_compatibility(&s(w), &s(r), &ResolveOptions::SPEC).is_err());
    // Writer union, reader not: the branch must match the reader's schema
    // (errors only for the branches that occur).
    assert_eq!(
        read(r#"["int","string"]"#, "\"long\"", &u(0, Datum::Int(2))).unwrap(),
        Datum::Long(2)
    );
    assert!(matches!(
        read(
            r#"["int","string"]"#,
            "\"long\"",
            &u(1, Datum::String("x".into()))
        ),
        Err(Error::Mismatch { .. })
    ));
    assert!(
        check_compatibility(
            &s(r#"["int","string"]"#),
            &s("\"long\""),
            &ResolveOptions::SPEC
        )
        .is_err()
    );
    // Writer not a union, reader union.
    assert_eq!(
        read("\"int\"", r#"["null","double"]"#, &Datum::Int(2)).unwrap(),
        u(1, Datum::Double(2.0))
    );
    assert!(plan("\"boolean\"", r#"["null","int"]"#).is_err());
}

#[test]
fn recursive_schemas_and_plan_limit() {
    let w = r#"{"type":"record","name":"L","fields":[{"name":"v","type":"int"},{"name":"next","type":["null","L"]}]}"#;
    let r = r#"{"type":"record","name":"L","fields":[{"name":"next","type":["null","L"]},{"name":"v","type":"long"}]}"#;
    let mut d = u(0, Datum::Null);
    let mut e = u(0, Datum::Null);
    for i in 0..300 {
        d = u(1, Datum::Record(vec![Datum::Int(i), d]));
        e = u(1, Datum::Record(vec![e, Datum::Long(i64::from(i))]));
    }
    let (_, d) = d.into_union().unwrap();
    let (_, e) = e.into_union().unwrap();
    assert_eq!(read(w, r, &d).unwrap(), e);
    assert!(matches!(
        Resolution::new(&s(w), &s(r), &ResolveOptions::SPEC.max_plan_nodes(2)),
        Err(SchemaError::LimitExceeded { .. })
    ));
}

#[test]
fn defaults_count_against_the_zero_size_budget() {
    let w = r#"{"type":"array","items":{"type":"record","name":"R","fields":[]}}"#;
    let r = r#"{"type":"array","items":{"type":"record","name":"R","fields":[
        {"name":"big","type":{"type":"array","items":"int"},"default":[1,2,3,4,5,6,7,8,9]}]}}"#;
    let d = Datum::Array(vec![Datum::Record(vec![]); 100]);
    let ws = s(w);
    let bytes = encode_datum(&ws, &d, &EncodeOptions::SPEC).unwrap();
    let p = plan(w, r).unwrap();
    assert!(p.decode(&bytes, &DecodeOptions::SPEC).is_ok());
    assert!(matches!(
        p.decode(&bytes, &DecodeOptions::SPEC.max_zero_size_items(500)),
        Err(Error::LimitExceeded { .. })
    ));
}

#[test]
fn containers_with_a_reader_schema() {
    let w = s(r#"{"type":"record","name":"R","fields":[{"name":"a","type":"int"}]}"#);
    let r = s(
        r#"{"type":"record","name":"R","fields":[{"name":"a","type":"double"},{"name":"b","type":"string","default":"-"}]}"#,
    );
    let records: Vec<Datum> = (0..10)
        .map(|i| Datum::Record(vec![Datum::Int(i)]))
        .collect();
    let file = write_container(&w, &records, &WriterOptions::new().block_size(8)).unwrap();
    let c = read_container_with(&file, &ReadOptions::new().reader_schema(r.clone())).unwrap();
    assert_eq!(c.records.len(), 10);
    assert_eq!(
        c.records[3],
        Datum::Record(vec![Datum::Double(3.0), Datum::String("-".into())])
    );
    let reader =
        utilify_avro::ContainerReader::new(&file[..], ReadOptions::new().reader_schema(r.clone()))
            .unwrap();
    assert_eq!(reader.schema().text(), r.text());
    assert_eq!(reader.collect::<Result<Vec<_>, _>>().unwrap(), c.records);
    // Incompatible: fails at the header.
    let bad = s(r#"{"type":"record","name":"R","fields":[{"name":"z","type":"int"}]}"#);
    assert!(matches!(
        read_container_with(&file, &ReadOptions::new().reader_schema(bad)),
        Err(Error::Schema(SchemaError::Incompatible { .. }))
    ));
}

#[test]
fn deep_values_resolve_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let w = s(r#"{"type":"array","items":["null",{"type":"array","items":"int"}]}"#);
            let t = r#"{"type":"record","name":"N","fields":[{"name":"c","type":{"type":"array","items":"N"}}]}"#;
            let schema = s(t);
            let mut d = Datum::Record(vec![Datum::Array(vec![])]);
            for _ in 0..100_000 {
                d = Datum::Record(vec![Datum::Array(vec![d])]);
            }
            let p = Resolution::new(&schema, &schema, &ResolveOptions::JAVA_COMPAT).unwrap();
            let opts = DecodeOptions::SPEC.max_depth(usize::MAX);
            let out = p.resolve(d.clone(), &opts).unwrap();
            assert!(out == d);
            assert!(matches!(p.resolve(d, &DecodeOptions::SPEC), Err(Error::DepthLimitExceeded { .. })));
            drop(w);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn defaults_respect_the_depth_limit() {
    // Review finding: substituted defaults bypassed max_depth.
    let w = r#"{"type":"record","name":"R","fields":[]}"#;
    let r = r#"{"type":"record","name":"R","fields":[{"name":"a","type":{"type":"array","items":{"type":"array","items":"int"}},"default":[[1]]}]}"#;
    let ws = s(w);
    let bytes = encode_datum(&ws, &Datum::Record(vec![]), &EncodeOptions::SPEC).unwrap();
    let p = plan(w, r).unwrap();
    assert!(p.decode(&bytes, &DecodeOptions::SPEC.max_depth(3)).is_ok());
    assert!(matches!(
        p.decode(&bytes, &DecodeOptions::SPEC.max_depth(2)),
        Err(Error::DepthLimitExceeded { .. })
    ));
}
