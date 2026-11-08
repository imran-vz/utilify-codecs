# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate
follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Wire-level tokens (spec "Formats"): `Format` names every format of the
  spec's overview table (`from_marker`, `name`, `Display`); `Token` is one
  object's content (scalar, borrowed payload, or array / map length) with
  `Token::smallest_format`. `TokenReader` pulls `(Format, Token)` pairs from
  a slice, checking what `decode` checks with the same `DecodeOptions`,
  errors and offsets. `TokenWriter` writes tokens in their smallest format
  (`write`, byte-identical to `encode`) or a caller-chosen one
  (`write_as`: e.g. a small integer as uint 64 / int 64, a 3-element array
  as array 16, an extension as ext 8 instead of fixext), with the
  encoder's UTF-8 and timestamp checks, a depth limit (`max_depth`,
  default `DEFAULT_MAX_DEPTH`) and element counting (`finish`).
- `EncodeErrorKind::UnsuitableFormat` and `EncodeErrorKind::Incomplete`.
- Fuzz target `token`.

## [0.1.0] - unreleased

### Added

- MessagePack data model (`Value`) covering the whole type system: Integer
  (`-(2^63)`..`2^64-1`), Float, String as raw bytes, Binary, Array, Map with
  any key type, Extension and the Timestamp extension (type -1). Drop,
  clone, equality, hashing, `Debug` and encoding are iterative.
- Strict decoder with `DecodeError { kind(), offset() }`: truncation,
  reserved byte `0xc1`, trailing bytes, invalid UTF-8, invalid timestamps,
  depth limit. Declared lengths never reserve memory.
- Encoder choosing the smallest format (float 32 when exact, the spec's
  timestamp 32/64/96 selection), writing to a `Vec` or any `io::Write`
  (`encode`, `encode_into`, `encode_to_writer`, `Output`).
- `no_std` + `alloc` support (`alloc` feature; `std` is the default).
- Streams: `decode_from_reader` and `ValueReader` read exactly one object
  at a time, bounded by `DecodeOptions::max_message_len`
  (`DEFAULT_MAX_MESSAGE_LEN`, 16 MiB), with stream offsets in errors.
- `serde` feature: `to_vec`, `to_writer`, `from_slice` (borrowing `&str` /
  `&[u8]`), `from_reader`, `to_value`, `from_value`, `Serializer`,
  `Deserializer`; `StructRepr` (map or array) and `VariantRepr` (name or
  index) with `EncodeOptions::COMPACT`; `Serialize` / `Deserialize` for
  `Value`, `Extension`, `Timestamp`, `Integer`.
- `DecodeOptions::max_recursion` (`DEFAULT_MAX_RECURSION`, 128) bounds the
  serde deserializer's recursion; `Value` through serde is decoded
  iteratively within `max_depth`.
- Extension types: `ExtensionType` trait (implemented by `Timestamp`),
  `Extension::to_typed` / `from_typed`, the `Ext<T>` serde wrapper and the
  `ext` field helper.
- `tokio` and `futures-io` features: async `decode_from_reader`,
  `encode_to_writer`, `ValueReader`, `from_reader`, `to_writer`.
- `tokio-util` feature: `codec::ValueCodec` and `codec::SerdeCodec<T>`
  with a resumable framer (linear in the input however it is split).
- `serde_json` feature: `to_serde_json`, `to_serde_json_with`,
  `from_serde_json`, `TryFrom<&Value> for serde_json::Value`,
  `From<&serde_json::Value> for Value`, with the JSON options and the
  key-text budget.
- `utilify-js-json` feature (optional): `to_json`, `to_json_with`,
  `from_json`, `json_to_msgpack`, `msgpack_to_json`,
  `msgpack_to_json_with`, `Error`; `ToJsonOptions::max_key_text`
  (`DEFAULT_MAX_KEY_TEXT`) budgets stringified map keys.
- `Timestamp`: `Display` (ISO 8601), `SystemTime` conversions.
- Differential fixtures from @msgpack/msgpack 3.1.3 and the
  msgpack-test-suite through both the core decoder and serde.

- `EncodeOptions::allow_invalid_utf8`, `EncodeOptions::timestamps` and
  `EncodeOptions::max_message_len`; `EncodeErrorKind::InvalidUtf8`,
  `InvalidTimestamp`, `MessageTooLong`; `SERDE_JSON_MAX_DEPTH` and
  `ConvertErrorKind::DepthLimitExceeded`.

### Changed

- Errors are structs with `kind()` accessors (`DecodeErrorKind`,
  `EncodeErrorKind`) instead of enums with offset fields; `ConvertError`
  exposes `kind()` and `path()`.
- JSON conversion is optional: the utilify-js-json functions need the
  `utilify-js-json` feature.
- The encoder refuses invalid UTF-8 and invalid type -1 payloads unless
  the matching option allows them, and checks values before writing;
  `encode_into` leaves the buffer unchanged on error.
- Stream readers check `max_message_len` against header ends and the
  minimum size of pending objects before reading on.
- Serde sequence and map accesses give no size hint; non-negative signed
  integers reach visitors as `u64` (so variant indexes work in any
  Integer format).
- Async readers and writers yield after a bounded number of operations
  per poll; `Value` writers stream through an 8 KiB buffer.
- `to_serde_json` refuses nesting beyond `SERDE_JSON_MAX_DEPTH`, counting
  generated containers and hook results; owned and rejected serde_json
  trees are dismantled iteratively.
- Serde staging buffers (unknown-length containers) share one budget,
  `EncodeOptions::max_message_len`; reserved-newtype payloads are written
  without copying.
- Async: one work budget per future charging every inner call before it is
  issued (so a yield never separates an I/O result from its record);
  progress kept in `ValueReader` and the new `ValueWriter` (cancel-safe);
  readers decode complete messages in bounded steps across polls, writers
  validate long strings in pieces; free functions documented as not
  cancel-safe.
- `ValueWriter::write` (serde) keeps an interrupted encoding and checks a
  retry byte for byte (`EncodeErrorKind::ResumeMismatch`);
  `ValueWriter::write_value` requires a byte-identical value on retry and
  uses a prefix hash only as a diagnostic.
- Async `ValueReader::read_message` (frame only); `read_value` builds map
  pairs as they decode and moves past objects that fail to decode, as the
  sync reader does; `read` / `from_reader` document that serde
  deserialization runs in one step bounded by `max_message_len`.
- `Ext<T>` payloads are a `u8` sequence of known length in other formats
  (chunk-independent, the same as a raw `Extension`); timestamp payloads
  are validated in a fixed buffer before being written; non-repeatable
  `write_payload` / `Display` are detected by a 64-bit hash.
- Codecs: frames default to 64 KiB (`codec::DEFAULT_MAX_FRAME_LEN`);
  encoders check frames against their decoder before writing (`dst`
  unchanged on failure); new frame-only `codec::MessageCodec`.
- Reserved serde payloads are staged (within `max_message_len`) and
  written only once complete; nested newtype wrappers are refused.
- Async resume comparisons run in budgeted pieces; docs say that a
  caller's `Serialize` work is not bounded by writers and codecs.
- Async readers validate a framed message in a budgeted pass before
  building it (reservations then come from validated input); abandoned
  decoders move to the cleanup queue in O(1).
- `deserialize_any` gives every extension, timestamps included, as
  `(type, data)` (untagged enums work for `Extension`, `Ext<T>`,
  `Timestamp`); reserved serde protocols check exact shapes and write
  nothing on a bad one.
- Async readers keep abandoned partial trees (decode errors, switching to
  `read_message`) in a queue dismantled in budgeted steps at the start of
  the next call; unwinding deep nesting is charged in readers and writers.
- `Timestamp` deserializes the typed pair `(i64, u32)` (works with bincode);
  reserved serde names are `$utilify_msgpack::…`; the typed-extension
  limit check charges the real header length.
- `ExtensionType::write_payload` writes to a `Payload` sink and returns a
  `Result`; `Extension::from_typed` returns a `Result`. The serializer
  measures and streams `Ext<T>` payloads and `collect_str` text instead of
  building them in memory.
