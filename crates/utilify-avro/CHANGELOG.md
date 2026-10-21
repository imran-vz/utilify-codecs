# Changelog

All notable changes to this crate are documented here, in the
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## [0.1.0] - unreleased

### Added

- Binary encoding: `encode_datum`, `encode_datum_into`, `EncodeOptions`
  (block items, sized blocks, depth limit); single-object encoding
  (`encode_single_object`, `_into`, `SINGLE_OBJECT_MARKER`).
- Object container writing: `write_container`, `ContainerWriter` (std),
  `WriterOptions` (codec, level, block size and records, sync marker,
  metadata); the writer stores the schema's full text (`Schema::text`).
- Streaming container reading: `ContainerReader` over `std::io::Read`;
  `ReadOptions` and `read_container_with` (application codecs, reader
  schema). Every reader drives one sans-IO core.
- Async containers: `tokio::{ContainerReader, ContainerWriter}` and
  `futures_io::{ContainerReader, ContainerWriter}`.
- Codecs: `zstandard`, `bzip2`, `xz` (features), compression for every
  codec, and `BlockCodec` / `CodecRegistry` for application codecs.
- Schema resolution: `Resolution`, `ResolveOptions` (plan limit,
  `prefer_exact_branch`), `check_compatibility`.
- JSON-encoding reader: `from_json`, `from_json_with`, `from_json_slice`,
  `from_json_reader`, `json_values`, `JsonReadOptions`.
- serde (feature `serde`): the `serde` module (`to_vec`, `to_datum`,
  `from_slice` with borrowing, `from_datum`, single-object and resolved
  variants), `Serialize` / `Deserialize` for `Datum`.
- `serde_json` feature: `datum_to_json_value`, `datum_from_json_value`,
  `Schema::from_serde_json`.
- `tokio-util` feature: `codec::SingleObjectCodec`.
- MD5 and SHA-256 fingerprints (features `md5`, `sha256`).
- `logical` module: `Decimal`, `Duration`, `Uuid`.
- `Schema::field_default`, `Schema::field_index`, `Schema::text`,
  `Schema::attributes`, `Schema::attribute`, `Schema::logical_type_name`;
  `Field::attributes`, `Field::has_default`.
- `Error::{Mismatch, Json, Io, Custom}`, `ErrorKind`, `SchemaErrorKind`,
  `SchemaError::Incompatible`, `kind()`, `line_column()`, `Result`,
  `From<Error> for std::io::Error`.
- `no_std` + `alloc` build; MSRV 1.85 for every feature combination.
- `DecodeOptions::max_header_size`, `max_compressed_block_size`.

### Changed (library review round 10)

- Map keys are encoded through the stepped payload path (and measured
  without copying when sizing blocks).
- Async `append_encoded` copies the record in 64 KiB pieces within
  `POLL_WORK` (cancel-safe, rolled back by the next call).
- Framed blocks are queued as separate pieces (count and size, the data's
  own buffer, the sync marker) instead of being copied into one output
  buffer; async writers hand the sink at most 64 KiB per write.
- Documented: sized blocks keep one `u64` per non-empty block while a
  value is measured.

### Changed (library review round 9)

- Sized blocks (`EncodeOptions::block_sizes`) are written in two passes
  (measure, then write) instead of shifting the output for every block
  header: linear cost, byte-identical output.
- Single-object work is counted in logical units, identically by the
  encoder, the scanner and the decoder and only for completed values, so
  acceptance no longer depends on how the input is chunked.
- Values that allocate (`string`, `bytes`, `fixed`, map keys) cost three
  more units; measured worst decode at the default budget is 8.2 ms
  (table on `DEFAULT_MAX_MESSAGE_WORK`).

### Changed (library review round 8)

- Single-object codecs gain `max_message_work` (`DEFAULT_MAX_MESSAGE_WORK`,
  2^20 units) bounding the work of scanning, decoding and encoding one
  message, whatever the schema's shape (record wrappers no longer
  amplify a 1 MiB message into hundreds of milliseconds).
- Work units charge three more per record, array, map or union entered,
  in the decoder, the encoder and the scanner (async polls included).
- The encoder no longer counts a zero-size array item's parts twice:
  encoding and decoding agree at the `max_zero_size_items` boundary.

### Changed (library review round 7)

- `DEFAULT_MAX_DEFAULT_CHECKS` is 2^19 units (was 2^26): default
  validation, counted across every union branch tried, now costs at most
  about 1.7 ms, for sync parsing and async headers alike.
- `DEFAULT_MAX_MESSAGE_LEN` is 1 MiB (was 16 MiB): a single-object codec
  call decodes or encodes one whole message, so the limit bounds it.
  New frame-only `codec::SingleObjectFrameCodec` and `SingleObjectFrame`
  (raw messages with their fingerprint, not decoded).
- Long map keys are read through the stepped payload path (64 KiB pieces,
  strict or lossy).
- A record whose block then fails (trailing data) is dropped in budgeted
  steps before the error is reported.
- Xz stream padding is checked in pieces.

### Changed (library review round 6)

- Snappy blocks: a long literal (or back-reference) is emitted and CRC'd
  at most one step's output at a time (a 128 MiB literal no longer lands
  in one poll).
- Resolution: bytes read as a string are validated 64 KiB per step,
  strict or lossy, and lossy replacement is charged extra; every
  resolution error leaves the value it held (including the inside of an
  unmatched writer union branch) in the budgeted trash; record set-up,
  skipped writer fields, record completion, error clean-up and long
  default payloads (copied in 64 KiB pieces) are stepped and charged.
- Lossy string decoding keeps carrying a character cut by a piece
  boundary after an invalid byte, so output equals
  `String::from_utf8_lossy` of the whole value; lossy short strings are
  charged for replacement.
- New `DecodeOptions::max_async_header_size` (`DEFAULT_MAX_ASYNC_HEADER_SIZE`,
  256 KiB): async readers apply the smaller of it and `max_header_size`,
  bounding the one-step header parse (about 8 ms measured, see
  DESIGN.md); blocking and slice readers are unchanged.
- README list continuation lines indented (`clippy::doc_lazy_continuation`).

### Changed (library review round 5)

- `DecodeOptions::max_codec_memory` (128 MiB): liblzma's memory limit and
  zstandard's largest window; writers refuse levels needing more.
- Snappy blocks are decoded element by element (no allocation of the
  advertised length) with the checksum in steps, and compressed in 64 KiB
  pieces; null blocks are checked against the limits before they are
  copied, and stored blocks are copied in steps.
- Async work is weighted per codec and level (about 10 ms per poll at
  default levels; see the latency table), long payloads are copied in
  pieces, reader defaults are rebuilt and dropped values dismantled in
  steps, and partial values left by an error are dropped over the
  following polls.

### Changed (library review round 4)

- Async readers and writers are cooperative for CPU work too
  (`POLL_WORK`): stepped decoding, resolution, encoding, and 64 KiB
  (de)compression steps for deflate, zstandard, bzip2 and xz.
- Writers validate the embedded schema against the reader limits' schema
  options and measure the header before building it.
- Empty records, arrays and maps count as a nesting level in binary
  decoding (as everywhere else).
- Single-object and serde errors report offsets in the whole message.

### Changed (library review round 3)

- `WriterOptions::reader_limits`: writers mirror configurable reader limits
  (default `DecodeOptions::SPEC`), including depth; the file-total limit is
  `Error::LimitExceeded`; raw appends charge records of a zero-size root.
- The single-object scanner and encoder apply the decoder's zero-size and
  depth accounting (zero-byte records are charged, not walked).
- The zero-size count is bounded by depth and budget and skips zero-byte
  subtrees.
- serde: tuple and struct variants count their union level.
- `ResolveOptions::JAVA_COMPAT` prefers the branch with the same fullname;
  self-resolution under `SPEC` is documented for same-named types.
- Bad container magic is reported as soon as four bytes arrive.
- The sync `ContainerWriter::into_inner` returns `W`.

### Changed (library review round 2)

- Async writers: `close(&mut self)` / `poll_close` (cancel-safe) and
  `into_inner`; `finish(self)` is documented as not cancel-safe. The sync
  writer gains `close` and `into_inner` too.
- Container headers are read with a resumable scanner that asks for exactly
  the next token's bytes (no waiting for 4 KiB on an open connection).
- Resolution: aliases match the writer's fullname exactly.
- serde: the serializer counts nesting levels as the decoder does (unions
  included; substituted defaults count from their field); a map entry is
  read only once its value is.
- `datum_to_json_value` charges a union branch name before building it.
- Writers mirror the default reader's zero-size and total-size budgets.

### Changed (library review round 1)

- Writers keep the header and framed blocks until the wrapped writer has
  accepted every byte (`append` `Err` = not accepted; retryable I/O errors,
  `FinishError` returns the writer; sticky compression errors); nothing is
  written on creation (`ContainerWriter::new` is no longer `async`).
- Streaming readers read through a 16 KiB scratch buffer and keep only the
  bytes that arrived; async readers and writers are `poll_*` based with a
  per-poll budget (`POLL_BUDGET`) and are cancel-safe.
- serde: collections must be read whole (array/map terminators, every
  record field, every `fixed` byte); the serializer has a depth limit;
  a union is one nesting level everywhere.
- `serde_json` conversions walk values iteratively and charge the
  documented storage estimate (`SERDE_JSON_MAX_DEPTH`).
- Defaults filled in are charged to `max_zero_size_items` and `max_depth`
  before they are built (JSON reading, resolution).
- Resolution: the specification's union rule (first match, promotions
  included) is the default; `ResolveOptions::JAVA_COMPAT` prefers exact
  matches. Failures behind a writer union branch are reported when that
  branch occurs.
- `EncodeOptions::max_output_len`; the single-object codec refuses to encode
  messages its decoder would reject and handles limits below 10 bytes.
- `bzip2` and `xz` blocks with trailing data are rejected (strict).
- The JSON reader rejects `{"null": null}` (the null branch is bare `null`).
- `utilify-json` is now `utilify-js-json` (feature and crate).

### Changed

- Schema documents are read by the crate's own strict JSON parser;
  `utilify-js-json` is an optional feature (`to_value`, `Schema::from_value`).
- `SchemaError::Json` carries offset, line and column.
- `Field::default` (a `utilify_js_json::Value`) is replaced by
  `Schema::field_default`.
- Default-value validation charges UTF-8 bytes (was UTF-16 code units).

### Kept from the review rounds

- Avro 1.12 schema parsing and validation (names, namespaces, aliases,
  defaults, logical types), Parsing Canonical Form and Rabin fingerprints.
- Binary decoding, single-object decoding, container reading with `null`,
  `deflate` and `snappy`; strict decoding with opt-in lossy UTF-8,
  unchecked block sizes and truncated-file recovery.
- JSON rendering per the JSON encoding (exact, compact or indented), whole
  files as one array or JSON Lines.
- Every limit (nesting, zero-size items, block, total and output sizes,
  metadata entries, default-check work, canonical-form length), checked
  before allocation; stack-safe decoding, rendering, cloning, comparing and
  dropping; bounded diagnostics.
