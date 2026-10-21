//! Property tests: decode(encode(x)) == x over random schemas and values
//! (with a test-side encoder written from § Binary Encoding), container round
//! trips, and "never panics" on arbitrary input.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{to_value, zz};
use proptest::prelude::*;
#[cfg(feature = "utilify-js-json")]
use utilify_avro::SchemaOptions;
use utilify_avro::{
    Codec, ContainerReader, Datum, DecodeOptions, EncodeOptions, JsonOptions, Layout, Options,
    Resolution, ResolveOptions, Schema, WriterOptions, avro_to_json, decode_datum,
    decode_datum_exact, encode_datum, from_json, read_container, render_records, to_json,
    write_container, write_json,
};

#[derive(Debug, Clone)]
enum T {
    Null,
    Bool,
    Int,
    Long,
    Float,
    Double,
    Bytes,
    Str,
    Enum(usize),
    Fixed(usize),
    Array(Box<T>),
    Map(Box<T>),
    Record(Vec<T>),
    Union(Vec<T>),
}

fn leaf() -> impl Strategy<Value = T> {
    prop_oneof![
        Just(T::Null),
        Just(T::Bool),
        Just(T::Int),
        Just(T::Long),
        Just(T::Float),
        Just(T::Double),
        Just(T::Bytes),
        Just(T::Str),
        (1usize..5).prop_map(T::Enum),
        (0usize..20).prop_map(T::Fixed),
    ]
}

fn kind(t: &T) -> usize {
    match t {
        T::Null => 0,
        T::Bool => 1,
        T::Int => 2,
        T::Long => 3,
        T::Float => 4,
        T::Double => 5,
        T::Bytes => 6,
        T::Str => 7,
        T::Array(_) => 8,
        T::Map(_) => 9,
        // Named types are distinct by name.
        T::Enum(_) | T::Fixed(_) | T::Record(_) => 100,
        T::Union(_) => 200,
    }
}

fn ty() -> impl Strategy<Value = T> {
    leaf().prop_recursive(4, 24, 4, |inner| {
        prop_oneof![
            inner.clone().prop_map(|t| T::Array(Box::new(t))),
            inner.clone().prop_map(|t| T::Map(Box::new(t))),
            prop::collection::vec(inner.clone(), 0..4).prop_map(T::Record),
            prop::collection::vec(inner, 1..5).prop_map(|bs| {
                let mut seen = std::collections::HashSet::new();
                let bs: Vec<T> = bs
                    .into_iter()
                    .filter(|b| {
                        !matches!(b, T::Union(_)) && (kind(b) == 100 || seen.insert(kind(b)))
                    })
                    .collect();
                if bs.is_empty() { T::Null } else { T::Union(bs) }
            }),
        ]
    })
}

fn schema_json(t: &T, n: &mut usize) -> String {
    let mut name = || {
        *n += 1;
        format!("N{n}")
    };
    match t {
        T::Null => "\"null\"".into(),
        T::Bool => "\"boolean\"".into(),
        T::Int => "\"int\"".into(),
        T::Long => "\"long\"".into(),
        T::Float => "\"float\"".into(),
        T::Double => "\"double\"".into(),
        T::Bytes => "\"bytes\"".into(),
        T::Str => "\"string\"".into(),
        T::Enum(k) => {
            let syms: Vec<String> = (0..*k).map(|i| format!("\"S{i}\"")).collect();
            format!(
                r#"{{"type":"enum","name":"{}","symbols":[{}]}}"#,
                name(),
                syms.join(",")
            )
        }
        T::Fixed(s) => format!(r#"{{"type":"fixed","name":"{}","size":{s}}}"#, name()),
        T::Array(i) => format!(r#"{{"type":"array","items":{}}}"#, schema_json(i, n)),
        T::Map(v) => format!(r#"{{"type":"map","values":{}}}"#, schema_json(v, n)),
        T::Record(fs) => {
            let nm = name();
            let fields: Vec<String> = fs
                .iter()
                .enumerate()
                .map(|(i, f)| format!(r#"{{"name":"f{i}","type":{}}}"#, schema_json(f, n)))
                .collect();
            format!(
                r#"{{"type":"record","name":"{nm}","namespace":"p.q","fields":[{}]}}"#,
                fields.join(",")
            )
        }
        T::Union(bs) => format!(
            "[{}]",
            bs.iter()
                .map(|b| schema_json(b, n))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn value(t: &T) -> BoxedStrategy<Datum> {
    match t {
        T::Null => Just(Datum::Null).boxed(),
        T::Bool => any::<bool>().prop_map(Datum::Boolean).boxed(),
        T::Int => any::<i32>().prop_map(Datum::Int).boxed(),
        T::Long => any::<i64>().prop_map(Datum::Long).boxed(),
        T::Float => any::<u32>()
            .prop_map(|b| Datum::Float(f32::from_bits(b)))
            .boxed(),
        T::Double => any::<u64>()
            .prop_map(|b| Datum::Double(f64::from_bits(b)))
            .boxed(),
        T::Bytes => prop::collection::vec(any::<u8>(), 0..8)
            .prop_map(Datum::Bytes)
            .boxed(),
        T::Str => ".{0,8}".prop_map(Datum::String).boxed(),
        T::Enum(k) => (0..*k as u32).prop_map(Datum::Enum).boxed(),
        T::Fixed(s) => prop::collection::vec(any::<u8>(), *s)
            .prop_map(Datum::Fixed)
            .boxed(),
        T::Array(i) => prop::collection::vec(value(i), 0..4)
            .prop_map(Datum::Array)
            .boxed(),
        T::Map(v) => prop::collection::vec(("[a-c0-9_\u{e9}\u{1F600}]{0,3}", value(v)), 0..4)
            .prop_map(Datum::Map)
            .boxed(),
        T::Record(fs) => {
            let parts: Vec<BoxedStrategy<Datum>> = fs.iter().map(value).collect();
            parts.prop_map(Datum::Record).boxed()
        }
        T::Union(bs) => {
            let options: Vec<BoxedStrategy<Datum>> = bs
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    value(b)
                        .prop_map(move |d| Datum::Union(i as u32, Box::new(d)))
                        .boxed()
                })
                .collect();
            prop::strategy::Union::new(options).boxed()
        }
    }
}

/// § Binary Encoding, written independently of the crate.
fn encode(t: &T, d: &Datum, out: &mut Vec<u8>, blocky: bool) {
    match (t, d) {
        (T::Null, Datum::Null) => {}
        (T::Bool, Datum::Boolean(b)) => out.push(u8::from(*b)),
        (T::Int, Datum::Int(n)) => out.extend(zz(i64::from(*n))),
        (T::Long, Datum::Long(n)) => out.extend(zz(*n)),
        (T::Float, Datum::Float(f)) => out.extend(f.to_bits().to_le_bytes()),
        (T::Double, Datum::Double(f)) => out.extend(f.to_bits().to_le_bytes()),
        (T::Bytes, Datum::Bytes(b)) | (T::Fixed(_), Datum::Fixed(b)) => {
            if matches!(t, T::Bytes) {
                out.extend(zz(b.len() as i64));
            }
            out.extend(b);
        }
        (T::Str, Datum::String(s)) => {
            out.extend(zz(s.len() as i64));
            out.extend(s.as_bytes());
        }
        (T::Enum(_), Datum::Enum(i)) => out.extend(zz(i64::from(*i))),
        (T::Array(it), Datum::Array(v)) => {
            if !v.is_empty() {
                if blocky {
                    // One block per item, with negative counts and byte sizes.
                    for x in v {
                        let mut b = Vec::new();
                        encode(it, x, &mut b, blocky);
                        out.extend(zz(-1));
                        out.extend(zz(b.len() as i64));
                        out.extend(b);
                    }
                } else {
                    out.extend(zz(v.len() as i64));
                    for x in v {
                        encode(it, x, out, blocky);
                    }
                }
            }
            out.push(0);
        }
        (T::Map(vt), Datum::Map(v)) => {
            if !v.is_empty() {
                out.extend(zz(v.len() as i64));
                for (k, x) in v {
                    out.extend(zz(k.len() as i64));
                    out.extend(k.as_bytes());
                    encode(vt, x, out, blocky);
                }
            }
            out.push(0);
        }
        (T::Record(fs), Datum::Record(v)) => {
            for (f, x) in fs.iter().zip(v) {
                encode(f, x, out, blocky);
            }
        }
        (T::Union(bs), Datum::Union(i, x)) => {
            out.extend(zz(i64::from(*i)));
            encode(&bs[*i as usize], x, out, blocky);
        }
        other => panic!("mismatch {other:?}"),
    }
}

fn case() -> impl Strategy<Value = (T, Datum, bool)> {
    ty().prop_flat_map(|t| {
        let v = value(&t);
        (Just(t), v, any::<bool>())
    })
}

/// A deflate stream of stored blocks (RFC 1951 §3.2.4), for container tests.
fn stored_deflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let chunks: Vec<&[u8]> = if data.is_empty() {
        vec![&[][..]]
    } else {
        data.chunks(7).collect()
    };
    for (i, c) in chunks.iter().enumerate() {
        out.push(u8::from(i + 1 == chunks.len()));
        out.extend((c.len() as u16).to_le_bytes());
        out.extend((!(c.len() as u16)).to_le_bytes());
        out.extend(*c);
    }
    out
}

/// Whether the JSON encoding of `d` reads back as `d`: no NaN or
/// infinities (JSON has none), no repeated map keys (JSON objects keep one).
fn json_faithful(d: &Datum) -> bool {
    let mut stack = vec![d];
    while let Some(d) = stack.pop() {
        match d {
            Datum::Float(f) if !f.is_finite() => return false,
            Datum::Double(f) if !f.is_finite() => return false,
            Datum::Array(v) | Datum::Record(v) => stack.extend(v),
            Datum::Map(v) => {
                let keys: std::collections::HashSet<&str> =
                    v.iter().map(|(k, _)| k.as_str()).collect();
                if keys.len() != v.len() {
                    return false;
                }
                stack.extend(v.iter().map(|(_, x)| x));
            }
            Datum::Union(_, b) => stack.push(b),
            _ => {}
        }
    }
    true
}

/// A reader that returns at most `n` bytes per read.
struct Trickle<'a>(&'a [u8], usize);

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len()).min(self.1);
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

fn codecs() -> Vec<Codec> {
    [
        Codec::Null,
        Codec::Deflate,
        Codec::Snappy,
        Codec::Zstandard,
        Codec::Bzip2,
        Codec::Xz,
    ]
    .into_iter()
    .filter(|c| c.is_supported())
    .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn encoder_matches_an_independent_encoder((t, d, _b) in case(), per in 0usize..3, sized: bool) {
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let mut expected = Vec::new();
        encode(&t, &d, &mut expected, false);
        prop_assert_eq!(&encode_datum(&schema, &d, &EncodeOptions::SPEC).unwrap(), &expected);
        // Other block layouts decode to the same value.
        let opts = EncodeOptions::SPEC.block_items(per).block_sizes(sized);
        let bytes = encode_datum(&schema, &d, &opts).unwrap();
        prop_assert_eq!(decode_datum_exact(&schema, &bytes, &DecodeOptions::SPEC).unwrap(), d.clone());
        // Resolving with the same schema is the identity (with the Java
        // union rule; the literal rule can promote within a union).
        let plan = Resolution::new(&schema, &schema, &ResolveOptions::JAVA_COMPAT).unwrap();
        prop_assert_eq!(plan.decode(&bytes, &DecodeOptions::SPEC).unwrap(), d);
    }

    #[cfg(feature = "tokio-util")]
    #[test]
    fn single_object_codec_frames_random_values((t, d, _b) in case(), copies in 1usize..4, step in 1usize..13) {
        use tokio_util::codec::{Decoder, Encoder};
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let mut c = utilify_avro::codec::SingleObjectCodec::new(schema).unwrap();
        let mut all = bytes::BytesMut::new();
        for _ in 0..copies {
            c.encode(&d, &mut all).unwrap();
        }
        let mut buf = bytes::BytesMut::new();
        let mut got = Vec::new();
        for chunk in all.chunks(step) {
            buf.extend_from_slice(chunk);
            while let Some(x) = c.decode(&mut buf).unwrap() {
                got.push(x);
            }
        }
        prop_assert_eq!(got.len(), copies);
        prop_assert!(got.iter().all(|x| *x == d));
        prop_assert!(buf.is_empty());
    }

    #[test]
    fn json_encoding_round_trips((t, d, _b) in case()) {
        prop_assume!(json_faithful(&d));
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let text = to_json(&schema, &d).unwrap();
        prop_assert_eq!(from_json(&schema, &text).unwrap(), d.clone());
        let mut pretty = String::new();
        write_json(&mut pretty, &schema, schema.root(), &d, &JsonOptions::COMPACT.indent(3)).unwrap();
        prop_assert_eq!(from_json(&schema, &pretty).unwrap(), d);
    }

    #[test]
    fn written_containers_read_back((t, d, _b) in case(), copies in 0usize..20, block in 1usize..64, chunk in 1usize..9) {
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let records = vec![d; copies];
        for codec in codecs() {
            let opts = WriterOptions::new().codec(codec).block_size(block).metadata("x.k", b"v".to_vec());
            let file = write_container(&schema, &records, &opts).unwrap();
            let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
            prop_assert_eq!(&c.records, &records);
            prop_assert_eq!(c.metadata("x.k"), Some(&b"v"[..]));
            let streamed: Result<Vec<Datum>, _> =
                ContainerReader::new(Trickle(&file, chunk), DecodeOptions::SPEC).unwrap().collect();
            prop_assert_eq!(&streamed.unwrap(), &records);
            // The streaming writer writes the same records.
            let mut out = Vec::new();
            {
                let mut w = utilify_avro::ContainerWriter::new(&mut out, &schema, &opts.clone().sync_marker(c.sync)).unwrap();
                for r in &records {
                    w.append(r).unwrap();
                }
                w.finish().unwrap();
            }
            prop_assert_eq!(read_container(&out, &DecodeOptions::SPEC).unwrap().records, records.clone());
            if codec == Codec::Null || codec == Codec::Deflate {
                prop_assert_eq!(&out, &file);
            }
        }
    }

    #[test]
    fn binary_round_trip((t, d, blocky) in case()) {
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let mut bytes = Vec::new();
        encode(&t, &d, &mut bytes, blocky);
        let got = decode_datum_exact(&schema, &bytes, &DecodeOptions::SPEC).unwrap();
        prop_assert_eq!(&got, &d);
        prop_assert_eq!(got.clone(), d.clone());
        // The JSON text is valid JSON and reads back as the Value rendering.
        let text = to_json(&schema, &got).unwrap();
        let reparsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        prop_assert_eq!(reparsed, to_value(&schema, schema.root(), &got, &JsonOptions::COMPACT).unwrap());
        // Truncation is always an error, never a panic.
        for cut in 0..bytes.len() {
            let _ = decode_datum(&schema, &bytes[..cut], &DecodeOptions::SPEC);
        }
    }

    #[test]
    fn container_round_trip((t, d, deflate) in case(), copies in 0usize..5, split in 1usize..4) {
        let mut n = 0;
        let schema_text = schema_json(&t, &mut n);
        let mut one = Vec::new();
        encode(&t, &d, &mut one, false);
        let mut blocks: Vec<(i64, Vec<u8>)> = Vec::new();
        let mut left = copies;
        while left > 0 {
            let k = left.min(split);
            let raw: Vec<u8> = one.repeat(k);
            blocks.push((k as i64, if deflate { stored_deflate(&raw) } else { raw }));
            left -= k;
        }
        let refs: Vec<(i64, &[u8])> = blocks.iter().map(|(c, b)| (*c, b.as_slice())).collect();
        let file = common::container(&schema_text, if deflate { Some("deflate") } else { None }, &refs);
        let zero_size = one.is_empty();
        match read_container(&file, &DecodeOptions::SPEC) {
            Ok(c) => {
                prop_assert_eq!(c.records.len(), copies);
                for r in &c.records { prop_assert_eq!(r, &d); }
                let lines = avro_to_json(&file, &Options::SPEC.layout(Layout::Lines)).unwrap();
                prop_assert_eq!(lines.lines().count(), copies);
            }
            Err(e) => prop_assert!(zero_size, "{e}"),
        }
        for cut in 0..file.len() {
            // A cut at a block boundary is a valid, shorter file.
            if let Ok(c) = read_container(&file[..cut], &DecodeOptions::SPEC) {
                prop_assert!(c.records.len() < copies);
            }
            // With truncation allowed, a cut keeps the complete blocks before it.
            if let Ok(c) = read_container(&file[..cut], &DecodeOptions::SPEC.allow_truncated(true)) {
                prop_assert!(c.records.len() <= copies);
            }
        }
    }

    #[test]
    fn container_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        let _ = read_container(&bytes, &DecodeOptions::SPEC);
        let _ = read_container(&bytes, &lenient());
        let mut f = b"Obj\x01\x02\x16avro.schema\x0e\"string\"\x00".to_vec();
        f.extend(&bytes);
        let _ = avro_to_json(&f, &Options::SPEC);
        let _ = avro_to_json(&f, &Options::SPEC.decode(lenient()).layout(Layout::Lines));
    }

    #[test]
    fn mutated_containers_never_panic((t, d, _b) in case(), flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4)) {
        let mut n = 0;
        let schema_text = schema_json(&t, &mut n);
        let mut one = Vec::new();
        encode(&t, &d, &mut one, true);
        let mut file = common::container(&schema_text, None, &[(2, &one.repeat(2))]);
        for (i, b) in flips {
            let i = i.index(file.len());
            file[i] = b;
        }
        let _ = avro_to_json(&file, &Options::SPEC);
        let _ = avro_to_json(&file, &Options::SPEC.decode(lenient()));
    }

    #[test]
    fn datum_decoding_never_panics((t, _d, _b) in case(), bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let _ = decode_datum(&schema, &bytes, &DecodeOptions::SPEC);
        if let Ok((d, _)) = decode_datum(&schema, &bytes, &lenient()) {
            serde_json::from_str::<serde_json::Value>(&to_json(&schema, &d).unwrap()).unwrap();
        }
    }

    /// The documented bound: values <= (depth + 2) * input bytes +
    /// max_zero_size_items + 1 (see `DecodeOptions::max_zero_size_items`).
    #[test]
    fn decoded_values_are_bounded((t, d, blocky) in case(), budget in 0u64..64, bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let mut valid = Vec::new();
        encode(&t, &d, &mut valid, blocky);
        let opts = DecodeOptions::SPEC.max_zero_size_items(budget);
        for input in [&valid, &bytes] {
            if let Ok((v, used)) = decode_datum(&schema, input, &opts) {
                let (values, depth) = size_and_depth(&v);
                prop_assert!(values <= (depth + 2) * used as u64 + budget + 1, "{values} values, depth {depth}, {used} bytes");
            }
        }
    }

    /// The value bound for containers counts the bytes after decompression.
    #[test]
    fn compressed_container_values_are_bounded((t, d, _b) in case(), copies in 1usize..300, budget in 0u64..64) {
        let mut n = 0;
        let schema_text = schema_json(&t, &mut n);
        let mut one = Vec::new();
        encode(&t, &d, &mut one, false);
        let raw = one.repeat(copies);
        let packed = miniz_oxide::deflate::compress_to_vec(&raw, 9);
        let file = common::container(&schema_text, Some("deflate"), &[(copies as i64, &packed)]);
        let opts = DecodeOptions::SPEC.max_zero_size_items(budget);
        if let Ok(c) = read_container(&file, &opts) {
            let (mut values, mut depth) = (0, 0);
            for r in &c.records {
                let (v, dd) = size_and_depth(r);
                values += v;
                depth = depth.max(dd);
            }
            prop_assert!(values <= (depth + 2) * raw.len() as u64 + budget + 1);
        }
        // The total limit applies to the decompressed bytes.
        let total = DecodeOptions::SPEC.max_total_size(raw.len());
        let small = DecodeOptions::SPEC.max_total_size(raw.len().saturating_sub(1));
        if read_container(&file, &total).is_ok() && !raw.is_empty() {
            prop_assert!(read_container(&file, &small).is_err());
        }
    }

    /// The output limit is exact: the full output fits a limit of its own
    /// length and not one byte less, in every layout.
    #[test]
    fn output_limits_are_exact((t, d, _b) in case(), indent in 0usize..4, copies in 0usize..4) {
        let mut n = 0;
        let schema = Schema::parse(&schema_json(&t, &mut n)).unwrap();
        let big = JsonOptions::COMPACT.indent(indent);
        let mut full = String::new();
        write_json(&mut full, &schema, schema.root(), &d, &big).unwrap();
        let mut out = String::from("prefix");
        write_json(&mut out, &schema, schema.root(), &d, &big.max_output_len(full.len())).unwrap();
        prop_assert_eq!(&out[6..], full.as_str());
        let mut out = String::from("prefix");
        let r = write_json(&mut out, &schema, schema.root(), &d, &big.max_output_len(full.len() - 1));
        prop_assert!(matches!(r, Err(utilify_avro::Error::OutputLimitExceeded { .. })), "{r:?}");
        prop_assert_eq!(out, "prefix");
        let records = vec![d.clone(); copies];
        for layout in [Layout::Lines, Layout::Array { indent }] {
            let text = render_records(&schema, &records, layout, usize::MAX).unwrap();
            prop_assert_eq!(render_records(&schema, &records, layout, text.len()).unwrap(), text.clone());
            if !text.is_empty() {
                prop_assert!(render_records(&schema, &records, layout, text.len() - 1).is_err());
            }
        }
        // to_value: bounded storage.
        prop_assert!(to_value(&schema, schema.root(), &d, &JsonOptions::COMPACT).is_ok());
        #[cfg(feature = "utilify-js-json")]
        prop_assert!(to_value(&schema, schema.root(), &d, &JsonOptions::COMPACT.max_output_len(0)).is_err());
    }

    #[test]
    fn schema_parsing_never_panics(text in ".{0,80}") {
        let _ = Schema::parse(&text);
    }

    #[test]
    #[cfg(feature = "utilify-js-json")]
    fn schema_json_never_panics(v in json_value()) {
        if let Ok(s) = Schema::from_value(&v, &SchemaOptions::SPEC) {
            let c = s.canonical_form().unwrap();
            let names: Vec<&str> = s.iter().filter_map(|(_, t)| t.name()).map(|n| n.namespace()).collect();
            // A null-namespace type inside a namespaced one has a dotless
            // canonical name that would re-parse into the outer namespace.
            let mixed = names.iter().any(|n| n.is_empty()) && names.iter().any(|n| !n.is_empty());
            if !mixed {
                prop_assert_eq!(Schema::parse(&c).unwrap().canonical_form().unwrap(), c);
            }
        }
    }
}

/// All lenient decoding switches on.
fn lenient() -> DecodeOptions {
    DecodeOptions::SPEC
        .lossy_utf8(true)
        .check_block_sizes(false)
        .allow_truncated(true)
}

/// Random JSON in the shape of schemas (keys and strings from the schema vocabulary).
#[cfg(feature = "utilify-js-json")]
fn json_value() -> impl Strategy<Value = utilify_js_json::Value> {
    use utilify_js_json::{Object, Value};
    let words = prop::sample::select(vec![
        "type",
        "name",
        "namespace",
        "fields",
        "items",
        "values",
        "symbols",
        "size",
        "default",
        "record",
        "enum",
        "array",
        "map",
        "fixed",
        "int",
        "long",
        "string",
        "null",
        "bytes",
        "boolean",
        "float",
        "double",
        "A",
        "B",
        "a.b",
        "logicalType",
        "decimal",
        "precision",
        "scale",
        "aliases",
        "order",
        "error",
        "uuid",
        "duration",
    ]);
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        (-3i32..20).prop_map(|n| Value::Number(f64::from(n))),
        words.clone().prop_map(Value::from),
    ];
    leaf.prop_recursive(5, 48, 5, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(|v| Value::Array(v.into())),
            prop::collection::vec((words.clone(), inner), 0..5).prop_map(|kv| {
                let mut o = Object::new();
                for (k, v) in kv {
                    o.insert(k, v);
                }
                Value::Object(o)
            }),
        ]
    })
}

/// The number of values in a datum and its nesting depth.
fn size_and_depth(d: &Datum) -> (u64, u64) {
    let mut todo = vec![(d, 1u64)];
    let (mut count, mut max) = (0, 0);
    while let Some((v, n)) = todo.pop() {
        count += 1;
        max = max.max(n);
        match v {
            Datum::Record(f) | Datum::Array(f) => todo.extend(f.iter().map(|x| (x, n + 1))),
            Datum::Union(_, b) => todo.push((b, n + 1)),
            Datum::Map(m) => todo.extend(m.iter().map(|(_, x)| (x, n + 1))),
            _ => {}
        }
    }
    (count, max)
}
