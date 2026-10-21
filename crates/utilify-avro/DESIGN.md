# utilify-avro design

Status: implemented. Written as the plan before the rework and updated to
what was built; § 7 lists where the implementation departs from the plan.

## 1. Scope

Specification: [Apache Avro 1.12.0](https://avro.apache.org/docs/1.12.0/specification/).

| Spec section | Before | After |
|---|---|---|
| Schema Declaration, Primitive / Complex Types, Names, Aliases | parse + validate | same, plus custom attributes kept (logical-type extension point), original schema text kept |
| Logical Types | annotations recorded | same, plus value helpers: `Decimal`, `Duration`, UUID text check / fixed conversion |
| Data Serialization and Deserialization: Binary Encoding | decode | decode **and encode** |
| JSON Encoding | write | write **and read** |
| Single-object encoding | decode | decode **and encode**, `tokio-util` codec |
| Object Container Files | read from a slice | read from a slice, **sync / async streaming read**, **sync / async write** |
| Required codecs `null`, `deflate` | decode | decode **and compress** |
| Optional codecs `snappy`, `zstandard`, `bzip2`, `xz` | snappy decode | all four, both directions, behind features |
| Schema Resolution | — | **writer → reader resolution** (promotions, record field matching by name and alias, defaults, enum defaults, unions on either side) |
| Parsing Canonical Form, Schema Fingerprints | CRC-64-AVRO | CRC-64-AVRO, plus MD5 and SHA-256 behind features |
| Sort Order | `order` parsed | unchanged (no comparator; see out of scope) |
| Protocol Declaration, Protocol Wire Format, IPC | — | out of scope |

Out of scope, and why:

- **Protocols / RPC / IPC framing** (§ Protocol Declaration, § Protocol Wire
  Format): a separate layer (handshakes, transports) with little use outside
  Avro RPC, which is itself deprecated in practice. The binary encoder /
  decoder and schema resolution are what a protocol implementation needs.
- **Sort order comparison** (§ Sort Order): comparing encoded data without
  decoding. Rarely needed by applications; decoded `Datum`s can be compared
  by callers. Could be added later as `compare_encoded`.
- **IDL** (`.avdl`): not part of the specification.
- **Code generation from schemas**: belongs in a build tool; serde covers the
  Rust-type mapping.

## 2. Public API sketch

```text
utilify_avro
├── Schema, SchemaOptions, Type, TypeId, Name, Field, Record, Enum, Fixed,
│   Order, LogicalType                       (schema.rs)
│   Schema::parse / parse_with / text / canonical_form / fingerprint64 /
│   fingerprint_md5 [md5] / fingerprint_sha256 [sha256] /
│   attribute / logical_type_name             (custom attributes: extension point)
│   Schema::from_serde_json [serde_json], Schema::from_value [utilify-js-json]
├── Datum                                    (value type; stack-safe Drop/Clone/Eq/Debug)
│   From<i32/i64/…>, Serialize/Deserialize [serde]
├── decode_datum, decode_datum_exact, decode_single_object, DecodeOptions
├── encode_datum, encode_datum_into, encode_single_object, EncodeOptions
├── to_json, write_json, JsonOptions               (JSON encoding, write)
├── from_json, from_json_with, from_json_slice, from_json_reader [std],
│   json_values (JSON Lines / concatenated), JsonReadOptions  (JSON encoding, read)
├── to_value [utilify-js-json]
├── read_container, Container, Codec, MAGIC        (whole file from a slice)
├── ContainerReader<R: io::Read> [std]             (streaming, Iterator<Item = Result<Datum>>)
├── ContainerWriter<W: io::Write> [std], write_container, WriterOptions
├── ReadOptions (DecodeOptions + CodecRegistry + reader schema), read_container_with
├── BlockCodec (trait; custom codecs), CodecRegistry (owned set of BlockCodecs)
├── Resolution, ResolveOptions, check_compatibility (writer → reader plan)
│   Resolution::new(&writer, &reader, &opts)?; .decode(bytes) / .resolve(datum);
│   ReadOptions::reader_schema for containers
├── logical::{Decimal, Duration, uuid helpers}
├── avro_to_json, render_records, Options, Layout  (kept)
├── fingerprint64
├── Error, ErrorKind, SchemaError, SchemaErrorKind, Result
├── serde [serde]: to_vec, to_vec_into, to_writer, to_datum, to_single_object,
│   from_slice, from_slice_with, from_reader, from_datum, from_single_object,
│   from_slice_resolved; Serializer (to Datum), Deserializer (from bytes, borrowing)
├── serde_json [serde_json]: datum_to_json_value, datum_from_json_value
├── tokio [tokio]: ContainerReader, ContainerWriter (AsyncRead / AsyncWrite)
├── futures_io [futures-io]: ContainerReader, ContainerWriter
└── codec [tokio-util]: SingleObjectCodec (Encoder<&Datum>, Decoder<Item = Datum>),
                        SingleObjectFrameCodec (raw SingleObjectFrame messages)
```

Shape rules applied throughout: slice APIs first, `_into` variants that
append to a caller's buffer, streaming readers / writers over `std::io`,
async mirrors with the same names, options, limits and errors; no tasks are
spawned and the core never depends on a runtime.

### Sans-IO core

The container format is parsed by a sans-IO state machine
(`container::ReadCore`): it is handed the bytes available so far and either
produces a record, finishes, or says how many more bytes it needs. The slice
reader, `ContainerReader<R: Read>`, `tokio::ContainerReader` and
`futures_io::ContainerReader` all drive the same core, so offsets, limits and
errors are identical across them. Writing is the same: `container::WriteCore`
produces header and block bytes; the sync and async writers only move them.

### Datum and logical types

`Datum` stays the underlying-type value (the specification says logical
types are annotations on the underlying encoding). Logical values are
handled by helper types in `logical` (`Decimal` with exact decimal text,
`Duration` from / to its 12 bytes, UUID text validation and
fixed(16) ↔ text). Custom logical types: the raw `logicalType` string and
every non-reserved attribute are kept per schema node
(`Schema::logical_type_name`, `Schema::attribute`), so applications can
recognise their own annotations; the specification requires unknown
annotations to be ignored by the encoding, which is what happens.

### Errors

- `SchemaError` (schema parsing, validation, resolution compatibility):
  `#[non_exhaustive]` enum with `kind()` → `SchemaErrorKind`, `path()`
  (JSON-pointer-like), line/column for JSON syntax errors.
- `Error` (everything about data: decoding, encoding, JSON reading, I/O,
  containers, serde): `#[non_exhaustive]` enum with `kind()` → `ErrorKind`,
  `offset()`, `block()`, `line_column()` for JSON input. `Error::Io` wraps
  `std::io::Error` in an `Arc` (kept as `source()`), so `Error` stays
  `Clone + PartialEq` (I/O errors compare by kind). `From<Error> for
  std::io::Error`. With `serde`: `serde::ser::Error` and `serde::de::Error`.
- `Result<T, E = Error>`. No error-library dependency.

The public `SchemaError::Json` no longer exposes `utilify_js_json::Error`: the
schema document is parsed by the crate's own JSON reader (it was needed
anyway, for the JSON-encoding reader, exact number tokens and code-point
strings), so `utilify-js-json` becomes an optional dependency.

## 3. Feature flags

| Feature | Default | Meaning |
|---|---|---|
| `std` | yes | `std::io` streaming, `std::error::Error`, `HashMap` (DoS-resistant `RandomState`), random sync markers, cached fingerprints |
| `alloc` | — | `no_std` + `alloc` build of schemas, binary encode / decode, JSON read / write, resolution, slice containers (`null`, `deflate`); maps are `BTreeMap` (O(log n) lookups, no hash flooding without randomness); `core::error::Error` |
| `serde` | — | schema-driven serde data format (binary) and `Serialize` / `Deserialize` for `Datum` |
| `serde_json` | — | `Datum` ↔ `serde_json::Value` per the JSON encoding; `Schema::from_serde_json` |
| `utilify-js-json` | — | `to_value` (render as `utilify_js_json::Value`), `Schema::from_value` |
| `tokio` | — | `tokio::ContainerReader` / `ContainerWriter` |
| `futures-io` | — | `futures_io::ContainerReader` / `ContainerWriter` |
| `tokio-util` | — | `codec::SingleObjectCodec`, `codec::SingleObjectFrameCodec` |
| `bytes` | — | not offered: the encoder already writes into caller buffers (`encode_datum_into`); `tokio-util` brings `BytesMut` where it matters |
| `deflate` | yes (via `alloc`) | always on: the specification requires it. Not a feature. |
| `snappy` | — | `snappy` codec (`snap`; needs `std`) |
| `zstandard` | — | `zstandard` codec (`zstd`; needs `std`) |
| `bzip2` | — | `bzip2` codec (`bzip2`; needs `std`) |
| `xz` | — | `xz` codec (`liblzma`; needs `std`) |
| `md5` | — | `Schema::fingerprint_md5` (`md-5`) |
| `sha256` | — | `Schema::fingerprint_sha256` (`sha2`) |

`bytes`: omitted, as above. Everything else in LIBRARY_STANDARD §2 is offered.

### Dependencies

| Crate | Why | Health |
|---|---|---|
| `miniz_oxide` (required, `no_std`) | deflate / inflate (RFC 1951) | the `flate2` backend; > 300M downloads |
| `ryu-js` (required, `no_std`) | shortest float / double text in ECMAScript notation | boa-dev; > 10M downloads |
| `snap` (opt) | Snappy | BurntSushi; > 100M downloads |
| `zstd` (opt) | Zstandard | gyscos; > 150M downloads, releases in 2025–26 |
| `bzip2` (opt) | bzip2 | trifectatechfoundation; > 100M downloads; pure-Rust backend by default since 0.6 |
| `liblzma` (opt) | XZ (LZMA2) | maintained fork of `xz2`; > 10M downloads, 2025–26 releases |
| `md-5`, `sha2` (opt) | fingerprints | RustCrypto |
| `serde`, `serde_json`, `tokio`, `tokio-util`, `futures-io` (opt) | workspace dependencies | — |
| `utilify-js-json` (opt) | legacy `to_value` / `from_value` | workspace |

## 4. Resource limits on every entry point

All limits have finite defaults and are checked before the memory they
guard is allocated. Existing limits are unchanged; new ones are marked new.

| Limit | Applies to |
|---|---|
| `SchemaOptions::max_depth` (128) | schema JSON nesting: every schema parse (`parse`, `from_serde_json`, `from_value`, container headers, readers) |
| `SchemaOptions::max_default_checks` (2^19; was 2^26) | default validation **and conversion of defaults to `Datum`** (new: same budget) |
| `SchemaOptions::max_canonical_len` (16 MiB) | canonical form; CRC-64, MD5, SHA-256 fingerprints (streamed) |
| `DecodeOptions::max_depth` (1024) | binary decoding, JSON reading (new), resolution transform (new), serde deserialisation (new; serde recursion uses the call stack, so serde entry points default to 128) |
| `DecodeOptions::max_zero_size_items` (2^20) | binary decoding; JSON reading of defaults filled in (new); resolution defaults filled in (new); serde deserialisation (new) |
| `DecodeOptions::max_block_size` (256 MiB) | slice and streaming readers (new: the *compressed* block size read from a stream is limited by it too, before it is buffered); all codecs |
| `DecodeOptions::max_total_size` (1 GiB) | slice and streaming readers (cumulative decompressed bytes, same semantics everywhere) |
| `DecodeOptions::max_metadata_entries` (2^16) | container headers (all readers) |
| `DecodeOptions::max_header_size` (new, 64 MiB) | container header bytes buffered by streaming readers and slice readers |
| `DecodeOptions::max_async_header_size` (new, 256 KiB) | async readers only: they apply the smaller of this and `max_header_size` |
| `JsonOptions::max_output_len` (64 MiB) | JSON text, `to_value`, `serde_json` conversion (new) |
| `JsonReadOptions::max_input_len` (new, 64 MiB) | JSON reading from `io::Read` |
| `ResolveOptions::max_plan_nodes` (new, 2^20) | size of a writer × reader resolution plan |
| `WriterOptions::block_size` (new, 64 KiB target) / `max_block_records` | container writing: a block is flushed when either is reached; memory is one block |
| `SingleObjectCodec` / `SingleObjectFrameCodec` `max_message_len` (new, 1 MiB) and `max_message_work` (new, 2^20 units) | bytes buffered for one single-object message; decode retries are spaced geometrically so total work stays linear |

Every public function documents its cost (time and memory) in a `# Cost`
section or `Cost:` line, as in the eight review rounds; new functions do too.

## 5. Migration

Breaking (unpublished crate, so allowed):

- `SchemaError::Json(utilify_js_json::Error)` → `SchemaError::Json { offset, line, column, message }`.
- `Field::default: Option<utilify_js_json::Value>` is removed;
  `Schema::field_default(record, i)` converts the default to a `Datum` on
  demand (within the default-check budget and depth limit; a default that
  reaches its own record through missing fields fails there rather than at
  parse time), `Field::default_json` keeps the text, `Field::has_default`.
- `Schema::from_value` and `to_value` move behind the `utilify-js-json` feature.
- New `Error` variants (`Io`, `Mismatch`, `Json`, `Unresolved`, `Custom`);
  `Error` and `SchemaError` gain `kind()`.
- Default-validation work is charged per UTF-8 byte instead of per UTF-16
  code unit (same order; strings are now Rust strings).

- `Codec` gains `Zstandard`, `Bzip2`, `Xz`, `Custom`; it moved to the codec
  module (same path at the crate root).
- New `DecodeOptions` limits `max_header_size` (64 MiB) and
  `max_compressed_block_size` (256 MiB), applied by every reader.
- Unknown-codec tests use a name outside the specification (`xz` is now a
  codec).

Everything else keeps its name and behaviour; all earlier regression tests
pass unchanged except where noted above.

## 7. Implementation notes and departures from the plan

- **I/O contracts (review round 1)**: `WriteCore` keeps framed bytes until
  delivered (`outstanding` / `accepted`); writers deliver before accepting
  the next record, so memory is the header plus one framed block plus the
  block being filled. Readers read into a bounded scratch buffer and commit
  only completed reads. Async types are `poll_*` state machines with a
  per-poll budget shared by all inner loops; the `async fn`s wrap them.
- **Cooperative async (review round 4)**: the decoder (`ValueState`),
  resolver (`ResolveState`) and encoder (`EncodeJob`) are resumable state
  machines; the feed core loads blocks through a stepped decompressor and
  the writer core frames blocks through a stepped compressor (64 KiB per
  step for deflate, zstandard, bzip2 and xz; snappy and application codecs
  are one step, bounded by the block limits). Async polls spend at most
  `POLL_WORK` units; partly built values left by an error are dismantled
  in budgeted steps. Counted as one step: the header's copy and schema
  parse (bounded by `max_header_size`) and a resolution plan (bounded by
  `max_plan_nodes`). The zero-size count is now part of the encoder's walk
  (one pass, same rules as the decoder).
- Empty records, arrays and maps are a nesting level in every path.
- **Round 5**: codec work is weighted per codec and level (units per KiB,
  measured so `POLL_WORK` is about 10 ms) and fed in 1–64 KiB pieces;
  snappy has its own incremental block decoder (and chunked compression
  whose element streams are joined); a codec memory limit bounds xz and
  zstandard; payloads, defaults (flattened at plan time), writer-only
  drops and error cleanup are all stepped. Remaining single-call costs
  (zstandard's 128 KiB internal blocks at high levels, bzip2's block sort,
  xz encoder set-up) are measured and documented, with `spawn_blocking`
  advised.
- **Round 6**: snappy literals and back-references are emitted (and
  CRC'd) at most one step's output at a time; bytes read as strings
  (resolution) are validated 64 KiB per step, strict or lossy, with the
  same piecewise UTF-8 machinery as the decoder (lossy output equals
  `String::from_utf8_lossy` of the whole input whatever the piece
  boundaries); every resolution error leaves the value it held in the
  budgeted trash; record set-up (output slots, default budgets), writer
  field skipping, record completion and long default payloads are stepped.
- **Async header parsing (round 6 decision)**: the header's schema is still
  parsed and validated in one step. Making the JSON parser, schema
  builder and default validation resumable would touch every schema path
  for a cost paid once per reader, so async readers instead get their own
  small header limit, `max_async_header_size` (256 KiB by default). Measured
  in a release build (`tests/latency.rs`, `worst_header_poll`), the
  costliest shapes per byte at 256 KiB take at most about 8 ms in one poll
  (deeply nested JSON attributes ~7.7 ms, large map defaults ~4 ms, many
  record fields ~3.4 ms); at 1 MiB they take up to ~30 ms. Raising the limit
  raises setup latency in proportion and is documented on the option.
  Blocking and slice readers keep `max_header_size` alone.
- **Default-check budget (round 7)**: the header size does not bound
  default validation, since a default is re-checked for every union branch
  tried (round 7: a 161 KB header with 1,000 failing record branches took
  128 ms). `SchemaOptions::max_default_checks` already counted every
  value visited across all attempts, but defaulted to 2^26 units (about
  3 ns each). Its default is now 2^19 (about 1.7 ms of validation), for
  every parse, sync included; the same header is rejected in 7.7–7.9 ms
  (mostly parsing). Schemas with very large defaults (more than about
  150,000 values) need a raised budget.
- **Single-object codec (round 7, LIBRARY_STANDARD §3)**: `tokio_util`
  decoders and encoders are synchronous, so `SingleObjectCodec` handles a
  whole message per call, bounded by `max_message_len`, whose default is
  now 1 MiB (measured: a 1 MiB message of a million ints decodes in
  ~8 ms, a million nulls from 15 bytes ~7.7 ms, bounded by the zero-size
  budget). The frame-only `SingleObjectFrameCodec` returns raw messages
  (`SingleObjectFrame`: fingerprint and bytes) after a scan, without
  building values.
- **Work units (rounds 8–9)**: one per value, three more per record,
  array, map or union entered, three more per `string`, `bytes`, `fixed`
  value or map key (they allocate), so a unit costs roughly the same
  whatever the schema shape (24 record wrappers per `int` made a unit of
  the old count about 30 ns against 8 ns for a bare `int`; one-character
  strings about 24 ns). The decoder, the encoder and the single-object
  scanner count these logical units identically and only for completed
  values (the scanner used to count retries of incomplete tokens, so
  chunked input could fail where whole input passed); a zero-size type's
  units are precomputed per type (`Schema::zero_size_work`), since the
  scanner skips such values without walking them. The codecs'
  `max_message_work` (2^20 units) bounds each of scanning, decoding and
  encoding one message; the measured table is on
  `DEFAULT_MAX_MESSAGE_WORK` (worst decode 8.2 ms). Async container polls
  spend the same weights within `POLL_WORK`, plus one unit per 64 bytes.
- **Sized blocks (round 9)**: `block_sizes(true)` used to insert each
  block's `-count, size` header with a splice, shifting everything after
  it (500 nested arrays around a 32 MiB leaf: 250 ms in one poll). The
  encoder now walks the value twice: a measuring pass (payloads measured,
  not copied, output discarded as it goes) records every block's size in
  order of opening, then the writing pass emits each header before its
  block. The output is byte-identical (minimal varints; the Avro
  specification does not forbid padded varints, but keeping the output
  unchanged was preferred), and the cost is linear: about twice the
  unsized walk, one copy of each payload.
- **Zero-size parity (round 8)**: the encoder charges an array of
  zero-size items one value per item, and each record item's own
  zero-size parts when it is entered, exactly as the decoder does (it had
  charged the parts twice).
- **Async writer copies (round 10)**: every explicit copy on the write
  path is stepped within `POLL_WORK`: map keys go through the payload
  path, raw appends are copied in 64 KiB pieces, and framing queues the
  block header, the block's data buffer and the sync marker as separate
  outstanding pieces (the data is written from its own buffer, never
  copied). Async writers offer the sink at most 64 KiB per write call, so
  at most `POLL_BUDGET × 64 KiB` per poll.
- **serde recursion**: the deserializer's dispatch is split into one small
  function per kind, so unoptimised builds also fit the 128-level default
  on a 512 KiB stack.

- **serde**: serialisation builds a `Datum` against the schema (union
  branches chosen by the kind of Rust value; record fields by name, in any
  order, missing ones from defaults) and encodes it; deserialisation reads
  the binary input directly into the visitor, borrowing `&str` / `&[u8]`.
  `from_datum` encodes the datum and deserializes those bytes (one code
  path instead of a second `Deserializer`). serde recursion is bounded by
  `SERDE_MAX_DEPTH` (128) in the helpers.
- **`serde_json` interop** goes through the JSON encoding's text
  (`write_json` + `serde_json::from_str`, and back), which carries the
  output limit and serde_json's own nesting limit (its `Value` drops
  recursively).
- **Union branch choice in resolution** (decided in review): the
  specification's rule is the default and `ResolveOptions::SPEC` — the
  first reader branch that matches, promotions included (avsc agrees; the
  differential runs this way). Consequence, documented: `["float", "long"]`
  resolved against itself reads a `long` as the `float` branch.
  `ResolveOptions::JAVA_COMPAT` / `prefer_exact_branch(true)` takes exact
  matches first (identity for identical schemas; the property tests use it).
- Failures that sit behind a writer union branch are deferred to decode
  time (`Error::Mismatch` when that branch occurs); `check_compatibility`
  still rejects them.
- **Resolution** decodes with the writer's schema and transforms the
  `Datum` (iteratively), rather than a second resolving decoder: one
  decoder keeps every limit; resolution errors that depend on the data
  carry a message, not a byte offset.
- **Single-object codec**: messages have no length, so a resumable length
  scanner steps over complete tokens as bytes arrive (linear, no re-reads,
  no delay), then the message is decoded once.
- **Compressed-block checks**: trailing bytes after the compressed stream
  are detected for `deflate` (as before); the read-based `zstandard`,
  `bzip2` and `xz` decoders do not report where their stream ended.
- **no_std** uses `BTreeMap` / `BTreeSet` (no randomness for hash seeds;
  O(log n) lookups); without `std` the fingerprint is recomputed per call
  and the default sync marker is derived from the schema text.
- **Compatibility check**: `check_compatibility` = the plan builds and no
  writer union branch or enum symbol is left without a match.


## 6. Test plan

- Spec vectors (existing) plus encoder vectors: every binary example of the
  specification encoded and compared byte for byte.
- Apache Avro shared test data (existing): additionally re-encode
  `weather.json` and compare with `weather.avro` blocks; read `interop.avsc`
  and round-trip a generated value.
- Differential vs avsc (black box, `tools/reference/avro`): existing decode
  fixtures, plus avsc encodings of avsc JSON (our encoder must produce the
  same bytes), resolution pairs (avsc `createResolver`), container files
  written by avsc (null / deflate) read by us.
- Property tests: `decode(encode(x)) == x` for random schemas and values;
  `from_json(to_json(x)) == x`; container write → read for every codec;
  resolution with reader == writer is identity; resolution through
  promotions; serde round trips of derived types; never-panic on arbitrary
  input for every reader.
- Async tests (tokio runtime in dev, futures `block_on`): async readers /
  writers produce and accept the same bytes as the sync ones, with tiny
  read / write chunks.
- tokio-util codec: split messages at every byte boundary.
- Feature combinations: `--no-default-features`, `--features alloc`, each
  feature alone, `--all-features`.
- Fuzz targets (`fuzz/`): container (slice + streaming), datum, schema,
  json_read, resolve, serde_de, single_object_codec; 120 s each.
- Deep nesting on a 512 KiB stack: encoder, JSON reader, resolver, Json
  document drop.
