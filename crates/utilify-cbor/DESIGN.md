# utilify-cbor design

## Scope

The crate implements CBOR as specified by **RFC 8949** (STD 94), all of it:

| RFC 8949 | Coverage |
|---|---|
| §2, §3 data model, encoding, major types, indefinite lengths, floats, simple values | [`Value`], decoder, encoder, low-level [`Encoder`] |
| §3.4 tags: 0, 1 (date/time), 2, 3 (bignums), 4, 5 (decimal fractions, bigfloats), 21–23 (expected conversions), 24 (encoded CBOR), 32 (URI), 33, 34 (base64), 35 (regex), 36 (MIME), 55799 (self-described), the always-invalid 65535, 2^32−1, 2^64−1 | validity checks, constants in `tag`, JSON mapping, serde (bignums ↔ `i128`/`u128`) |
| §4.1 preferred serialization, §4.2 deterministic encoding (core, length-first) | encoder presets, decoder requirements |
| §5 validity (§5.3), key equivalence (§5.6.1), extended generic data model (§3.4.3) | strict decoding by default |
| §6.1, §6.2 JSON mapping | optional features `serde_json`, `utilify-js-json` |
| §8 diagnostic notation, §8.1 indicators | printer (`Display`) and parser (`FromStr`) |
| Appendix A, D, F | conformance tests |

Also:

- **RFC 8742** CBOR sequences: slice API, sync and async sequence readers and
  writers, `tokio-util` codecs.
- **RFC 8746** typed arrays: validity of tags 64–87 (byte string length a
  multiple of the element size; tag 76 is reserved and not interpreted),
  40 and 1040 (multi-dimensional arrays: `[dimensions, elements]`, element
  count = product of dimensions), 41 (homogeneous array: an array). Element
  conversion helpers are out of scope (applications read the bytes).
- Diagnostic notation input also accepts the RFC 8610 Appendix G extensions
  that are in common use: `h''`, `b64''`, `b32''`, `h32''`, `'text'`
  byte strings, `<< >>` embedded CBOR, `/ comments /`, and encoding
  indicators `_0`..`_3` (accepted and ignored: the data model does not keep
  argument widths).

Out of scope, with reasons:

- **Date/time and arbitrary-precision types from other crates** (`chrono`,
  `time`, `num-bigint`): tags 0/1 are validated and reachable through
  `Tagged<T>` / `Value`; bignums map to `i128`/`u128` through serde and to
  big-endian magnitudes through `Value`. Adding third-party type features is
  a later, additive change.
- **A borrowing `Value<'a>`.** `Value` owns its data. Zero-copy decoding is
  offered where it matters, by the serde `Deserializer` (`&'de str`,
  `&'de [u8]`). A second, lifetime-carrying value type would double the
  stack-safe machinery (drop, clone, eq, hash, encode, print) for little gain.
- **`bytes` feature** (`Buf`/`BufMut`): decoding produces owned values, so a
  `Buf` input removes no copy; the codecs already work on `BytesMut`.
  Omitted.

## Public API (after)

```text
utilify_cbor
├── Value, Array, Map, TaggedValue, Simple       data model (Display/FromStr = diagnostic notation)
├── decode, check_well_formed, DecodeOptions, Conformance, DEFAULT_MAX_DEPTH, DEFAULT_MAX_ITEM_SIZE
├── encode, EncodeOptions, KeyOrder
├── Encoder<W>                                    low-level streaming encoder (heads, items)
├── Write                                         byte sink trait (Vec<u8>; any std::io::Write with `std`)
├── TagValidator (trait), TagRegistry            tag extension point (§5.3.2)
├── Tagged<T> (serde wrapper)                     [serde]
├── Error, ErrorKind, Result
├── float                                         exact binary16/32/64 conversions
├── tag                                           tag number constants (RFC 8949 §3.4, RFC 8746)
├── diag::{parse, parse_with, parse_sequence, ParseOptions}   diagnostic notation parser
├── to_vec, to_vec_with, to_writer, from_slice, from_slice_with, from_reader, to_value, from_value,
│   Serializer, Deserializer, StreamDeserializer  [serde]
├── io::{read_value, write_value, SequenceReader, SequenceWriter}     [std]
├── tokio::{read_value, write_value, from_reader, to_writer, SequenceReader, SequenceWriter}  [tokio]
├── futures::{… same names …}                     [futures-io]
├── codec::{CborCodec, SerdeCodec<T>, RawCodec}   [tokio-util]
└── json::{ToJsonOptions, FromJsonOptions, KeyConversion, DuplicateNames, IntegerRange,
           LoneSurrogates, TagConverter,
           to_serde_json, from_serde_json,        [serde_json]
           to_js_json, from_js_json}              [utilify-js-json]
```

Sync first: slice functions, `_into` (`EncodeOptions::encode_into`),
`std::io` streaming. The async modules mirror the sync streaming API name for
name (`read_value`, `write_value`, `from_reader`, `to_writer`,
`SequenceReader`, `SequenceWriter`), take the same options and enforce the
same limits, never spawn tasks, and share one runtime-independent core (the
incremental framer, below).

### Streaming

All readers (sync, tokio, futures, codec) use one **incremental framer**: a
non-recursive state machine that scans heads as bytes arrive, enforces
well-formedness, the depth limit and the item size limit, and reports how
many more bytes it needs. Readers read exactly that much (never past the end
of an item, so a `Read` positioned after an item is left exactly there), so
memory is bounded by the item size limit. When an item is complete it is
decoded from the buffer with the full slice decoder, so streaming and slice
decoding give identical values and identical errors (offsets are relative to
the start of the stream). When the stream ends inside an item, or the framer
finds malformed input, the slice decoder is run on the bytes read so far to
produce the canonical error. The one difference: a head whose item
cannot fit `max_item_size` (a string length, or a declared item count, with
what the enclosing items still need) fails with `ItemTooLarge` before
anything more is read; a slice decoder, which already holds the following
bytes, reports the first error it meets at or after that point
(`UnexpectedEof`, a malformed byte, …).

Async readers decode cooperatively: framing, then a resumable decoder
(`decode::Machine`, whose state lives in the reader) that builds the value
and runs every check (UTF-8 in pieces, duplicate-key digests fed as bytes
arrive, tag 24 content through a resumable framer, tag checks, the
preferred-serialization checks) a bounded amount at a time; the canonical
error for malformed input is produced the same way, and partial or
discarded values are dropped in bounded steps. Typed serde reads check the
item cooperatively, then run the visitors in one step over the checked
frame (the standard's exception), documented on the methods, with
`read_raw` as the frame-only alternative. Every unit of work inside a step
is bounded by a constant: string content is copied, hashed and checked
for its tag (date, URI, base64, tag-24 well-formedness) in pieces as it is
read; deterministic key order is compared in pieces; tags 40/1040 are
checked a dimension or chunk at a time; values to drop (after errors,
validation or a switch to `read_raw`) are taken apart one item or chunk
at a time. Application `TagValidator`s run in one step (user code). The
encoder sorts keys with a resumable merge sort whose key comparisons are
resumable too.

Through serde, an indefinite-length text string keeps its chunks with this
crate's serializer (a reserved name whose payload is the chunks as a
`Display`, through `collect_str`) and is the joined string elsewhere
(§3.2.3); an indefinite-length byte string is joined for every serializer,
since serde passes only contiguous bytes. `Value::serialize_with` with
`EncodeOptions::max_item_size` refuses joins over the limit before
allocating; a `Value` inside another type (its plain `Serialize` impl) has
no such limit (the copy is bounded by the caller's own value, and the output
still goes to the serializer).

Writers stream through a resumable value encoder (`fill` does a bounded
amount of work; containers, captured keys and bignums are walked with
cursors and every payload is split, so its state is proportional to the
nesting depth plus the captured keys of deterministic encodings), so sync and async writers and
codecs use a bounded buffer (codecs: one frame, at most `max_frame_size`). Async methods charge every inner read/write
call (including short and `Interrupted` ones) to a per-call budget and
yield after 32; reads commit bytes to the adapter before yielding, so they
are cancel-safe; writes poison the writer if cancelled. Async serde writes
serialize into memory first, limited by `max_item_size` (the caller's
`Serialize` runs synchronously); options beyond plain preferred
serialization then decode the buffer with the stepped decoder, re-encode it
with the resumable `ValueEncoder` and drop the temporary `Value` through
`Junk`, all charged to the budget, with the state (`Post`) in the writer so
a cancelled call's leftovers are dropped in bounded steps by the next call.
`self_described` alone just prepends the tag head.

The low-level `Encoder<W>` writes heads and items directly (bounded memory,
for producing large or indefinite-length output); it does not check that the
caller nests items correctly.

### serde

- `Serializer<W: Write>` writes preferred serialization directly: shortest
  integers and floats, `i128`/`u128` beyond 64 bits as bignums (§3.4.3),
  `serialize_seq(None)` / `serialize_map(None)` as indefinite lengths, structs
  as maps with text keys, enums externally tagged (`"Unit"`,
  `{"Variant": content}`), bytes as byte strings. Lengths passed by serde are
  checked against the items written. `to_vec_with(&value, &EncodeOptions)`
  serializes, then re-encodes through `Value` when the options ask for more
  than preferred serialization (deterministic key order, definite lengths,
  canonical NaN).
- `Deserializer<'de>` reads slices with borrowed `&'de str` / `&'de [u8]`
  (indefinite-length strings are concatenated into owned buffers). Tags are
  transparent (the content is deserialized), except bignums, which
  deserialize as integers (`u64`/`i64`/`u128`/`i128` as they fit). Validity
  follows `DecodeOptions` (default `STRICT`): unless the options are
  validity-free (`LENIENT` without a tag validator), each top-level item is
  first checked with the validating decoder, so serde input passes exactly
  the checks `decode` applies. The walker itself always checks
  well-formedness, UTF-8, depth and item size.
- `Tagged<T>` (`tag: u64`, `value: T`) serializes as a CBOR tag; in other
  formats as a 2-tuple `[tag, value]`. It deserializes from a CBOR tag (an
  untagged item is an error) or from a 2-sequence elsewhere. This uses a
  private newtype-struct name understood by this crate's serializer and
  deserializer.
- `Value: Serialize + Deserialize`, through private protocols signalled
  only by reserved newtype-struct names (`$utilify_cbor::...`), with all
  metadata as data in the payload: `Value`'s `Deserialize` asks for the
  newtype `$utilify_cbor::Value`; this crate's deserializer answers with
  the raw bytes of the item (already checked against its options), which
  are decoded with the non-recursive decoder; other formats answer with
  the newtype's content (the ordinary representation). No map key, data
  value or type name is ever interpreted. In this crate's format, so
  tags, `undefined`, simple values, indefinite lengths and float widths are
  kept and depth is limited only by `max_depth`. In other formats a
  `Value` maps to the serde data model (tags as `[tag, content]`,
  `undefined` as unit, simple values as integers, indefinite strings
  concatenated).
- Recursion: serde is recursive by design. The `Deserializer` limits
  nesting by `DecodeOptions::recursion_limit` (default 128, like
  `serde_json`), and `Value`'s `Serialize` impl refuses values nested deeper
  than `SERDE_MAX_DEPTH` (128) — `encode` has no such limit. Both are tested
  on a 512 KiB stack.
- `from_reader` reads one item through the framer and deserializes it from
  the buffer (`DeserializeOwned`); trailing data is an error.
  `SequenceReader::deserialize` reads items one by one.
- `to_value` / `from_value` convert between `T` and `Value` (through the
  encoding, so they share the format's exact rules).

### Tag extension point

`trait TagValidator: Send + Sync { fn validate(&self, tag: u64, content:
&Value) -> Result<(), &'static str>; }`, implemented for every
`Fn(u64, &Value) -> Result<(), &'static str>`. `TagRegistry` is a
`TagValidator` that dispatches by tag number (`TagRegistry::new().with(37,
check)`). `DecodeOptions::tag_validator(impl TagValidator + 'static)`
(stored as `Arc<dyn TagValidator>`, so options stay `Clone + Send + Sync`).
The serde walker keeps its per-level stack frame small (measured: about
1 KiB per nesting level in debug builds, like `serde_json`), which is what
makes the 128-level default safe on 512 KiB stacks.
Built-in checks run first. For JSON, `TagConverter = fn(&TaggedValue) ->
Option<Value>` rewrites a tag to a CBOR value that is then mapped by the
§6.1 rules (the converter is not reapplied to its own output), so one
converter serves both JSON back ends.

### Errors

`Error` is an opaque `#[non_exhaustive]` struct (one boxed allocation, so `Result`s stay
pointer-sized on the recursive serde paths): `kind() -> &ErrorKind`
(`#[non_exhaustive]` enum: the well-formedness kinds of Appendix F, the
validity kinds of §5.3, serialization kinds of §4, limits, I/O, serde
messages, JSON conversion, diagnostic syntax), `offset() -> Option<u64>`
(byte offset in the input or stream; for diagnostic notation, the byte
offset in the text plus `line_column()`), `is_well_formedness_error()`,
`is_eof()`. `Display`, `core::error::Error` with `source()` (the
`std::io::Error`, the `utilify-js-json` error), `Clone`, `PartialEq`,
`Send + Sync + 'static`; `From<std::io::Error>`, `From<Error> for
std::io::Error`; `serde::ser::Error` / `serde::de::Error`. `type Result<T,
E = Error>`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `std::io` streaming (`io` module), `from_reader`/`to_writer`, `std::io::Write` as a sink, random hash keys for duplicate-key detection; implies `alloc` |
| `alloc` | (via `std`) | the whole data model, decoder, encoder, diagnostic notation, tags, `no_std` |
| `serde` | no | serde data format, `Value: Serialize + Deserialize`, `Tagged<T>` |
| `serde_json` | no | `json::{to_serde_json, from_serde_json}` and `TryFrom` impls (RFC 8949 §6) |
| `utilify-js-json` | no | `json::{to_js_json, from_js_json}` for `utilify_js_json::Value` (ECMAScript JSON); implies `std` |
| `tokio` | no | `tokio` module (`AsyncRead`/`AsyncWrite`) |
| `futures-io` | no | `futures` module (`futures_io::AsyncRead`/`AsyncWrite`) |
| `tokio-util` | no | `codec::{CborCodec, SerdeCodec, RawCodec}` for CBOR sequences |

With no features at all, only `float` (pure `core`) is available.

### `no_std`

`#![no_std]` with `extern crate alloc`. Everything except I/O works with
`alloc`. Duplicate-key detection uses keyed SipHash-1-3 digests
(implemented here from the SipHash paper, with its test vector) in a
`BTreeSet`; with `std` the keys are random per decoder (`RandomState`),
without `std` they are fixed. A digest collision can only make the decoder
report a duplicate key that is not one (never accept a duplicate); with
128-bit digests this is negligible, and with random keys it cannot be
provoked.

### Dependencies

Only workspace dependencies, all optional: `serde`, `serde_json`, `tokio`
(`io-util`), `tokio-util` (`codec`), `bytes` (with `tokio-util`),
`futures-io`, `futures-util` (`io`, for `AsyncReadExt`). `utilify-js-json`
(workspace crate, optional). Dev: `proptest`, `serde` (derive),
`serde_bytes`, `tokio` (`rt`, `macros`), `tokio-util`, `futures-util`.

## Resource limits

| Limit | Default | Applies to |
|---|---|---|
| `max_depth` | 1024 (`DEFAULT_MAX_DEPTH`) | every decoder (slice, sequence, reader, async, codec, serde walker), diagnostic parser; arrays, maps and tags count |
| `max_frame_size` | 32 KiB (`codec::DEFAULT_MAX_FRAME_SIZE`) | `tokio-util` codecs in both directions: `Decoder`/`Encoder` are synchronous, so one call handles one frame; 32 KiB keeps the worst cases measured (one item per byte; deterministic maps of one-byte keys) near 2 ms decoding and 4 ms encoding in release builds (64 KiB measured up to 10 ms); the `Value` encoder first checks (in at most about `max_frame_size` steps) that nodes + chunk heads + payload bytes fit the frame and nesting fits `max_depth`, then encodes into a local buffer capped at the frame size; encoders fail before touching `dst`; `RawCodec` frames only (work per call bounded by the bytes received) for decoding elsewhere; the encoder also re-frames its output with the decoder's limits (depth including a generated self-described tag) before appending |
| `recursion_limit` | 128 | the serde `Deserializer` (recursive by nature); `Value: Serialize` refuses deeper values |
| `max_item_size` | 64 MiB (`DEFAULT_MAX_ITEM_SIZE`) | encoded size of one data item, every decoder; readers check it before reading a payload, so a hostile length never allocates or waits |

Memory is linear in the input: no capacity is reserved from length headers
(serde `size_hint`s are capped by the bytes left), readers grow buffers as
data arrives, decoding/encoding/dropping/cloning/comparing/hashing/printing
never recurse. Duplicate detection is linear (bottom-up digests).
Deterministic encoding of nested keys is linear (ropes). Internal
re-decoding of the crate's own output (clone, `to_definite`, `to_value`)
uses unlimited options, as the input is already in memory.

## Migration from the CBOR/JSON crate

| Before | After |
|---|---|
| `enum Error { DuplicateMapKey { offset }, … }` | `struct Error` with `kind() -> &ErrorKind` (`ErrorKind::DuplicateMapKey`) and `offset() -> Option<u64>` |
| `Tagged { number, content }` (in `Value::Tag`) | `TaggedValue { number, content }`; `Tagged<T>` is now the serde wrapper |
| `TagValidator = fn(u64, &Value) -> …` | `trait TagValidator` (closures and fns implement it), `TagRegistry`; `DecodeOptions::tag_validator` is no longer `const` |
| `to_json`, `from_json`, `js_json` (always on) | `json::to_js_json`, `json::from_js_json`, `json::js_json` behind `utilify-js-json`; `json::to_serde_json`, `json::from_serde_json` behind `serde_json`; options moved to `json` |
| `TagConverter = fn(&Tagged) -> Option<utilify_js_json::Value>` | `fn(&TaggedValue) -> Option<Value>` (backend-neutral; the result is mapped by §6.1) |
| unlimited item size | `max_item_size`, default 64 MiB |
| — | serde, streaming, async, codecs, diagnostic parser, RFC 8746 validity, `Hash` for `Value` |

## Test plan

- Keep every existing test (Appendix A, Appendix F, §3.4/§4/§5/§6 examples,
  exhaustive binary16, property tests, deep nesting on 512 KiB stacks,
  review regressions, linear-work counters), migrated to the new error API;
  JSON tests run with `utilify-js-json` and are mirrored for `serde_json`.
- SipHash-1-3 reference vector; JS number formatting against
  `utilify_js_json::number_to_string` (when available) and fixed cases.
- serde: derive round trips (structs, enums, options, maps with non-string
  keys, bytes, `i128`/`u128` bignums, borrowed `&str`/`&[u8]`), fixed byte
  expectations, `Value` exactness (tags, undefined, simple, indefinite),
  `Tagged<T>` in CBOR and in `serde_json`, strict validity through serde
  (duplicate keys, tag content), recursion limit on a 512 KiB stack,
  `to_vec_with` deterministic.
- Streaming: `SequenceReader` over a reader that returns one byte at a time
  equals `decode_sequence` (values and errors, with stream offsets); stops
  exactly at item boundaries; hostile lengths fail with `ItemTooLarge`
  without allocating; `SequenceWriter`; `Encoder` output equals `encode`.
- Async: the same over tokio (`tokio::io::duplex`, chunked readers) and
  futures-io (`futures_util::io::Cursor`); codec over `BytesMut` split at
  every position.
- Diagnostic notation: Appendix A diagnostic strings parse to the encoded
  items; print → parse round trip property; RFC 8610 G extensions; syntax
  errors with positions; deep nesting on a small stack.
- RFC 8746 validity examples.
- Feature combinations: `--no-default-features`, `--features alloc`, each
  feature alone, `--all-features`; MSRV 1.85 for all of them.
- Fuzz targets: `decode`, `round_trip`, `json` (utilify-js-json), `serde`
  (from_slice into `Value` and typed structures, to_vec round trip),
  `stream` (chunked `SequenceReader` and codec equal slice decoding),
  `diag` (parse never panics; print → parse round trip). 120 s each.
