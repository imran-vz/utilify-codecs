# utilify-avro

A complete [Apache Avro] 1.12 library: schemas, the binary and JSON
encodings in both directions, schema resolution and compatibility checks,
object container files (slice, streaming and async, reading and writing,
all codecs), single-object encoding with a `tokio-util` codec, schema
fingerprints, and a schema-driven serde data format. `no_std` + `alloc`
capable; strict by default; every resource limit finite.

```rust
use utilify_avro::{
    read_container, write_container, Codec, Datum, DecodeOptions, Schema, WriterOptions,
    from_json, to_json,
};

let schema = Schema::parse(r#"{"type":"record","name":"R","fields":[
    {"name":"id","type":"long"},
    {"name":"tag","type":["null","string"]}]}"#)?;

// The JSON encoding (§ JSON Encoding), both directions.
let rec = from_json(&schema, r#"{"id": 9223372036854775807, "tag": {"string": "x"}}"#)?;
assert_eq!(rec, Datum::Record(vec![
    Datum::Long(i64::MAX),
    Datum::Union(1, Box::new(Datum::String("x".into()))),
]));
assert_eq!(to_json(&schema, &rec)?, r#"{"id":9223372036854775807,"tag":{"string":"x"}}"#);

// An object container file (§ Object Container Files).
let file = write_container(&schema, &[rec.clone()], &WriterOptions::new().codec(Codec::Deflate))?;
let c = read_container(&file, &DecodeOptions::SPEC)?;
assert_eq!(c.records, [rec]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What it covers

From the [Avro 1.12.0 specification]:

| Section | Support |
|---|---|
| Schema Declaration, Primitive and Complex Types, Names, Aliases | parsed and validated: fullnames, namespaces, the null namespace, defined-before-use, no redefinition, aliases, field `order`, default values checked against the § Records table (a union default may match any branch, as of 1.12), exact `int`/`long` defaults; custom attributes kept ([`Schema::attributes`]), original text kept ([`Schema::text`]) |
| Logical Types | `decimal` (with the `fixed` precision limit), `big-decimal`, `uuid`, `date`, `time-millis`/`-micros`, `timestamp-millis`/`-micros`/`-nanos`, `local-timestamp-*`, `duration`; invalid or unknown annotations ignored, as required, and still readable ([`Schema::logical_type_name`]) for application-defined ones; value helpers in [`logical`] |
| Binary Encoding | decoding ([`decode_datum`]) and encoding ([`encode_datum`]), every type, including block counts with byte sizes |
| JSON Encoding | writing ([`to_json`], [`write_json`]) and reading ([`from_json`], [`json_values`]) |
| Single-object encoding | [`encode_single_object`], [`decode_single_object`], `codec::SingleObjectCodec`, `codec::SingleObjectFrameCodec` |
| Object Container Files | [`read_container`], [`ContainerReader`], [`write_container`], [`ContainerWriter`], async readers and writers; header, metadata, sync markers, blocks |
| Required and Optional Codecs | `null`, `deflate`; `snappy`, `zstandard`, `bzip2`, `xz` behind features; application codecs through [`BlockCodec`] |
| Schema Resolution | [`Resolution`] (promotions, fields by name and alias, defaults, enum defaults, unions on either side, decimal precision/scale) and [`check_compatibility`] |
| Parsing Canonical Form, Schema Fingerprints | [`Schema::canonical_form`], CRC-64-AVRO ([`Schema::fingerprint64`]), MD5 and SHA-256 behind features |

Out of scope: protocols and RPC (§ Protocol Declaration, § Protocol Wire
Format), which are a transport layer on top of the encodings provided
here; comparing encoded data in sort order (§ Sort Order); IDL. See
`DESIGN.md`.

## Features

| Feature | Default | What |
|---|---|---|
| `std` | yes | `std::io` streaming, random sync markers, cached fingerprints, hashed name tables |
| `alloc` | — | the `no_std` build (the crate always needs `alloc`): schemas, binary and JSON encodings, resolution, slice containers with `null` / `deflate` |
| `serde` | — | [`serde`](crate::serde) data format; `Serialize` / `Deserialize` for [`Datum`] |
| `serde_json` | — | `datum_to_json_value`, `datum_from_json_value`, `Schema::from_serde_json` |
| `tokio` | — | `tokio::ContainerReader` / `ContainerWriter` |
| `futures-io` | — | `futures_io::ContainerReader` / `ContainerWriter` |
| `tokio-util` | — | `codec::SingleObjectCodec` (`Encoder` / `Decoder`), `codec::SingleObjectFrameCodec` (raw frames) |
| `snappy`, `zstandard`, `bzip2`, `xz` | — | the optional codecs |
| `md5`, `sha256` | — | `Schema::fingerprint_md5`, `Schema::fingerprint_sha256` |
| `utilify-js-json` | — | `to_value`, `Schema::from_value` (legacy interop) |

## Examples

Streaming a container file through `std::io`:

```rust
# #[cfg(feature = "std")]
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use utilify_avro::{ContainerReader, ContainerWriter, Datum, DecodeOptions, Schema, WriterOptions};

let schema = Schema::parse(r#""string""#)?;
let mut file = Vec::new();
let mut w = ContainerWriter::new(&mut file, &schema, &WriterOptions::new().block_size(1024))?;
for i in 0..3 {
    w.append(&Datum::String(format!("line {i}")))?;
}
w.finish().map_err(utilify_avro::Error::from)?;
let n = ContainerReader::new(&file[..], DecodeOptions::SPEC)?.count();
assert_eq!(n, 3);
# Ok(())
# }
# #[cfg(not(feature = "std"))]
# fn main() {}
```

Schema resolution:

```rust
use utilify_avro::{encode_datum, Datum, DecodeOptions, EncodeOptions, Resolution, ResolveOptions, Schema};

let writer = Schema::parse(r#"{"type":"record","name":"P","fields":[{"name":"a","type":"int"}]}"#)?;
let reader = Schema::parse(r#"{"type":"record","name":"P","fields":[
    {"name":"a","type":"double"},{"name":"b","type":"string","default":"-"}]}"#)?;
let bytes = encode_datum(&writer, &Datum::Record(vec![Datum::Int(2)]), &EncodeOptions::SPEC)?;
let plan = Resolution::new(&writer, &reader, &ResolveOptions::SPEC)?;
assert_eq!(
    plan.decode(&bytes, &DecodeOptions::SPEC)?,
    Datum::Record(vec![Datum::Double(2.0), Datum::String("-".into())])
);
# Ok::<(), Box<dyn std::error::Error>>(())
```

serde (feature `serde`):

```rust
# #[cfg(feature = "serde")]
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct User<'a> { name: &'a str, age: Option<i32> }

let schema = utilify_avro::Schema::parse(r#"{"type":"record","name":"User","fields":[
    {"name":"name","type":"string"},{"name":"age","type":["null","int"]}]}"#)?;
let bytes = utilify_avro::serde::to_vec(&User { name: "Ada", age: Some(36) }, &schema)?;
let user: User = utilify_avro::serde::from_slice(&bytes, &schema)?; // borrows `name`
assert_eq!(user, User { name: "Ada", age: Some(36) });
# Ok(())
# }
# #[cfg(not(feature = "serde"))]
# fn main() {}
```

tokio (feature `tokio`):

```rust
# #[cfg(feature = "tokio")]
# async fn demo() -> Result<(), utilify_avro::Error> {
use utilify_avro::tokio::{ContainerReader, ContainerWriter};
use utilify_avro::{Datum, DecodeOptions, Schema, WriterOptions};

let schema = Schema::parse(r#""long""#)?;
let mut w = ContainerWriter::new(Vec::new(), &schema, &WriterOptions::new())?;
w.append(&Datum::Long(1)).await?;
let file = w.finish().await.map_err(utilify_avro::Error::from)?;
let mut r = ContainerReader::new(&file[..], DecodeOptions::SPEC).await?;
assert_eq!(r.next_record().await.transpose()?, Some(Datum::Long(1)));
# Ok(())
# }
```

The same API over `futures_io` is in `utilify_avro::futures_io`; the
`tokio-util` codec for single-object messages is
`utilify_avro::codec::SingleObjectCodec`. Runnable programs are in
`examples/` (`container`, `serde`, `resolution`, `tokio`,
`single_object_codec`).

## Strict by default

[`DecodeOptions::SPEC`] rejects: varints over 10 bytes or 64 bits, `int`
values outside 32 bits, boolean bytes other than 0 and 1, enum and union
indexes out of range, negative lengths, invalid UTF-8, array/map block
byte sizes that do not match, block data longer than its object count,
wrong sync markers, duplicate metadata keys, data after the end of a
`deflate` stream, and truncated input. Three switches relax it for
damaged files, outside the specification:

| Option | Rule relaxed | Effect |
|---|---|---|
| `lossy_utf8(true)` | `string` is UTF-8 (§ Primitive Types) | invalid sequences become U+FFFD |
| `check_block_sizes(false)` | block byte sizes describe the data (§ Arrays, § Maps, § Object Container Files) | sizes read but not checked; trailing block data ignored |
| `allow_truncated(true)` | a container ends after a sync marker | a cut file yields its complete blocks, with `truncated` set |

[`JsonReadOptions`] has `missing_fields_use_defaults` and
`ignore_unknown_fields` (the JSON encoding writes every field and nothing
else). In resolution, a reader union branch is "the first schema in the
reader's union that matches" (§ Schema Resolution), promotions included, by
default: a `long` in `["float", "long"]` read with the same schema becomes
the `float` branch. [`ResolveOptions::JAVA_COMPAT`] (`prefer_exact_branch`)
takes an exactly matching branch first, as the Java implementation does.

## Resource limits

Every limit is finite by default and checked before the memory it guards
is allocated; nothing recurses on the call stack per nesting level except
serde visitors (limited to 128 levels). Values nested to the default
depth limit are fine on a 512 KiB thread.

| What | Limit (default) |
|---|---|
| value nesting: decoding, encoding, JSON reading, resolution | `max_depth` (1024; serde 128) |
| values produced without consuming input (zero-size items, defaults filled in) | `max_zero_size_items` (2^20) |
| one decompressed block / one stored block / a whole container | `max_block_size` (256 MiB) / `max_compressed_block_size` (256 MiB) / `max_total_size` (1 GiB) |
| container header / metadata entries | `max_header_size` (64 MiB; async readers also `max_async_header_size`, 256 KiB) / `max_metadata_entries` (2^16) |
| a codec decoder's memory (xz memory limit, zstandard window) | `max_codec_memory` (128 MiB) |
| schema JSON nesting / default-value work / canonical form | `SchemaOptions::max_depth` (128) / `max_default_checks` (2^19 units, including retries against union branches) / `max_canonical_len` (16 MiB) |
| JSON text written, and `serde_json` / `utilify_js_json` values | `JsonOptions::max_output_len` (64 MiB) |
| JSON text read from a stream | `JsonReadOptions::max_input_len` (64 MiB) |
| resolution plan | `ResolveOptions::max_plan_nodes` (2^20) |
| writer buffer | `WriterOptions::block_size` (64 KiB target) |
| one single-object message in the codecs (encoding and decoding; one message per synchronous call) | `max_message_len` (1 MiB) and `max_message_work` (2^20 units, the same count for encoding, framing and decoding whatever the chunking; worst measured decode 8.2 ms) |
| bytes one encoding call produces | `EncodeOptions::max_output_len` (1 GiB) |
| work in one async poll (reads, writes, records, blocks) | `POLL_BUDGET` (128) |

Defaults filled in (JSON reading, resolution) are counted against
`max_zero_size_items` and `max_depth` before they are built. Readers buffer
only bytes that arrived (a block claiming a huge size costs what is sent);
writers never produce a file their own reader rejects with the default
limits.

## I/O contracts

- Writers write nothing on creation; the header and each framed block stay
  in the writer until the wrapped writer has accepted every byte, so a
  failed or partial write is resumed by the next call. `append` returning
  `Err` did not accept the record. I/O errors are retryable
  (`finish` returns the writer in a `FinishError`); compression failures
  are sticky.
- Readers: an error about the data ends the reader; an I/O error does not,
  and the next call retries.
- Async readers and writers are `poll_*` based, keep all progress in
  themselves and do bounded work per poll: at most `POLL_BUDGET` inner
  reads or writes and `POLL_WORK` units of CPU work, about 10 ms in an
  optimised build. Records are decoded, resolved and encoded in steps
  (long `bytes`, `string` and `fixed` payloads in 64 KiB pieces, reader
  defaults rebuilt item by item, dropped writer-only fields and the
  values left by an error dropped a few at a time). Codec work is
  weighted per codec and level and fed in pieces of 1–64 KiB, every
  built-in codec (snappy included) streaming. The header's metadata copy
  and schema parse are one step, bounded for async readers by
  `max_async_header_size` (256 KiB, about 8 ms measured; raising it raises reader
  set-up latency in proportion); a
  resolution plan is built in one step when a reader is created (bounded
  by `max_plan_nodes`, plus converting the reader schema's defaults, once
  per reader and linear in that schema);
  application codecs ([`BlockCodec`]) process a whole block per call.

  Worst single poll measured (release build, Apple M-series, 16 MiB of
  text-like data in one block; `cargo test --release --all-features --test
  latency -- --ignored --nocapture`):

  | Codec, level | Writing | Reading |
  |---|---|---|
  | null | 1 ms | 1 ms |
  | deflate, default (6) / 9 | 5 ms / 2 ms | 9–10 ms |
  | snappy | 9 ms | 7 ms |
  | zstandard, default (3) / 9 | 9 ms / 9 ms | 6 ms / 12 ms |
  | zstandard, 19 / 22 | 95–105 ms / 115–145 ms | 6 ms |
  | bzip2, default (9) / 1 | 38–41 ms / 8–10 ms | 9 ms / 7 ms |
  | xz, default (6) / 9 | 16–33 ms / 9–11 ms | 12 ms |

  The outliers are work the codec libraries do in one call: zstandard
  compresses 128 KiB internal blocks (slow at levels ≥ 19), bzip2 sorts
  each block (100–900 KB, by level), and xz sets up its encoder per block.
  For those settings, write with the sync writer from `spawn_blocking` (or
  a thread).

  Every method
  taking `&mut self` is cancel-safe; finish async writers with `close()`
  then `into_inner()` (`finish(self)` owns the writer and is not
  cancel-safe), and the readers' `new` owns the wrapped reader.
- Writers refuse records that would make a file their reader limits
  reject (`WriterOptions::reader_limits`, default `DecodeOptions::SPEC`:
  header, block and total sizes, values encoded in zero bytes, nesting
  depth). Raw `append_encoded` bytes are checked for sizes and the
  per-record zero-size charge only, not for their contents. The
  single-object codec likewise never encodes what its decoding options
  reject.
- Streaming readers apply `max_total_size` (1 GiB) and the zero-size
  budget cumulatively, as slice reads do; raise them to stream larger
  files (memory stays one block).

One decode produces at most `(d + 2) × n + max_zero_size_items + 1`
[`Datum`] nodes for `n` input bytes (decompressed, for containers) and
nesting depth `d`. Every public function documents its cost.

## Testing

Specification examples by section; the Apache Avro project's shared test
data (`share/test/data` at `release-1.12.0`, Apache License 2.0, under
`tests/fixtures/apache-avro/`: all `schema-tests.txt` canonical forms and
fingerprints, the `weather*.avro` files decoded, re-encoded and rewritten,
`syncInMeta.avro`, the single-object message, `interop.avsc`); a black-box
differential against avsc 5.7.9 (decoding, encoding, JSON reading, and
schema resolution of evolved schemas; generated by
`tools/reference/avro/generate.mjs`); property tests (round trips through
every encoding, codec and reader, never panicking on arbitrary input);
async and codec tests with tiny reads; deep-nesting tests on a 512 KiB
stack; cargo-fuzz targets in `fuzz/`.

## MSRV

Rust 1.85, with every feature combination.

Built for [Utilify](https://github.com/imran-vz/Netwatch); usable on its own.

## License

MIT OR Apache-2.0. The Apache Avro test files under `tests/fixtures/` (not
part of the published package) are under the Apache License 2.0.

[Apache Avro]: https://avro.apache.org/
[Avro 1.12.0 specification]: https://avro.apache.org/docs/1.12.0/specification/
[`Schema::attributes`]: crate::Schema::attributes
[`Schema::text`]: crate::Schema::text
[`Schema::logical_type_name`]: crate::Schema::logical_type_name
[`Schema::canonical_form`]: crate::Schema::canonical_form
[`Schema::fingerprint64`]: crate::Schema::fingerprint64
[`logical`]: crate::logical
[`decode_datum`]: crate::decode_datum
[`encode_datum`]: crate::encode_datum
[`to_json`]: crate::to_json
[`write_json`]: crate::write_json
[`from_json`]: crate::from_json
[`json_values`]: crate::json_values
[`encode_single_object`]: crate::encode_single_object
[`decode_single_object`]: crate::decode_single_object
[`read_container`]: crate::read_container
[`ContainerReader`]: crate::ContainerReader
[`write_container`]: crate::write_container
[`ContainerWriter`]: crate::ContainerWriter
[`BlockCodec`]: crate::BlockCodec
[`Resolution`]: crate::Resolution
[`check_compatibility`]: crate::check_compatibility
[`Datum`]: crate::Datum
[`DecodeOptions::SPEC`]: crate::DecodeOptions::SPEC
[`JsonReadOptions`]: crate::JsonReadOptions
[`ResolveOptions::JAVA_COMPAT`]: crate::ResolveOptions::JAVA_COMPAT
