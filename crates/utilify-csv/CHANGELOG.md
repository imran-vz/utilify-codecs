# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased] - 0.1.0

### Added (separator strings, lone empty fields)

- Field delimiters and record terminators of several characters:
  `ReadOptions::delimiter_str` and `terminator_str` (any length; getters
  `delimiter_string`, `terminator_string`), `WriteOptions::delimiter_str`
  and `line_ending_str` (at most `WriteOptions::MAX_SEPARATOR_LEN`, 32
  bytes, so `WriteOptions` stays `Copy`; getters `delimiter_string`,
  `line_ending_string`). Outside quotes a field or record ends where the
  first complete separator starts; the writer quotes a field holding a
  separator, a control character of one, or the start of one the next
  separator could complete (documented under `QuoteStyle::Necessary`).
  One-character strings, and `"\r\n"` / `"\n"`, are the existing
  single-character options. Every reader shares the matcher (an
  Aho–Corasick automaton over the two strings), so chunking still does
  not matter; `CsvCodec::new` accepts equal terminator strings.
- `WriteOptions::quote_lone_empty_field` (on by default, as before): off
  writes a record of one empty field as an empty line instead of `""`
  (with `QuoteStyle::Necessary` and a final line ending).
- Tests (`tests/separator_strings.rs`: the reading rule against a
  reference splitter, chunking, write → read round trips, quoting cases,
  validation, codec, async) and the `separators` fuzz target.

### Added (terminator sets)

- `ReadOptions::terminators(&[char])` and `terminator_strs(&[&str])`:
  any of several characters (and strings) ends a record outside quotes;
  getters `terminator_set_chars` and `terminator_set_strings`. Each
  terminator ends one record, so two in a row give an empty record,
  except CR LF when the set holds both CR and LF (one break, as with
  `Terminator::Any`). Validated like delimiters (no overlap with the
  delimiters, quote or comment character; no member containing
  another). Sets of one member, or of CR and LF, equal the existing
  single-terminator options. `CsvCodec::new` accepts a writer line
  ending that is a member of the set.
- The separator-string automaton takes any number of strings.
- Tests (`tests/terminator_sets.rs`: the reading rule against a
  reference splitter, chunking, equivalence with `Terminator::Any`,
  validation, codec, async) and the `terminator_sets` fuzz target.

### Changed (separator strings)

- `ReadOptions` implements `PartialEq`, `Eq` and `Hash` by hand (a
  terminator string replaced by `terminator` is ignored); the reader's
  plain-data fast path tests one bitmap per byte.

- A general-purpose RFC 4180 library around one push-based state machine
  shared by every reader, which never looks ahead (chunk boundaries may
  fall anywhere) and tracks byte, line, column, record and field
  incrementally.
- `SliceReader` over `&[u8]` / `&str` (serde fields borrow from the input
  where they need no unescaping), `Reader` over `std::io::Read`, records
  `StringRecord` (`&str` fields) and `ByteRecord` (`&[u8]` fields, any
  bytes), iterators, header handling (`ReadOptions::has_headers`, on by
  default; `headers()` / `byte_headers()`).
- `Writer` over `std::io::Write` (or `Vec<u8>` without `std`, through the
  sealed `Output` trait): field by field, records, `ByteRecord` /
  `StringRecord`; `WriteOptions::write_into` and `write_fmt`.
- Reader options `comment`, `has_headers`, `max_record_len` (64 MiB,
  `Limit::RecordLen`) and `max_fields` (2²⁰, `Limit::Fields`); writer
  options `flexible` and `has_headers`; quote styles `NonNumeric` and
  `Never` (`ErrorKind::NeedsQuotes` for a field that would not read back).
- `serde`: `from_str`, `from_slice`, `from_reader`, `to_string`, `to_vec`,
  `to_writer`, `Deserializer`, `Serializer`, `Reader::deserialize`,
  `SliceReader::deserialize`, `Writer::serialize`,
  `StringRecord::deserialize`, `ByteRecord::deserialize`; by header name
  or by position, headers written from field names.
- `tokio` and `futures-io`: `AsyncReader` and `AsyncWriter` mirroring the
  sync types; `tokio-util`: `codec::CsvCodec`.
- `serde_json`: `json::{csv_to_json, json_to_csv, flatten}` over
  `serde_json::Value`, with the same limits and cost guarantees as the
  existing conversion.
- `no_std` + `alloc` build of the core.
- Tests: the previous reader as a differential oracle, chunking
  independence for every reader, a CPython `csv` differential fixture,
  serde / async / codec round trips, adversarial tests for both JSON
  backends (including a 126-deep chain of 64 KiB keys); fuzz targets
  `stream`, `serde` and `serde_json`.

### Changed (audit review)

- With `Terminator::Any`, a record ended by CR waits for the next byte (or
  the end) so an LF following it is part of that record's terminator:
  frames carry whole line endings and limits count the LF once.
- `CsvFrameCodec` leaves the stream's BOM out of the first frame;
  `frame_options()` parses any frame on its own exactly as the stream.
- The skip limit's error position no longer depends on chunking.

### Changed (cross-crate audit)

- `CsvCodec`'s encoder checks every record against its own decoder
  settings and appends nothing on failure; `CsvCodec::new` refuses writer
  settings whose frames the reader would not end.
- New `ReadOptions::max_skip_len` (`Limit::SkipLen`) bounds the comment
  and empty lines skipped before a record, for every reader.
- Codec defaults are 256 KiB of record and of skipped input
  (`CODEC_MAX_RECORD_LEN`), a few milliseconds per call; new frame-only
  `CsvFrameCodec`; one record per call documented.
- Runs of plain ASCII data and comment text are taken in one step
  (decoding is several times faster).
- The `serialize` docs say the caller's `Serialize` work is not bounded by
  the writer's limits.

### Changed (library review round 4)

- The serde header pass stops at a sequence or tuple without visiting
  its elements.
- `AsyncWriter::serialize` and `ready` report a stored data error before
  backpressure.
- Text reads convert into the caller's record buffers again (no
  allocation per record once grown).
- The documented memory bounds are complete (readers 8 KiB + 4 × (L + 8F),
  writers 8 KiB + 3 × L, plus capacity slack).

### Changed (library review round 3)

- Every accepting writer call (`end_record` and the document serializer
  included) first delivers what an earlier I/O error left, so a writer
  that cannot deliver holds at most 8 KiB plus one record.
- Async readers convert headers and records to text in budgeted steps,
  kept in the reader; a failed conversion is sticky.
- `AsyncWriter::serialize` is a synchronous step (serde cannot be
  suspended), bounded by `max_record_len`; the new async `ready()` makes
  room for it. `deserialize_next` documents its synchronous step and the
  frame-only alternative.
- Scan pieces move their boundary at most 3 bytes.

### Changed (library review round 2)

- `json::flatten` keeps values whole only up to `FlattenOptions::max_value_depth`
  (128 by default), every one checked before any is copied.
- A header that is not text gives one cached, positioned error (the input
  position of the bad byte); text iterators stop after it. A final
  field-count error is reported once by every reader.
- Unit targets need one empty field; serde names and formatted fields
  (`collect_str`) are collected within the writer's limits, and a
  `Display` error is an error.
- Writers: fields are refused by length before they are scanned; async
  scans and error-path encoding are budgeted; zero-field records count
  against `max_record_len`; `write_record` interrupted by an I/O error
  accepts the whole record; `into_inner` returns `IntoInnerError` with the
  writer; async `shutdown` does not close after a failed flush; async
  `into_inner` is documented as not cancel-safe.

### Changed (library review round 1)

- Data errors are sticky in every reader, writer and the codec: later
  calls (`flush`, `into_inner` included) return the same error; an error
  is never followed by a clean end or `Ok`. `ErrorKind::FieldCount` from a
  reader still concerns one record.
- I/O errors lose nothing and are retryable: readers keep the record being
  read (also across cancelled async reads), writers keep unsent bytes and
  their offset, like `std::io::BufWriter`.
- Async methods are cooperative (a per-poll budget charged for every inner
  call and encoded piece) and document their cancel safety; a write
  cancelled mid-record makes the writer return `ErrorKind::Cancelled`.
- Writers stream each field in 8 KiB pieces and check everything before
  writing; new `WriteOptions::max_record_len` / `max_fields` (the reader's
  defaults); U+FEFF cannot be a writer's delimiter, quote or line ending;
  `QuoteStyle::Never` refuses a lone empty last field without a final line
  ending.
- Serialized structs and maps must keep the header's names and order.
- `StringRecord::from_byte_record` checks each field; text reads check the
  header; positional deserialization refuses extra fields; I/O error
  positions name the current field; `max_fields(0)` is invalid.
- JSON → CSV of an array of arrays is rectangular unless the writer is
  `flexible`, and applies the writer's record limits; `json::flatten`
  clones kept values without recursion and refuses them beyond
  `depth_limit`.

### Changed

- `Error` is a struct with `kind()` (`ErrorKind`, `#[non_exhaustive]`)
  and `position()`; it wraps I/O errors (`source()`), converts to and from
  `std::io::Error`, implements serde's error traits and is `Clone` and
  `PartialEq` (kind and position).
- `Position` is `{ byte, line, column, record, field }` of `u64`
  (`offset` is now `byte`); `InvalidUtf8` and writer errors carry a
  position.
- The CSV ⇄ JSON conversion over `utilify_js_json::Value` moved to
  `js::{csv_to_json, json_to_csv, flatten}` behind the optional
  `utilify-js-json` feature (no longer a default dependency).
- `WriteOptions::write` and the writers refuse records of different
  lengths unless `flexible` (RFC 4180 §2 rule 4), as the strict reader
  does.

## Earlier work (unreleased)

- RFC 4180 reader and writer with positioned errors, strict by default
  with opt-in relaxations; CSV ⇄ JSON conversion with dotted-key
  flattening, every entry point in time and memory O(input + configured
  limits) (six review rounds).
