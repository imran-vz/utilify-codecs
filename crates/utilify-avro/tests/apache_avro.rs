//! The Apache Avro project's shared test data (`share/test/data`, tag
//! release-1.12.0, Apache License 2.0; fetched by
//! `tools/avro/fetch-avro-test-data.sh` into
//! `tests/fixtures/apache-avro/` with its LICENSE).
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use utilify_avro::{
    Datum, DecodeOptions, Error, Layout, Options, Schema, avro_to_json, decode_single_object,
    read_container, to_json,
};

struct SchemaTest {
    id: String,
    input: String,
    canonical: String,
    fingerprint: Option<i64>,
}

/// Parses `schema-tests.txt`: `// NNN`, then `<<INPUT text` (or a
/// `<<INPUT` … `INPUT` block), `<<canonical text`, `<<fingerprint n`.
fn schema_tests() -> Vec<SchemaTest> {
    let text = String::from_utf8(common::read_fixture("apache-avro/schema-tests.txt")).unwrap();
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    let mut id = String::new();
    let mut cur: Option<SchemaTest> = None;
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix("// ") {
            if rest.len() == 3 && rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Some(t) = cur.take() {
                    out.push(t);
                }
                id = rest.to_owned();
            }
        } else if let Some(rest) = line.strip_prefix("<<INPUT") {
            let input = if rest.trim().is_empty() {
                let mut buf = String::new();
                for l in lines.by_ref() {
                    if l == "INPUT" {
                        break;
                    }
                    buf.push_str(l);
                    buf.push('\n');
                }
                buf
            } else {
                rest.trim_start().to_owned()
            };
            cur = Some(SchemaTest {
                id: id.clone(),
                input,
                canonical: String::new(),
                fingerprint: None,
            });
        } else if let Some(rest) = line.strip_prefix("<<canonical ") {
            cur.as_mut().unwrap().canonical = rest.to_owned();
        } else if let Some(rest) = line.strip_prefix("<<fingerprint ") {
            cur.as_mut().unwrap().fingerprint = Some(rest.trim().parse().unwrap());
        }
    }
    out.extend(cur);
    out
}

#[test]
fn schema_tests_canonical_form_and_fingerprint() {
    let tests = schema_tests();
    assert_eq!(tests.len(), 34);
    let mut fingerprints = 0;
    for t in &tests {
        let s = Schema::parse(&t.input).unwrap_or_else(|e| panic!("{}: {e}", t.id));
        assert_eq!(s.canonical_form().unwrap(), t.canonical, "test {}", t.id);
        // The canonical form is itself a valid schema with the same canonical form.
        assert_eq!(
            Schema::parse(&t.canonical)
                .unwrap()
                .canonical_form()
                .unwrap(),
            t.canonical
        );
        if let Some(fp) = t.fingerprint {
            assert_eq!(s.fingerprint64().unwrap() as i64, fp, "test {}", t.id);
            fingerprints += 1;
        }
    }
    assert!(fingerprints >= 20);
}

fn weather_lines() -> String {
    String::from_utf8(common::read_fixture("apache-avro/weather.json")).unwrap()
}

#[test]
fn weather_files() {
    let expected = weather_lines();
    let lines = Options::SPEC.layout(Layout::Lines);
    let got = avro_to_json(&common::read_fixture("apache-avro/weather.avro"), &lines).unwrap();
    assert_eq!(got, expected);
    let sorted = avro_to_json(
        &common::read_fixture("apache-avro/weather-sorted.avro"),
        &lines,
    )
    .unwrap();
    let mut a: Vec<&str> = sorted.lines().collect();
    let mut b: Vec<&str> = expected.lines().collect();
    a.sort_unstable();
    b.sort_unstable();
    assert_eq!(a, b);
}

#[test]
fn weather_snappy() {
    let file = common::read_fixture("apache-avro/weather-snappy.avro");
    let r = avro_to_json(&file, &Options::SPEC.layout(Layout::Lines));
    if cfg!(feature = "snappy") {
        assert_eq!(r.unwrap(), weather_lines());
    } else {
        assert!(matches!(r, Err(Error::UnsupportedCodec(c)) if c == "snappy"));
    }
}

/// A deflate file whose metadata contains the sync marker bytes.
#[test]
fn sync_in_meta() {
    let c = read_container(
        &common::read_fixture("apache-avro/syncInMeta.avro"),
        &DecodeOptions::SPEC,
    )
    .unwrap();
    assert_eq!(c.codec, utilify_avro::Codec::Deflate);
    assert_eq!(c.metadata("avro.sync"), Some(&c.sync[..]));
    assert!(c.records.len() > 100, "{}", c.records.len());
    let first = to_json(&c.schema, &c.records[0]).unwrap();
    assert_eq!(
        first,
        r#"{"ID":1,"First":"Dante","Last":"Hicks","Phone":"(0)","Age":32}"#
    );
}

/// `test.avro12` uses the pre-1.0 magic `Obj\0`, which version 1 readers reject.
#[test]
fn old_container_version_is_rejected() {
    let file = common::read_fixture("apache-avro/test.avro12");
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC),
        Err(Error::BadMagic)
    ));
}

/// `messageV1/test_message.bin`: single-object encoding (§ Single-object
/// encoding) written by the Java implementation.
#[test]
fn single_object_message() {
    let schema = Schema::parse(
        std::str::from_utf8(&common::read_fixture(
            "apache-avro/messageV1/test_schema.avsc",
        ))
        .unwrap(),
    )
    .unwrap();
    let bin = common::read_fixture("apache-avro/messageV1/test_message.bin");
    let d = decode_single_object(&schema, &bin, &DecodeOptions::SPEC).unwrap();
    assert_eq!(
        d,
        Datum::Record(vec![
            Datum::Long(42),
            Datum::String("Bill".into()),
            Datum::Array(vec![
                Datum::String("dog_lover".into()),
                Datum::String("cat_hater".into())
            ]),
        ])
    );
    assert_eq!(
        to_json(&schema, &d).unwrap(),
        r#"{"id":42,"name":"Bill","tags":["dog_lover","cat_hater"]}"#
    );
    let mut wrong = bin.clone();
    wrong[2] ^= 1;
    assert!(matches!(
        decode_single_object(&schema, &wrong, &DecodeOptions::SPEC),
        Err(Error::FingerprintMismatch { .. })
    ));
    assert!(matches!(
        decode_single_object(&schema, &bin[1..], &DecodeOptions::SPEC),
        Err(Error::BadMagic)
    ));
}

/// `share/test/schemas/interop.avsc` parses.
#[test]
fn interop_schema() {
    let text = String::from_utf8(common::read_fixture("apache-avro/interop.avsc")).unwrap();
    let s = Schema::parse(&text).unwrap();
    assert!(s.named("org.apache.avro.Node").is_some());
    assert!(s.named("org.apache.avro.MD5").is_some());
}

/// Fuzzing regression: a fixed in the null namespace inside a namespaced
/// record. Its canonical name is `D0`. The fuzzer found it as `".D0"`, which
/// is not a valid name (§ Names); `"namespace": ""` is the spec's spelling.
#[test]
fn fuzz_regression_null_namespace_in_namespace() {
    let text = String::from_utf8(common::read_fixture(
        "fuzz-regressions/schema-null-namespace-in-namespace.json",
    ))
    .unwrap();
    assert!(Schema::parse(&text).is_err());
    let text = text.replace(r#""name": ".D0""#, r#""name": "D0", "namespace": """#);
    let s = Schema::parse(&text).unwrap();
    assert!(s.named("D0").is_some());
    let c = s.canonical_form().unwrap();
    assert!(c.contains(r#"{"name":"D0","type":"fixed","size":16}"#));
    assert_eq!(c, s.canonical_form().unwrap());
}
