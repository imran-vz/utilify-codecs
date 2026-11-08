//! The serde data format: the documented mapping of the serde data model,
//! round trips of derived types through an independent YAML deserializer
//! (serde_yaml 0.9, which parses with libyaml) and of `serde_json::Value`
//! through saphyr-parser, the I/O entry points, multi-document streams,
//! errors and the depth limit.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod model;

use std::collections::{BTreeMap, HashMap};

use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use utilify_yaml_emit::{
    BytesFormat, EnumFormat, ErrorKind, Options, Serializer, to_fmt, to_string, to_string_into,
    to_string_with, to_vec,
};
#[cfg(feature = "std")]
use utilify_yaml_emit::{to_writer, to_writer_with};

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
enum Shape {
    Point,
    Circle(f64),
    Rect { w: u32, h: u32 },
    Line((i32, i32), (i32, i32)),
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Unit;

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Meters(f32);

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Config {
    name: String,
    tags: Vec<String>,
    version: (u8, u16, u64),
    enabled: bool,
    ratio: f64,
    small: f32,
    big: i128,
    huge: u128,
    letter: char,
    nothing: Option<i32>,
    something: Option<Box<Config>>,
    unit: (),
    unit_struct: Unit,
    newtype: Meters,
    shapes: Vec<Shape>,
    by_id: BTreeMap<i64, String>,
    flags: BTreeMap<bool, Vec<u8>>,
}

fn sample() -> Config {
    Config {
        name: "yes".into(),
        tags: vec![
            "true".into(),
            "".into(),
            " lead".into(),
            "multi\nline\n".into(),
            "#x".into(),
            "1e3".into(),
            "0o17".into(),
            "a: b".into(),
            "---".into(),
            "tab\there".into(),
            "é 😀".into(),
            "long ".repeat(40),
        ],
        version: (1, 300, u64::MAX),
        enabled: false,
        ratio: -0.0,
        small: 0.1,
        big: i128::MIN,
        huge: u128::MAX,
        letter: '\'',
        nothing: None,
        something: Some(Box::new(Config {
            name: "inner".into(),
            tags: vec![],
            version: (0, 0, 0),
            enabled: true,
            ratio: 1e21,
            small: f32::MAX,
            big: 0,
            huge: 0,
            letter: '\n',
            nothing: Some(-3),
            something: None,
            unit: (),
            unit_struct: Unit,
            newtype: Meters(2.5),
            shapes: vec![Shape::Point],
            by_id: BTreeMap::new(),
            flags: BTreeMap::new(),
        })),
        unit: (),
        unit_struct: Unit,
        newtype: Meters(1.0),
        shapes: vec![
            Shape::Point,
            Shape::Circle(1.5),
            Shape::Rect { w: 2, h: 3 },
            Shape::Line((0, 0), (-1, 7)),
        ],
        by_id: BTreeMap::from([(1, "one".into()), (-2, "null".into())]),
        flags: BTreeMap::from([(true, vec![1]), (false, vec![])]),
    }
}

/// serde_yaml 0.9 reads enum variants from tags (`!Circle 1.5`), so the
/// derived types are read back with `EnumFormat::Tag`; the default map
/// form is checked structurally in `enums_in_map_form_load_as_mappings`.
#[test]
fn derived_types_round_trip_through_serde_yaml() {
    let v = sample();
    for opts in [
        Options::YAML_1_2,
        Options::YAML_1_1_SAFE,
        Options::YAML_1_2.flow_level(Some(1)),
        Options::YAML_1_2.flow_level(Some(0)),
        Options::YAML_1_2.indent(4).line_width(Some(20)),
        Options::YAML_1_2.block_scalars(false),
        Options::YAML_1_2.explicit_start(true).explicit_end(true),
    ] {
        let opts = opts.enums(EnumFormat::Tag);
        let yaml = to_string_with(&v, &opts).unwrap();
        let back: Config = serde_yaml::from_str(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"));
        // NaN-free, so `==` works; -0.0 == 0.0, so compare the sign too.
        assert_eq!(back, v, "{yaml}");
        assert!(back.ratio.is_sign_negative());
    }
}

#[test]
fn enums_in_map_form_load_as_mappings() {
    use model::{Canon, Sv};
    let str_ = |s: &str| Canon::Scalar(Sv::Str(s.into()), None, None);
    let int = |i: i128| Canon::Scalar(Sv::Int(i), None, None);
    let shapes = vec![
        Shape::Point,
        Shape::Circle(1.5),
        Shape::Rect { w: 2, h: 3 },
        Shape::Line((0, 0), (-1, 7)),
    ];
    for opts in [Options::YAML_1_2, Options::YAML_1_2.flow_level(Some(1))] {
        let yaml = to_string_with(&shapes, &opts).unwrap();
        let (docs, _) = model::parse(&yaml).unwrap();
        let pair = |a, b| Canon::Seq(vec![int(a), int(b)], None, None);
        let want = Canon::Seq(
            vec![
                str_("Point"),
                Canon::Map(
                    vec![(str_("Circle"), Canon::Scalar(Sv::Float(1.5), None, None))],
                    None,
                    None,
                ),
                Canon::Map(
                    vec![(
                        str_("Rect"),
                        Canon::Map(vec![(str_("w"), int(2)), (str_("h"), int(3))], None, None),
                    )],
                    None,
                    None,
                ),
                Canon::Map(
                    vec![(
                        str_("Line"),
                        Canon::Seq(vec![pair(0, 0), pair(-1, 7)], None, None),
                    )],
                    None,
                    None,
                ),
            ],
            None,
            None,
        );
        assert!(model::same(&docs[0], &want), "{yaml}");
    }
}

#[test]
fn data_model_mapping() {
    assert_eq!(to_string(&()).unwrap(), "null\n");
    assert_eq!(to_string(&Unit).unwrap(), "null\n");
    assert_eq!(to_string(&Some(1u8)).unwrap(), "1\n");
    assert_eq!(to_string(&None::<u8>).unwrap(), "null\n");
    assert_eq!(to_string(&Meters(3.0)).unwrap(), "3.0\n");
    assert_eq!(to_string(&'x').unwrap(), "x\n");
    assert_eq!(to_string(&"null").unwrap(), "'null'\n");
    assert_eq!(
        to_string(&[1.0f64, 0.1, 1e21, -0.0, f64::NAN, f64::INFINITY]).unwrap(),
        "- 1.0\n- 0.1\n- 1.0e+21\n- -0.0\n- .nan\n- .inf\n"
    );
    assert_eq!(
        to_string(&[0.1f32, 1e10]).unwrap(),
        "- 0.1\n- 10000000000.0\n"
    );
    assert_eq!(
        to_string(&(i128::MIN, u128::MAX)).unwrap(),
        "- -170141183460469231731687303715884105728\n- 340282366920938463463374607431768211455\n"
    );
    // Enums, map form (default).
    assert_eq!(to_string(&Shape::Point).unwrap(), "Point\n");
    assert_eq!(to_string(&Shape::Circle(1.0)).unwrap(), "Circle: 1.0\n");
    assert_eq!(
        to_string(&Shape::Rect { w: 1, h: 2 }).unwrap(),
        "Rect:\n  w: 1\n  h: 2\n"
    );
    assert_eq!(
        to_string(&Shape::Line((1, 2), (3, 4))).unwrap(),
        "Line:\n  - - 1\n    - 2\n  - - 3\n    - 4\n"
    );
    // Enums, tag form.
    let tag = Options::YAML_1_2.enums(EnumFormat::Tag);
    assert_eq!(to_string_with(&Shape::Point, &tag).unwrap(), "Point\n");
    assert_eq!(
        to_string_with(&Shape::Circle(1.0), &tag).unwrap(),
        "!Circle 1.0\n"
    );
    assert_eq!(
        to_string_with(&vec![Shape::Rect { w: 1, h: 2 }], &tag).unwrap(),
        "- !Rect\n  w: 1\n  h: 2\n"
    );
    assert_eq!(
        to_string_with(&Shape::Rect { w: 1, h: 2 }, &tag).unwrap(),
        "--- !Rect\nw: 1\nh: 2\n"
    );
    // A variant inside a tagged variant falls back to the map form.
    #[derive(Serialize)]
    enum Outer {
        Wrap(Shape),
    }
    assert_eq!(
        to_string_with(&Outer::Wrap(Shape::Circle(2.0)), &tag).unwrap(),
        "--- !Wrap\nCircle: 2.0\n"
    );
    // Bytes.
    struct Bytes(&'static [u8]);
    impl Serialize for Bytes {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }
    assert_eq!(to_string(&Bytes(b"hi")).unwrap(), "- 104\n- 105\n");
    let bin = Options::YAML_1_2.bytes(BytesFormat::Binary);
    assert_eq!(
        to_string_with(&Bytes(b"hello"), &bin).unwrap(),
        "!!binary aGVsbG8=\n"
    );
    assert_eq!(to_string_with(&Bytes(b""), &bin).unwrap(), "!!binary ''\n");
}

#[test]
fn non_string_keys() {
    let mut m: BTreeMap<(i32, bool), Option<&str>> = BTreeMap::new();
    m.insert((1, true), Some("a"));
    m.insert((2, false), None);
    let yaml = to_string(&m).unwrap();
    assert_eq!(yaml, "? - 1\n  - true\n: a\n? - 2\n  - false\n: null\n");
    let back: BTreeMap<(i32, bool), Option<String>> = serde_yaml::from_str(&yaml).unwrap();
    assert_eq!(back.len(), 2);
    let ints: HashMap<i8, ()> = HashMap::from([(-1, ())]);
    assert_eq!(to_string(&ints).unwrap(), "-1: null\n");
    let opt: BTreeMap<Option<u8>, u8> = BTreeMap::from([(None, 0), (Some(1), 1)]);
    assert_eq!(to_string(&opt).unwrap(), "null: 0\n1: 1\n");
    let nested: BTreeMap<Vec<u8>, u8> = BTreeMap::from([(vec![], 1)]);
    let yaml = to_string_with(&nested, &Options::YAML_1_2.flow_level(Some(0))).unwrap();
    assert_eq!(yaml, "{? []: 1}\n");
}

#[test]
fn streams_and_sinks() {
    let mut ser = Serializer::new(String::new());
    1u8.serialize(&mut ser).unwrap();
    "a\n\n".serialize(&mut ser).unwrap();
    vec![true].serialize(&mut ser).unwrap();
    let out = ser.finish().unwrap();
    assert_eq!(out, "1\n---\n|+\n  a\n\n...\n---\n- true\n");
    let docs: Vec<serde_yaml::Value> = serde_yaml::Deserializer::from_str(&out)
        .map(|d| serde_yaml::Value::deserialize(d).unwrap())
        .collect();
    assert_eq!(docs.len(), 3);

    let v = to_vec(&sample()).unwrap();
    assert_eq!(String::from_utf8(v).unwrap(), to_string(&sample()).unwrap());
    let mut s = String::from("> ");
    to_fmt(&mut s, &[1, 2]).unwrap();
    assert_eq!(s, "> - 1\n- 2\n");

    // On error, `to_string_into` leaves the buffer as it was.
    let mut s = String::from("keep");
    let deep = vec![vec![vec![1]]];
    let r = to_string_into(&mut s, &deep, &Options::YAML_1_2.max_depth(2));
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::DepthLimitExceeded { limit: 2 }
    );
    assert_eq!(s, "keep");
}

#[cfg(feature = "std")]
#[test]
fn io_sinks() {
    let mut v = Vec::new();
    to_writer(&mut v, &sample()).unwrap();
    assert_eq!(v, to_vec(&sample()).unwrap());

    struct Full;
    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let e = to_writer_with(Full, &sample(), &Options::YAML_1_2).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Io(std::io::ErrorKind::BrokenPipe));
}

#[test]
fn serde_checks_event_size_before_allocating() {
    struct Bytes(Vec<u8>);
    impl Serialize for Bytes {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(&self.0)
        }
    }
    let o = Options::YAML_1_2
        .bytes(BytesFormat::Binary)
        .max_event_len(1000);
    // 750 bytes encode to 1000 base64 characters, plus the tag name.
    let e = to_string_with(&Bytes(vec![0; 750]), &o).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::EventTooLarge { limit: 1000 });
    assert!(to_string_with(&Bytes(vec![0; 740]), &o).is_ok());

    // `collect_str` stops at the limit instead of building the string.
    struct Endless;
    impl std::fmt::Display for Endless {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            for _ in 0..1_000_000 {
                f.write_str("xxxxxxxxxx")?;
            }
            Ok(())
        }
    }
    struct Collect;
    impl Serialize for Collect {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(&Endless)
        }
    }
    let e = to_string_with(&Collect, &Options::YAML_1_2.max_event_len(1000)).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::EventTooLarge { limit: 1000 });
    assert_eq!(to_string(&format_args!("{}-{}", 1, "a")).unwrap(), "1-a\n");
}

#[test]
fn custom_errors() {
    struct Fails;
    impl Serialize for Fails {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("no thanks"))
        }
    }
    let e = to_string(&vec![Fails]).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Custom);
    assert_eq!(e.to_string(), "no thanks");
    assert_eq!(e.message(), Some("no thanks"));
}

/// Builds `depth` nested arrays or objects around `null`.
fn nested_json(depth: usize, objects: bool) -> serde_json::Value {
    let mut v = serde_json::Value::Null;
    for _ in 0..depth {
        v = if objects {
            let mut m = serde_json::Map::new();
            m.insert("k".into(), v);
            serde_json::Value::Object(m)
        } else {
            serde_json::Value::Array(vec![v])
        };
    }
    v
}

/// serde_json's own drop is recursive: take a deep value apart iteratively.
fn dismantle(mut v: serde_json::Value) {
    loop {
        v = match v {
            serde_json::Value::Array(mut a) => a.pop().unwrap_or(serde_json::Value::Null),
            serde_json::Value::Object(m) => m
                .into_iter()
                .next()
                .map_or(serde_json::Value::Null, |(_, x)| x),
            _ => return,
        };
    }
}

/// With the unchanged default options, serializing deep `serde_json::Value`s
/// on a 512 KiB stack fails cleanly at the recursion limit instead of
/// overflowing, in unoptimised and optimised builds alike (regression: the
/// old limit of 1,024 collections overflowed a debug build at about 330
/// levels).
#[test]
fn serde_recursion_limit_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let limit = utilify_yaml_emit::DEFAULT_RECURSION_LIMIT;
            for objects in [false, true] {
                let deep = nested_json(1024, objects);
                let r = to_string(&deep);
                dismantle(deep);
                assert_eq!(
                    r.unwrap_err().kind(),
                    &ErrorKind::RecursionLimitExceeded { limit }
                );
                let at = nested_json(limit, objects);
                let over = nested_json(limit + 1, objects);
                let (ok, err) = (to_string(&at), to_string(&over));
                dismantle(at);
                dismantle(over);
                assert!(ok.unwrap().ends_with("null\n"));
                assert!(err.is_err());
            }
            // Recursion without collections (`Some` and newtypes) counts too.
            #[derive(Serialize)]
            struct Link(Option<Box<Link>>);
            let mut l = Link(None);
            for _ in 0..10_000 {
                l = Link(Some(Box::new(l)));
            }
            let e = to_string(&l).unwrap_err();
            assert_eq!(e.kind(), &ErrorKind::RecursionLimitExceeded { limit });
            // Drop the chain iteratively.
            let mut next = l.0.take();
            while let Some(mut b) = next {
                next = b.0.take();
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

// ------------------------------------------------- serde_json::Value

fn canon(v: &serde_json::Value) -> model::Canon {
    use model::{Canon, Sv};
    match v {
        serde_json::Value::Null => Canon::Scalar(Sv::Null, None, None),
        serde_json::Value::Bool(b) => Canon::Scalar(Sv::Bool(*b), None, None),
        serde_json::Value::Number(n) => {
            let sv = if let Some(i) = n.as_i64() {
                Sv::Int(i.into())
            } else if let Some(u) = n.as_u64() {
                Sv::Int(u.into())
            } else {
                Sv::Float(n.as_f64().unwrap())
            };
            Canon::Scalar(sv, None, None)
        }
        serde_json::Value::String(s) => Canon::Scalar(Sv::Str(s.clone()), None, None),
        serde_json::Value::Array(a) => Canon::Seq(a.iter().map(canon).collect(), None, None),
        serde_json::Value::Object(o) => Canon::Map(
            o.iter()
                .map(|(k, v)| (Canon::Scalar(Sv::Str(k.clone()), None, None), canon(v)))
                .collect(),
            None,
            None,
        ),
    }
}

fn json_value() -> impl Strategy<Value = serde_json::Value> {
    let text = prop_oneof![
        any::<String>(),
        prop::sample::select(
            &[
                "",
                "null",
                "true",
                "1",
                "-1.5",
                "0x1",
                "yes",
                "a: b",
                "- x",
                "line\nline",
                " ",
                "~"
            ][..]
        )
        .prop_map(String::from),
    ];
    let leaf = prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::Bool),
        any::<i64>().prop_map(serde_json::Value::from),
        any::<u64>().prop_map(serde_json::Value::from),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(serde_json::Value::from),
        text.clone().prop_map(serde_json::Value::String),
    ];
    leaf.prop_recursive(4, 40, 5, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(serde_json::Value::Array),
            prop::collection::vec((text.clone(), inner), 0..5)
                .prop_map(|e| serde_json::Value::Object(e.into_iter().collect())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn serde_json_values_round_trip(v in json_value(), flow in prop::option::of(0usize..3), y11 in any::<bool>()) {
        let opts = Options::YAML_1_2.flow_level(flow);
        let opts = if y11 { opts.schema(utilify_yaml_emit::Schema::Yaml11Safe) } else { opts };
        let yaml = to_string_with(&v, &opts).unwrap();
        let (docs, _) = model::parse(&yaml).map_err(|e| TestCaseError::fail(format!("{e}\n{yaml}")))?;
        prop_assert_eq!(docs.len(), 1);
        prop_assert!(model::same(&canon(&v), &docs[0]), "{}\n{}", v, yaml);
        // And through serde_yaml (libyaml).
        let back: serde_json::Value = serde_yaml::from_str(&yaml).map_err(|e| TestCaseError::fail(format!("{e}\n{yaml}")))?;
        prop_assert_eq!(&back, &v, "{}", yaml);
    }
}
