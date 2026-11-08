# utilify-csv design

## Scope

The crate implements **RFC 4180**, *Common Format and MIME Type for
Comma-Separated Values (CSV) Files* (October 2005):

- §2 rules 1–7 and the ABNF (`file`, `header`, `record`, `field`,
  `escaped`, `non-escaped`, `TEXTDATA`), for reading and writing. Strict by
  default: CRLF, comma, double quote, equal field counts, no control
  characters.
- §3, the `text/csv` MIME parameters: `header=present|absent`
  (`ReadOptions::has_headers`, `WriteOptions::has_headers`) and `charset`
  (UTF-8 for text records; byte records carry any ASCII-compatible
  encoding through untouched).

The common dialects are opt-in relaxations, each documented with the
clause it relaxes: other delimiters (one or several characters, or one
string), another quote or none, other line breaks (any of CR / LF /
CRLF, one custom character, or a string), ragged records, lenient quotes, control characters, BOM
handling, empty-line skipping, comment lines, ASCII-only fields, and a
per-record size limit.

Beyond the format:

- a streaming reader and writer over `std::io::Read` / `Write`, a
  zero-copy slice reader, and async mirrors over tokio and futures-io;
- records with borrowed `&str` / `&[u8]` fields, header handling;
- serde: rows into structs by header name or by position, structs into
  rows (with the header written from the field names);
- CSV ⇄ JSON conversion with key flattening, behind features, over
  `serde_json::Value` (`serde_json`) and over `utilify_js_json::Value`
  (`utilify-js-json`, JavaScript semantics).

Out of scope, with reasons:

- **Encodings other than UTF-8 for text.** RFC 4180 §3 allows any
  charset; decoding is a separate concern (`encoding_rs` and friends).
  Byte records pass every byte that is not structural through unchanged,
  so an ASCII-compatible encoding can be read and decoded by the caller.
- **Escape characters (`\"`)** and **trimming**: neither is in RFC 4180 and
  both change field data; they can be added later as options.
- **Type inference** of field text: CSV has no types. Serde's
  `deserialize_any` gives strings; typed targets parse the text.

## Public API (after)

```
utilify_csv
├── ReadOptions, Terminator              dialect + limits, presets RFC4180 / LENIENT
├── read(&str) / ReadOptions::{read, read_bytes, validate}
├── ByteRecord, StringRecord (+ Iter)    one record: a buffer and field ends
├── SliceReader<'a>                      zero-copy reader over &'a [u8] / &'a str
├── Reader<R: io::Read>                  streaming reader (std)
│     read_record / read_byte_record / headers / byte_headers / position
│     records() / byte_records() / deserialize::<T>()  (iterators)
├── WriteOptions, QuoteStyle (Necessary/Always/NonNumeric/Never), LineEnding
├── write(&[R]) / WriteOptions::{write, write_into, write_fmt}
├── Writer<W: Output>                    streaming writer (any io::Write)
│     write_field / write_record / end_record / serialize / flush / into_inner
├── Output (sealed)                      io::Write, or Vec<u8> without std
├── Error, ErrorKind, Position, Limit, Result
├── from_str, from_slice, from_reader, Deserializer<S>         (serde)
├── to_string, to_vec, to_writer, Serializer                  (serde)
├── tokio::{AsyncReader, AsyncWriter}                          (tokio)
├── futures::{AsyncReader, AsyncWriter}                        (futures-io)
├── codec::CsvCodec  (tokio_util Decoder/Encoder)              (tokio-util)
├── CsvToJsonOptions, JsonToCsvOptions, FlattenOptions, Shape  (either JSON feature)
├── json::{csv_to_json, json_to_csv, flatten}  serde_json::Value (serde_json)
└── js::{csv_to_json, json_to_csv, flatten}    utilify_js_json::Value (utilify-js-json)
```

### Reading

One push-based state machine (`core.rs`) reads bytes in arbitrary chunks
and is shared by every reader: it never looks ahead (a CR, a quote inside
a quoted field and a partial UTF-8 sequence are states), so a chunk
boundary can fall anywhere. It decodes UTF-8 itself: text reads report
invalid UTF-8 at its exact position; byte reads keep invalid bytes as
data. It tracks the byte offset, line and column incrementally, so every
error carries a `Position { byte, line, column, record, field }` at no
extra cost (the old reader rescanned the input on error).

- `SliceReader` feeds the whole slice and records, per field, whether its
  text is a contiguous run of the input; serde then borrows those fields
  (`&'de str`, `&'de [u8]`) and copies only fields with doubled quotes
  (or lenient-quote joins).
- `Reader<R>` owns an 8 KiB buffer; `AsyncReader` does the same over
  `poll_read`; `CsvCodec` feeds a `BytesMut`.
- Headers: with `has_headers` (default on, RFC 4180 §3 `header=present`)
  the first record is the header, returned by `headers()` and used for
  deserializing by name. `read` / `read_bytes` return every record,
  header included, as before.
- Errors end the reader, except `ErrorKind::FieldCount`, which is reported
  for its record and reading continues after it.

### Separator strings

A delimiter or terminator of several characters (`delimiter_str`,
`terminator_str`) is matched outside quotes by an Aho–Corasick automaton
over characters, built once per reader. A node keeps up to two edges
inline (always so for one delimiter string and one terminator string);
nodes with more (a terminator set's strings sharing a prefix) look them up
in a shared sorted table, out of line, so the common case pays nothing
for them. Tokens that may start a separator are held
(with their positions) instead of being processed; when the automaton
falls back, the tokens that can no longer be part of a separator go
through the ordinary state machine as data, in order and at their own
positions, so errors, spans and limits are as for any other data. The
reader still never looks ahead, and every reader shares it. Validation
keeps the strings from containing one another (and the quote and comment
characters out of them), so at most one separator can start at any point
and the earliest match to end is the leftmost. The plain-data fast path
stops at a separator's first byte and while tokens are held.

### Terminator sets

A terminator set (`terminators`, `terminator_strs`) is its own
terminator mode: its characters go into a `CharSet` (bitmap for ASCII,
sorted list otherwise) and the plain-data stop bitmap, its strings into
the separator automaton with the delimiter string. A CR, when the set
also holds LF, enters the same `CrAny` state as `Terminator::Any`, so CR
LF is one break and a lone CR waits for the next byte; every other
terminator ends the record at once, so two in a row give an empty record.
Validation keeps terminator characters out of the strings and the
strings from containing one another (checked with the automaton's
failure links, O(m log m)), so a character is never both a terminator
and part of a pending string match. Sets of one member, or of CR and LF,
are normalised to the single-terminator forms by the setters. A set
always takes the separator path (`sep_token`, which tests its characters
before the ordinary state machine), so the single-terminator paths run
the code they ran before: measured on 32 MiB of mixed quoted and
unquoted fields, throughput is within noise for CRLF, `Any`, a character
and a terminator string (about 1% more instructions for the string, from
the generalised automaton). A set of characters reads at about 80% of
the speed of a single terminator.

The writer matches its strings byte by byte with Knuth–Morris–Pratt
tables kept in `WriteOptions` (computed by the `const` setters; the
strings are inline, at most 32 bytes, so `WriteOptions` stays `Copy`).
Besides a whole separator, a field is quoted when it ends with a proper
prefix of a separator whose rest begins either separator: the writer does
not know which one comes next, and the reader would otherwise find a
separator starting inside the field. Which prefixes do that is
precomputed as a bitmask per string, so the per-field cost without
separator strings is unchanged.

### Writing

`WriterCore` writes one field at a time into a `Vec<u8>`, measuring and
checking it first (quoting decision, control characters), and enforces
equal field counts unless `flexible` (RFC 4180 §2 rule 4; the strict
writer refuses what the strict reader refuses). A lone empty field is
deferred until the record ends, so the "quote a lone empty field" rule
works when streaming; `quote_lone_empty_field(false)` writes it as an
empty line instead (still quoted without a final line ending, as an
empty last line would vanish). `final_line_ending(false)` writes each line ending
before the next record instead of after the last one. `Writer` flushes
to its `Output` whenever its buffer passes 8 KiB.

### Serde

- Record deserializer: struct by header name (with headers) or by
  position (without); tuple / seq by position; map by header; a single
  scalar from a one-field record. Fields: `bool` (`true` / `false`),
  integers and floats via `str::parse`, `char`, strings (borrowed when
  the field is contiguous in a slice input), bytes, `Option` (empty →
  `None`), unit (empty), unit enum variants by name, newtypes.
  `deserialize_any` gives the text.
- Record serializer: struct / map / tuple / seq / scalar → one record;
  fields are scalars (`None` and unit → empty, unit variants → name);
  `serialize_map` makes `#[serde(flatten)]` work. With `has_headers`, the
  first struct or map serialized writes its names as the header.
- Document level: `from_str` / `from_slice` / `from_reader` deserialize a
  sequence of records (`Vec<Row>`); `to_string` / `to_vec` / `to_writer`
  serialize a sequence (or one struct/map) as records.

### Errors

`Error` is a boxed struct (one pointer wide): `kind() -> &ErrorKind`
(`#[non_exhaustive]`), `position() -> Option<Position>`, `source()` for
I/O errors (kept in an `Arc` so `Error` stays `Clone`). `PartialEq`
compares kind and position. `From<Error> for io::Error`,
`From<io::Error> for Error`, `serde::de::Error` / `serde::ser::Error`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `Reader`, `Writer` over `io::Write`, `from_reader` / `to_writer`, `io::Error` integration, `std::error::Error` |
| `alloc` | (implied) | the core reader / writer, records, `SliceReader`, `read` / `write`, serde over slices and `Vec<u8>`. The crate always needs an allocator; the feature exists so `--features alloc` names the `no_std` build |
| `serde` | no | the serde data format above |
| `serde_json` | no | `json::{csv_to_json, json_to_csv, flatten}` over `serde_json::Value` (implies `std`) |
| `utilify-js-json` | no | `js::{…}` over `utilify_js_json::Value`, JavaScript semantics (implies `std`) |
| `tokio` | no | `tokio::{AsyncReader, AsyncWriter}` |
| `futures-io` | no | `futures::{AsyncReader, AsyncWriter}` |
| `tokio-util` | no | `codec::CsvCodec` (`Decoder` / `Encoder`), with `bytes` |

`bytes` is not a separate feature: the reader and writer copy each field
once into a record buffer, so `Buf` / `BufMut` would not remove a copy;
the codec uses `BytesMut` through `tokio-util`.

`no_std`: the crate is `#![no_std]` with `alloc`; `std` adds the I/O
types. The JSON features need `std` (`HashMap` in the path trie keeps
it O(1) per step; `utilify-js-json` is a `std` crate).

Dependencies: only the workspace ones (`serde`, `serde_json`, `tokio`,
`tokio-util`, `futures-io`, `bytes`) and `utilify-js-json`, all optional.
Dev: `proptest`, `serde` (derive), `serde_json`, `tokio` (rt, macros, io-util), `utilify-js-json`.

## Resource limits on every entry point

Every entry point runs in time and extra memory **O(input + configured
limits)**:

| Entry point | Time | Memory besides input and result |
|---|---|---|
| `read`, `read_bytes`, `SliceReader` | O(n + d log d) | one record buffer, at most `max_record_len` bytes + 8 bytes per field |
| `Reader`, `AsyncReader`, `CsvCodec` | O(n + d log d) | 8 KiB input buffer + one record (`max_record_len`) |
| `write`, `Writer`, `AsyncWriter`, `CsvCodec` encoder | O(output) | 8 KiB buffer + the field being written (already in the caller's memory) |
| serde record de / ser | O(record) | none / one record's output |
| `from_*` / `to_*` | as the reader / writer | as the reader / writer |
| JSON conversions | as documented before (unchanged) | trie, slots, frames, bounded by the JSON limits |

`ReadOptions::max_record_len` (64 MiB by default, `Limit::RecordLen`)
bounds one record's input bytes (terminator included), and
`ReadOptions::max_fields` (2²⁰, `Limit::Fields`) its field count
(each field costs 8 bytes of bookkeeping, 16 more in the slice reader,
so a flood of delimiters would otherwise hold ~8–24 bytes per input
byte). A streaming reader holds at most one such record however long
the input. Comment lines and skipped empty lines are consumed without
being stored.

JSON → CSV and `flatten` check each path's length against the name
budget before a key extends it (the path trie borrows the keys and
never builds a path), and each new name before it is stored: a
126-deep chain of 64 KiB keys with a leaf at every level, which would
need ~0.5 GB of names, stops at the 16 MiB budget after work linear in
the input (`chain_of_long_keys` tests, both backends).

Serde by header name hands each header name to the target for every
record. Derived structs compare it with their field names (O(1) when
lengths differ); maps copy it, which is the size of what they build.

## Migration (unpublished; breaking)

| Before | After |
|---|---|
| `enum Error { QuoteInUnquotedField { position }, … }` | `struct Error` with `kind()` (`ErrorKind::QuoteInUnquotedField`, …) and `position()` |
| `Position { offset, line, column, record }` (`usize`) | `Position { byte, line, column, record, field }` (`u64`) |
| `Error::InvalidUtf8 { offset }` | `ErrorKind::InvalidUtf8`, position with line / column / record / field |
| `Error::InvalidOutputCharacter { record, field, found }` | `ErrorKind::InvalidOutputCharacter { found }`, position with `record` / `field` / output `byte` |
| `csv_to_json`, `json_to_csv`, `flatten` at the root over `utilify_js_json::Value` | `js::…` behind `utilify-js-json`; `json::…` over `serde_json::Value` behind `serde_json` |
| `WriteOptions::write` accepted ragged records | strict by default (`ErrorKind::FieldCount`); `.flexible(true)` restores it |
| — | `has_headers`, `comment`, `max_record_len` reader options; `flexible`, `has_headers` writer options |

## Test plan

- RFC 4180 §2 examples and ABNF (existing `spec_vectors.rs`), csv-spectrum
  conformance files (existing), every old API test ported.
- Differential: `tools/reference/csv/` generates random valid RFC 4180
  files and Python's `csv` module (black box) parses them; the fixture is
  replayed against `read`.
- Streaming: every reader (slice, `Reader` over 1-byte and random chunk
  sizes, async, codec) gives the same records and the same errors with the
  same positions as `read` on arbitrary input (proptest).
- Serde: round trips of structs (by name and position, borrowed fields,
  `Option`, enums, flatten), error positions, header writing.
- Async: tokio (`rt`) and futures-io (a hand-rolled `block_on` with
  readers that return `Pending` and short reads) mirror the sync results.
- Limits: `max_record_len` at its boundary for every reader; the old
  adversarial JSON tests run for both JSON backends where they apply.
- Feature combinations: `cargo check` for no default features, `alloc`,
  each feature alone, all features; MSRV 1.85 for the library.
- Fuzz targets: `read` (against the previous reader), `stream` (slice vs
  `Reader` with chunking vs codec, text and bytes, with small limits),
  `roundtrip` (writer → reader), `serde` (typed rows, streaming vs slice,
  serialize back), `json_to_csv` (utilify-js-json) and `serde_json` (both
  directions).

## I/O contracts (review round 1)

- Readers keep the record being read in the adapter: an I/O error
  (`WouldBlock` included) or a cancelled async read loses nothing.
- Data errors are sticky everywhere; reader `FieldCount` concerns one
  record.
- Writers check every field before writing it and stream it in 8 KiB
  pieces; unsent bytes and their offset survive I/O errors and
  cancellation; a write cancelled mid-record poisons the writer
  (`ErrorKind::Cancelled`). Async `serialize` encodes one record first,
  within `WriteOptions::max_record_len`.
- Async budget: 32 units per poll, one per inner call (any result) and per
  encoded piece; spent, it wakes the task and returns `Pending`.

- `into_inner` returns `IntoInnerError` (the writer and the error), like
  `std::io::BufWriter`. An I/O error from `write_*` either did nothing
  (while delivering earlier output) or accepted the whole field / record.
- Fields are refused by length before scanning; async scans run in
  budgeted 8 KiB pieces (split before a non-continuation byte).
- `json::flatten` caps values kept whole at `max_value_depth` (128).

- Async readers convert text in budgeted steps (state in the reader).
  Two synchronous steps remain because serde cannot be suspended
  (LIBRARY_STANDARD §3 exception for deserialization; serialization is
  offered as a sync method): `deserialize_next` after cooperative framing
  (frame-only alternative: `read_byte_record`), and `AsyncWriter::serialize`
  (await `ready()` first), both within `max_record_len`.

- Memory bounds (content; capacity up to 2×), `L` = `max_record_len`,
  `F` = `max_fields`: readers 8 KiB + 4 × (`L` + 8F) (record, its text,
  header as bytes and as text); writers (all of them, the document
  serializer included) at most 8 KiB + 6 × `L` + 24 × `N` (earlier
  output, one accepted record, the first serialized record's header, the
  kept and the gathered header names, a gathered document record, a
  formatted field; 8 bytes per field offset; `N` ≤ min(F, L)).
  Text reads reuse the caller's record buffers.

- Codecs: one record per `decode`/`encode` call, bounded by
  `max_record_len` and `max_skip_len` (256 KiB each by default: ≤ 4 ms
  measured in release for the slowest inputs); `CsvFrameCodec` frames
  only. The encoder verifies each record with its decoder's settings.

## Status

Implemented as planned. Additions after the assessment of the `csv`
crate: `QuoteStyle::NonNumeric` and `Never`, U+FEFF-leading fields always
quoted, `max_fields`, and the long-key-chain regression tests (the
existing path-length check already bounds it). With `serde_json`, column
order follows `serde_json::Map` iteration (sorted, or insertion order
with `preserve_order`); tests and doctests do not depend on which.
