# utilify-msgpack: design

## Scope

The [MessagePack specification] (msgpack/msgpack `spec.md`, last modified
2017-08-09, the current version). Every section is covered:

| Spec section | Where |
|---|---|
| Type system (Nil, Boolean, Integer, Float, String, Binary, Array, Map, Extension) | `Value`, `Integer`, `Str`, `Array`, `Map`, `Extension` |
| Limitation (2^32-1 lengths, -(2^63)..2^64-1 integers) | `EncodeErrorKind::TooLong`, `Integer` |
| Extension types (application 0..=127, reserved -128..=-1) | `Extension`, `ExtensionType`, `Ext<T>`, `ext` serde helper |
| Formats: nil, bool, int, float, str, bin, array, map, ext | the decoder, encoder, serde `Serializer` / `Deserializer` |
| Timestamp extension type (-1): 32/64/96, nanosecond limit | `Timestamp` (`ExtensionType` with id -1) |
| Serialization: type to format, smallest format | `encode`, `Serializer`, `FloatFormat` |
| Deserialization: format to type | `decode`, `Deserializer` |
| Profile (application subsets) | JSON conversion (optional features) |

Choices the spec leaves to implementations stay as they are today and are
documented in the README (invalid UTF-8 in str: error unless
`allow_invalid_utf8`; ext -1 with a bad length: error unless
`timestamps(false)`; float 32 when exact; map keys of any type, duplicates
kept; depth limit).

Out of scope:

- A borrowed `ValueRef<'a>` tree. Zero-copy decoding is provided by the serde
  `Deserializer` (`&'de str`, `&'de [u8]`, `Cow`); a second value type would
  duplicate the stack-safe drop/clone/eq/debug machinery for little gain.
- A token API over `std::io::Read` or async readers. `TokenReader` works on
  a slice (payloads borrow from it); stream framing is done by the message
  readers below, whose `read_message` / `MessageCodec` output a
  `TokenReader` can then walk.
- Header-only token writes with the payload streamed afterwards. A
  `TokenWriter` token carries its whole payload so the UTF-8 and timestamp
  checks run before any byte is written.

## Public API

The wire-level token API exists for adapters that must see or choose the
format of each object (fixext vs ext 8/16/32, integer and length widths),
which `Value` deliberately normalises away. It shares the value
decoder's options, checks, error kinds and offsets, so it accepts exactly
the same input, and the writer refuses anything its decoder would reject.

```text
Value, Integer, IntegerOutOfRange, Str, Array, Map, Extension, Timestamp, MAX_NANOSECONDS
decode(&[u8]) -> Result<Value, DecodeError>
DecodeOptions { STRICT, new, max_depth, max_recursion, allow_invalid_utf8, timestamps,
                max_message_len, depth_limit, recursion_limit, message_len_limit,
                decode, decode_prefix, decode_from_reader* }
encode(&Value) -> Result<Vec<u8>, EncodeError>
encode_into(&mut Vec<u8>, &Value), encode_to_writer(W: Output, &Value)
EncodeOptions { SMALLEST, COMPACT, new, float_format, struct_repr, variant_repr,
                encode, encode_into, encode_to_writer }
FloatFormat, StructRepr {Map, Array}, VariantRepr {Name, Index}
Output (sealed byte sink: every io::Write with std, Vec<u8> without)
DecodeError { kind(), offset(), io_error()* }, DecodeErrorKind
EncodeError { kind(), io_error()* }, EncodeErrorKind
DEFAULT_MAX_DEPTH (1024), DEFAULT_MAX_RECURSION (128), DEFAULT_MAX_MESSAGE_LEN (16 MiB)
ExtensionType (trait), ExtensionError, Extension::{to_typed, from_typed}
Format (every spec format; from_marker, name), Token<'a> (smallest_format)
TokenReader<'a> { new, with_options, next_token, position, remaining, depth } (Iterator)
TokenWriter<W: Output> { new, with_options, max_depth, write, write_as, depth,
                         get_ref, get_mut, into_inner, finish }

std:        decode_from_reader(R) , ValueReader<R> (Iterator of messages)
serde:      to_vec, to_vec_with, to_writer*, to_writer_with*, from_slice, from_slice_with,
            from_reader*, from_reader_with*, to_value, from_value,
            Serializer<W>, Deserializer<'de>, Ext<T>, mod ext (#[serde(with)]),
            Serialize/Deserialize for Value, Extension, Timestamp, Integer
tokio:      utilify_msgpack::tokio::{decode_from_reader[_with], encode_to_writer[_with],
            ValueReader, from_reader[_with]+, to_writer[_with]+}   (+ with serde)
futures-io: utilify_msgpack::futures_io::{same names}
tokio-util: codec::{ValueCodec, SerdeCodec<T>+}
serde_json: to_serde_json, to_serde_json_with, from_serde_json,
            TryFrom<&Value> for serde_json::Value, From<&serde_json::Value> for Value
utilify-js-json: to_json, to_json_with, from_json, json_to_msgpack, msgpack_to_json,
            msgpack_to_json_with, Error, js_json (re-export)
JSON options (either JSON feature): ToJsonOptions, FromJsonOptions, IntegerRepr,
            NonFiniteRepr, BinaryRepr, ExtensionRepr, TimestampRepr, MapKeyRepr,
            DuplicateKeys, KeyOrder, ConvertError { kind(), path() }, ConvertErrorKind,
            DEFAULT_MAX_KEY_TEXT
```
(`*` needs `std`.)

### Serde data model mapping

| serde | MessagePack |
|---|---|
| bool, integers (i128/u128 within range), f32 (float 32), f64 (smallest float) | bool, int (smallest), float |
| char, str | str |
| bytes | bin |
| none, unit, unit struct | nil |
| some(v), newtype struct | v |
| seq, tuple, tuple struct | array (unknown length: buffered, then the smallest header) |
| map | map (unknown length: buffered) |
| struct | map of field name → value (`StructRepr::Map`, default) or array of values (`StructRepr::Array`) |
| enum unit variant | variant name str (`VariantRepr::Name`, default) or index uint (`VariantRepr::Index`) |
| enum newtype / tuple / struct variant | 1-pair map `{variant: value}` / `{variant: [..]}` / `{variant: struct}` |
| `Extension`, `Ext<T>` | ext (other formats see the tuple `(type, bytes)`) |
| `Timestamp` | timestamp ext -1 (other formats see `(seconds, nanoseconds)`) |

The deserializer accepts both struct forms, variant names and indexes, and a
bare str / uint for unit variants, whatever the options. Extensions reach
`deserialize_any` visitors as a newtype struct wrapping `(type: i8, data:
&[u8])`. Reserved newtype names (`"\0utilify_msgpack::..."`) carry
ext/timestamp/raw-str/`Value` through serde; they are internal.

`Value` deserializes from this crate's `Deserializer` with the iterative core
decoder (same options, structured errors, no recursion; the object is
decoded once for validation and its bytes handed to the `Value` visitor,
which decodes them again); from other deserializers with a depth-limited
visitor. `Value` serializes recursively with a guard of
`DEFAULT_MAX_RECURSION` levels; `encode` is the iterative path for values of
any depth.

Serde recursion is measured, not assumed: on a 512 KiB stack, unoptimised
builds fit about 128 to 255 levels of serde visitors (2 to 4 KiB per level);
release builds fit over 1024. So the serde `Deserializer` has its own limit,
`max_recursion` (default 128, the same as serde_json), separate from the
iterative decoders' `max_depth` (1024).

## Feature flags

| Feature | Default | Meaning |
|---|---|---|
| `std` | yes | `std::io` (`decode_from_reader`, `ValueReader`, `Output` for every `io::Write`), `std::error::Error` via `core::error::Error`; implies `alloc` |
| `alloc` | via std | `no_std` + `alloc` build of the whole core (Value, decoder, encoder, serde without readers/writers). Without `alloc` only `Timestamp` remains. |
| `serde` | no | the serde data format and Serialize/Deserialize impls |
| `serde_json` | no | Value ⇄ `serde_json::Value` (JSON options, key-text budget) |
| `utilify-js-json` | no | Value ⇄ `utilify_js_json::Value` (ECMAScript JSON) and the JSON-text one-calls |
| `tokio` | no | async readers/writers over `tokio::io` |
| `futures-io` | no | the same over `futures_io` |
| `tokio-util` | no | `tokio_util::codec` for MessagePack streams |

Omitted: `bytes` — the codec already works on `BytesMut`, and `Output`
covers `BufMut::writer()`; decoding into `Value` copies into owned buffers
either way, so a `Buf` API would remove no copies.

Dependencies: only workspace entries (`serde`, `serde_json`, `tokio`,
`tokio-util`, `futures-io`, `bytes` as tokio-util's buffer type) and the
workspace crate `utilify-js-json`. Dev: `proptest`, `tokio` (rt, macros),
`tokio-test`, `serde` (derive), `serde_bytes`, `serde_json`, `futures-util`
(for the `FramedRead` test), `utilify-js-json` (fixture parsing).

## Resource limits

| Limit | Default | Applies to |
|---|---|---|
| `max_depth` | 1024 | the iterative decoders: `decode`, readers, async, codec, and `Value` / ignored content through serde |
| `max_recursion` | 128 | serde `Deserializer` recursion (each array, map and enum level); `Value` serde guards |
| `max_message_len` | 16 MiB | every stream entry point (`decode_from_reader`, `ValueReader`, `from_reader`, async, codec); the framer checks header ends, payloads and one byte per pending object against it *before* reading on |
| `EncodeOptions::max_message_len` | 16 MiB | async serde writers (serde serializes synchronously, so they buffer the value); `Value` async writers stream through 8 KiB |
| `SERDE_JSON_MAX_DEPTH` | 128 | `to_serde_json` output depth: `serde_json::Value` drops and prints recursively, so every tree built (results, stringified keys, partial results dropped on error) stays within it |
| async per-poll budget | 64 units | one budget per future, charged for every inner read, write and flush call (short ones and `Interrupted` included) and every bounded piece of encoding or validation; spent → wake and `Pending` |
| declared lengths | — | never trusted for allocation: arrays/maps grow with decoded items; str/bin/ext are borrowed or copied only once present; stream readers grow buffers in ≤ 64 KiB steps as bytes arrive |
| `max_key_text` | 16 Mi units | both JSON conversions (UTF-16 units for utilify-js-json, UTF-8 bytes for serde_json), measured before building |

Stream readers read exactly the bytes of one message (a resumable framer
works out how many more bytes are certainly needed), so no input past a
message is consumed and nothing is buffered across calls; the codec keeps
the framer state between `decode` calls, so total work stays linear in the
input however it is split. Decoding stays iterative; serde recursion is
bounded by `max_depth`, and `ignored_any` skips iteratively.

## Async cancellation

Progress lives in the adapters. `tokio::ValueReader` / `futures_io::ValueReader`
keep the bytes of the object being read; `ValueWriter` keeps how many
bytes of the object being written the inner writer accepted plus their
FNV-1a hash; `write` (serde, which builds the encoding in memory anyway)
also keeps the whole encoding. A retry re-encodes the object and writes
only the rest: `write` compares the retry's encoding with the kept bytes
exactly (`EncodeErrorKind::ResumeMismatch` on any difference);
`write_value` streams, so the caller must pass a value with a
byte-identical encoding, and the prefix hash is only a diagnostic.
Budget charges happen before each inner call, so no yield separates an
I/O result from its record. Readers decode a complete message with a
stepped decoder (1,024 objects or 64 KiB of payload per unit) whose state
lives in the reader; writers validate long strings in 64 KiB pieces. The free functions
(`decode_from_reader`, `encode_to_writer`, `from_reader`, `to_writer`) hold
no adapter and are documented as not cancel-safe.

## Async cleanup and unwinding

The stepped decoder works on a fully framed message in two budgeted
passes: a validation pass (UTF-8 in pieces, timestamps, depth, trailing
bytes; it builds nothing) and then building, which reserves containers at
their declared, now validated, size and cannot fail. Both charge every
completed container (deep nesting unwinds across steps). Decode errors are
therefore found before anything is built. A partial tree abandoned while
building (switching a cancelled `read_value` to `read_message` or `read`)
moves to the reader's cleanup queue in O(1) and is dismantled, one frame or
1,024 nodes per budget unit, at the start of the next call.
Writers charge unwound frames in validation and encoding (about 1,024
values or frames per unit).

## Private serde protocols

Reserved newtype names start with `$utilify_msgpack::` (Extension,
Timestamp, RawStr, Payload, Value). Metadata travels as data: `(i8,
bytes)` for extensions, `(i64, u32)` for timestamps, bytes for raw
strings, a known-length `u8` sequence for `ExtensionType` payloads. The
serializer checks the exact shape (a 2-tuple, nothing nested; bare bytes;
one sequence of `u8`; no other newtype wrappers) and stages every payload
(within the staging budget, `max_message_len`) until it is complete, so
nothing is written for a payload that fails: a declared length other than 2, a tuple struct or
sequence, nested values or a malformed payload is an error with the output
unchanged. A `Serialize` impl that declares 2 elements and then sends a
third (breaking serde's contract) is caught only after the extension has
been written.

`deserialize_any` presents every extension, timestamps included, as a
newtype around `(type: i8, data: bytes)`, which serde's buffering
(untagged enums) keeps. `Timestamp` reads that form or the pair `(i64,
u32)`, telling them apart by the first element's integer type (`i8` for
an extension type) with typed requests, so bincode works too. Requested
by name, this crate's deserializer gives `Timestamp` the pair directly.

## Codecs

`tokio_util` codecs are synchronous, so each call handles one whole frame;
frames default to 64 KiB (`DEFAULT_MAX_FRAME_LEN`; measured at about 1 ms
worst case per call in release). `ValueCodec` and `SerdeCodec` encoders
check a frame against their decoder's settings (length, depth, UTF-8,
timestamps; `SerdeCodec` by serializing into a bounded buffer and running
the decoder's validation pass) before writing, leaving `dst` unchanged on
failure. `MessageCodec` is the frame-only codec: raw message bytes out,
and only exactly one valid message accepted in.

## Async exception: serde deserialization

Serde visitors cannot be suspended, so `ValueReader::read::<T>` and
`from_reader` frame cooperatively and then deserialize the whole object in
one step, bounded by `DecodeOptions::max_message_len` (16 MiB by default),
as LIBRARY_STANDARD §3 allows. `ValueReader::read_message` (raw bytes) and
`read_value` (`Value`, decoded in steps, containers finished without a
pass over their items) are the cooperative alternatives.

## Extension payloads

`ExtensionType::write_payload` writes into a `Payload` sink. `Ext<T>` /
`ext` call it twice: once to measure and hash the payload (nothing
stored), then to emit it as a `u8` sequence of known length, checking
length and hash (a non-repeatable producer is detected with high
probability; repeatability stays the contract). This crate's serializer
checks the declared length against its limits (12 bytes for a timestamp,
the staging budget `max_message_len` otherwise), stages the bytes, and
writes the extension only once the payload is complete and checked. Raw
extension data and raw strings are checked on the borrowed bytes (UTF-8,
timestamp payloads, length) before they are staged. Other formats see the same
`(type_id, data)` as a raw `Extension`, independent of how the producer
splits its writes. `collect_str` measures and hashes `Display` the same way.

## Encoder contract

The encoder never writes what its decoder would reject under the matching
options: invalid UTF-8 needs `EncodeOptions::allow_invalid_utf8`, type -1
payloads that are not timestamps need `EncodeOptions::timestamps(false)`.
Values are checked before the first byte is written (`encode_into` leaves
the caller's buffer unchanged on error). The serde serializer checks the
same things as it goes. Serde `size_hint` is always `None`, and
non-negative signed integers reach visitors as `u64`.

## Errors

`DecodeError` and `EncodeError`: `#[non_exhaustive]` structs with `kind()`
(`#[non_exhaustive]`, `Copy` enums) and, for decoding, `offset()` (absolute
in the stream for readers and codecs). Custom serde messages are kept;
I/O errors are wrapped (`Arc<io::Error>` so errors stay `Clone`), exposed as
`source()`, and both convert into `io::Error`. `ConvertError` gets `kind()`
and `path()` accessors. `Error` (utilify-js-json one-calls) stays.

## Migration

- `DecodeError::ReservedMarker { offset }` etc. → `DecodeError` with
  `kind() == DecodeErrorKind::ReservedMarker` and `offset() == Some(..)`.
- `EncodeError::TooLong { kind, length }` → `EncodeErrorKind::TooLong { what, length }`.
- `ConvertError.kind` / `.path` fields → `kind()` / `path()`.
- JSON conversion with utilify-js-json moves behind the `utilify-js-json` feature
  (same function names); `serde_json` conversion is new.
- `Error` exists only with `utilify-js-json`.

## Test plan

- Spec vectors for every format and error (`tests/spec.rs`, existing).
- msgpack-test-suite through `decode` and through serde `from_slice::<Value>`.
- Differential fixtures from `@msgpack/msgpack` 3.1.3 (msgpack org's JS
  implementation), generated by `tools/reference/msgpack/` with a seed.
- Serde: round trips for primitives, structs (map and array), enums (all
  variant kinds, names and indexes), options, bytes, borrowed str/bin,
  `Ext<T>`, `Timestamp`, `Value` (proptest), unknown-length seqs/maps,
  error kinds and offsets, `serde_json` interop.
- Streams: `ValueReader` over one-byte reads, exact consumption, limits,
  absolute offsets; tokio and futures-io mirrors; codec with every split
  point, `decode_eof`, `max_message_len`.
- Deep nesting on 512 KiB stacks for decode, serde Value, serde user types,
  `ignored_any`, readers, codec and both JSON conversions.
- Feature matrix: `--no-default-features`, `alloc`, each feature alone,
  `--all-features`; MSRV 1.85 for the library.
- Fuzz: `decode`, `round_trip`, `json` (utilify-js-json), `serde_json`,
  `serde` (from_slice into Value and derived types, round trip), `stream`
  (ValueReader and codec with arbitrary splits vs `decode_prefix`).

[MessagePack specification]: https://github.com/msgpack/msgpack/blob/master/spec.md
