# utilify-amf design

## Scope

Specifications implemented:

- Adobe Systems, *Action Message Format -- AMF 0* (2006): §1.3 basic rules,
  §2.1–§2.18 every type marker (number, boolean, string, object, movieclip
  and recordset (reserved: rejected), null, undefined, reference, ECMA array,
  object end, strict array, date, long string, unsupported, XML document,
  typed object), §3.1 the AVM+ switch to AMF 3, and §4 AMF packets (version,
  headers with `must-understand`, messages with target and response URIs).
- Adobe Systems, *AMF 3 Specification* (January 2013): §1.3.1 U29, §1.3.2
  `UTF-8-vr` strings, §2.2 the three reference tables (strings, traits,
  objects), §3.1–§3.16 every type marker including externalizable objects
  (§3.12), `ByteArray`, the four `Vector` kinds (§3.15) and `Dictionary`
  (§3.16), and §4.1 (AMF 3 inside AMF 0 messages: one set of AMF 3 tables
  per AMF 0 value).
- RFC 3629 for UTF-8.

Out of scope, with reasons:

- RTMP chunking, NetConnection command semantics and Flex message classes
  (`DSK`, `DSA`, `DSC` "small messages"): they are protocols built on AMF,
  not part of either specification. The externalizable registry (below) is
  the extension point an RTMP or Flex crate would use for Flex messages.
- The *content* of an externalizable body (§3.12 leaves it to the class).
  The crate reads bodies through registered handlers; unregistered classes
  are an error, as there is no way to find where their body ends.

## Public API

```text
utilify_amf
├── Error, ErrorKind, TableKind, Result          errors (§4 of the standard)
├── DecodeOptions, EncodeOptions                 options, presets STRICT / FLEX / DEFAULT
├── Externalizable, ExternalizableRegistry,      extension point for AMF 3 §3.12
│   PartKind, SingleValue, FLEX_EXTERNALIZABLE_CLASSES
├── Date                                         AMF 0 / AMF 3 date (also the serde date type)
├── Format                                       Amf0 | Amf3
├── amf0
│   ├── Value, Object, EcmaArray, StrictArray    value model (AMF 0 §2)
│   ├── decode, decode_with, decode_prefix       slices
│   ├── encode, encode_with, encode_into         Vec / caller's buffer
│   ├── read_value, write_value                  std::io streaming (feature std)
│   ├── to_vec, to_vec_with, to_writer, to_writer_with,          (feature serde;
│   │                                                        writer APIs and Serializer need std)
│   │   from_slice, from_slice_with, from_reader, from_reader_with,
│   │   to_value, from_value, Serializer, Deserializer
│   ├── tokio::{Reader, Writer}        (feature tokio): read_value, deserialize / write_value, serialize, flush
│   ├── futures_io::{Reader, Writer}   (feature futures-io): the same
│   ├── Codec                                    tokio_util::codec (feature tokio-util)
│   └── MessageCodec                             raw frames (feature tokio-util)
├── amf3                                         the same, for AMF 3 (§3), plus
│   ├── Value, Array, Object, Traits, ExternalPart, Vector, ObjectVector, Dictionary
│   └── Externalized<T>                          serde wrapper for an externalizable object
├── wire                                         wire-level reader (inspection)
│   ├── Reader                                   Iterator<Item = Result<Event>> over a slice
│   ├── Event, EventKind, Amf0Event, Amf3Event   one token: offset, end, depth, marker, kind
│   └── Text, Amf3String, StringValue, Traits, TraitsRef, VectorKind
├── packet                                       AMF 0 §4
│   └── Packet, Header, Message, decode, decode_with, encode, encode_with
└── json                                         (features serde_json / utilify-js-json)
    ├── ToJsonOptions, DEFAULT_MAX_VALUES, DEFAULT_MAX_STRING_BYTES
    ├── amf0_to_serde_json[_with], amf3_to_serde_json[_with],
    │   amf0_from_serde_json, amf3_from_serde_json                    (serde_json)
    └── amf0_to_json[_with], amf3_to_json[_with], amf0_from_json,
        amf3_from_json                                                 (utilify-js-json)
```

With `serde_json`, `TryFrom<&amf0::Value>` / `TryFrom<&amf3::Value>` for
`serde_json::Value` (default budgets) and `From<&serde_json::Value>` for both
value types. With `utilify-js-json`, the old root items `JsonOptions`,
`decode_to_json` and `encode_from_json` stay (unchanged behaviour).

### Value model

Unchanged in spirit: `amf0::Value` / `amf3::Value` keep object references as
`Reference(index)` (they can form cycles), AMF 3 strings and traits are
`Arc<str>` / `Arc<Traits>` shared with their table entry. Drop, clone and
equality stay iterative; equality keeps the union-find memo over shared
strings and traits; the encoder keeps address-then-content interning.

Change: an externalizable object's body is `Option<Vec<ExternalPart>>`,
where `ExternalPart` is `Bytes(Vec<u8>)` or `Value(Value)`: any body read
through `IDataInput` is a sequence of raw bytes and AMF 3 values that share
the message's reference tables, so this represents every class losslessly
and the encoder needs no handler to write it back.

New conveniences: `From` conversions (`bool`, numbers, strings, byte
vectors, value vectors), accessors (`as_str`, `as_f64`, `as_bool`,
`is_null`, …).

### Decoding core (sans-IO)

Both decoders become resumable state machines that consume input one
*token* at a time (a marker with its fixed fields and payload, a member
name, an externalizable part). A token either completes and commits its
effects (table entries, frames) or reports how many more bytes it needs and
rolls back (table lengths are snapshotted per token). The same machine
drives:

- slices (`decode*`): all input at once, missing bytes are `UnexpectedEof`;
- `std::io::Read` (`read_value`): reads exactly the bytes the current token
  still needs, so it never reads past the value (wrap slow sources in a
  `BufReader`); payload reads grow the buffer as bytes arrive, never from
  the declared length;
- `tokio` / `futures-io` (`read_value`): the same loop with `.await`;
- `tokio_util::codec::Decoder`: tokens are consumed from the `BytesMut` as
  they complete and the machine keeps the partial value, so a value
  arriving in many chunks is parsed in linear time. One frame per call at
  most: the decoder never looks past `max_frame_len` (64 KiB by default)
  bytes of a frame, and the encoder encodes, then frames the result with
  the decode options before writing it. `MessageCodec` returns or writes
  raw frames with the same checks.

### Encoding

The encoders write through a private `Out` trait implemented for `Vec<u8>`
and for `std::io::Write` (writes go straight to the writer). Both value
encoders are resumable task machines: each task writes a bounded amount
(long payloads and numeric vectors in 8 KiB pieces), so async
`write_value` fills an 8 KiB buffer, writes it, and continues; container
children are scheduled one at a time from slices, so the encoder's memory
depends on nesting, not width. Async I/O lives in `Reader` / `Writer`
adapters that hold all progress (cancellation: `Reader` is cancel-safe;
`Writer` validates a value before writing it, records the length and an
FNV-1a checksum of what the inner writer accepted, and on a retry with the
same value re-encodes, verifies and skips that prefix, so I/O errors and
dropped futures are resumable like `BufWriter`; a different value or
`flush` fails with `ErrorKind::PartialWrite` while a value is incomplete).
Validation and vector decoding run in budgeted pieces, lossy UTF-8 is
converted as long payloads arrive, and a reader frees what a message
leaves behind (the value for `read_message`, the reference tables, a
failed value's partial tree) a bounded number of nodes per budget charge,
holding the result until then. One budget per async
call is charged for every inner read, write or flush, short or
`Interrupted`; after 64 the call wakes its task and returns `Pending`.
serde serialisation cannot pause, so `Writer::serialize` serialises into
memory within `EncodeOptions::max_buffered_bytes` (64 MiB), which is one
budget shared with every temporary buffer of the serialisation
(unknown-length sequences and maps, unprobed structs). `encode_into`
leaves the caller's buffer as it was on error; codec encoders roll the
`BytesMut` back.

### serde data format

Mapping (both directions, Rust ↔ AMF 0 / AMF 3):

| serde | AMF 0 | AMF 3 |
|---|---|---|
| bool | boolean | false / true |
| integers | number (error if not exactly a double) | integer in −2^28..2^28, else double (error if not exact) |
| f32, f64 | number | double |
| char, str | string, long string past 65535 bytes | string (string table) |
| bytes | strict array of numbers | ByteArray |
| none, unit, unit struct | null | null |
| some(x), newtype struct | x | x |
| seq, tuple, tuple struct | strict array | dense array |
| map (string or integer keys) | ECMA array | anonymous dynamic object |
| struct | anonymous object (typed with `struct_class_names`) | object with **sealed traits** (class name with `struct_class_names`) |
| unit variant | string | string |
| newtype / tuple / struct variant | `{variant: value}` object | `{variant: value}` dynamic object |
| `Date` | date (§2.13) | date (§3.10) |
| `amf3::Externalized<T>` | AVM+ externalizable object | externalizable object (§3.12) |

Deserialisation accepts every marker: undefined/null/unsupported → unit /
none; numbers to any integer type when integral and in range; dates as
`f64` milliseconds (or `Date`); XML as strings; ECMA arrays, objects,
dictionaries and arrays with an associative part as maps; vectors and
strict arrays as sequences; byte arrays as bytes; AVM+ values switch
transparently; an externalizable object whose handler is
`SingleValue` is its body, other bodies are a sequence of parts.

References are transparent:

- `from_slice` deserialises in place, borrowing strings and byte arrays
  (`&'de str`, `&'de [u8]`) — also through AMF 3 string references. An
  object reference re-reads the referenced value from its recorded offset
  with table registration suspended (the tables are already complete for
  it); a reference to a value still being read is `CyclicReference`.
- `from_reader` reads exactly one value with the streaming machine,
  keeping its bytes, and deserialises them (`DeserializeOwned`).

Sealed traits for structs without buffering: before a value is serialised,
a *probe* serialiser runs its `Serialize` once and records only the names
passed to `serialize_struct` / `serialize_field` (it never visits field
values, so it costs O(fields)). The real pass then writes the traits (or a
traits reference, keyed by the `'static` name addresses) and streams the
values. A `Serialize` impl that produces different fields on the two
calls is an error, never corrupt output. When a struct is reached without
a probe (the outermost value given directly to the public `Serializer`),
its fields are buffered and the table entries they create are journalled
and registered after the traits, so the output is still exact. Sequences and maps of unknown
length are buffered (only their count prefix is delayed; table order is
preserved).

### Reserved serde names

`$utilify_amf::Date` (payload: `f64` milliseconds) and
`$utilify_amf::Externalized` (payload: struct `{class_name, body}`) are
`newtype_struct` names this crate's serialisers and deserialisers treat
specially; the payload's shape is checked before anything is written, and
other formats see the payload as is. The value types' `Serialize` cannot
see a serialiser's options (serde has no channel for that), so it uses the
default limits, or those given to `Value::serialize_with`.

### Extension point: externalizable classes

```rust
pub trait Externalizable: Send + Sync {
    /// What comes next in the body, given the parts read so far.
    fn next_part(&self, class_name: &str, parts: &Parts<'_>) -> Result<PartKind>;
    /// Whether the body is always exactly one AMF 3 value (serde shows it as that value).
    fn single_value(&self) -> bool { false }
}
pub enum PartKind { Bytes(usize), Value, End }
pub enum Part<'a> { Bytes(&'a [u8]), Value(Option<&'a amf3::Value>) }
```

`Parts` gives the bytes of earlier byte parts and, when decoding to the
value model, the earlier values (serde streams values into the target
type, so it shows `Value(None)`).

The handler is asked step by step, so decoding stays iterative and
resumable. `ExternalizableRegistry` maps class names to handlers; it can be
built at runtime (`insert`) or in a `const` (`from_static`); the `FLEX`
registry maps the Flex `ArrayCollection`, `ArrayList` and `ObjectProxy` to
`SingleValue`. A shared class-name string is looked up once per decode.

### Wire-level reader

`wire::Reader` is a separate, slice-only pull parser for tools that show
AMF as encoded rather than as values (the value decoders resolve strings
and traits and keep no positions). It emits one event per token (value,
container start, member name, key-list terminator, vector element,
externalizable byte part, container end) with its byte range, depth and
marker; AMF 3 events carry raw U29 headers, inline-or-reference with the
index unresolved, and the table index of inline entries. Traits are
`Arc<wire::Traits>` shared between the defining object and every traits
reference to it, so an object sent by traits reference costs O(1).

It keeps the reference tables only as far as checking needs (markers of
object-table entries, string slices, traits), so it validates exactly like
the value decoders: a differential property test rebuilds values from the
events and compares them, lengths and errors (kind and offset) with
`decode_prefix`. The one expected difference: the decoders validate long
payloads as they arrive, so a truncated payload with bad UTF-8 is
`InvalidUtf8` there and `UnexpectedEof` in the reader. It has none of the
value limits (`max_value_nodes`, `max_value_bytes`): it builds nothing,
holds memory linear in the input, and emits at most two events per input
byte; `max_depth` applies as in the decoders. Externalizable bodies are
read through registered handlers (they see `Part::Value(None)`, as with
serde); otherwise the reader returns a typed `OpaqueExternalizable` event
and stops, since the body's length is unknown (§3.12).

### Errors

`Error` (boxed, `Clone`, `PartialEq`, `Send + Sync + 'static`) with
`kind() -> &ErrorKind` (`#[non_exhaustive]`), `offset() -> Option<u64>`
(absolute byte offset for decoding errors), `source()` for wrapped I/O
errors (`ErrorKind::Io(std::io::ErrorKind)` plus the error, shared through
an `Arc`), `serde::ser::Error` / `serde::de::Error` (`ErrorKind::Message`),
`From<std::io::Error>`, `From<Error> for std::io::Error`, `Result<T, E =
Error>`. Hand-written; `core::error::Error` without `std`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `std::io` streaming, `std::error::Error`, hash maps; implies `alloc` |
| `alloc` | (via std) | `no_std` + `alloc` value model, decoders, encoders, packets; tables use `BTreeMap` (O(log n) per lookup) |
| `serde` | no | serde data format (`to_vec`, `to_writer`, `from_slice`, `from_reader`, `Serializer`, `Deserializer`), `Serialize`/`Deserialize` for the value types, `Date`, `Externalized` |
| `serde_json` | no | `json` conversions to and from `serde_json::Value` |
| `utilify-js-json` | no | `json` conversions to and from `utilify_js_json::Value`, `JsonOptions`, `decode_to_json`, `encode_from_json` |
| `tokio` | no | `amf0::tokio`, `amf3::tokio` |
| `futures-io` | no | `amf0::futures_io`, `amf3::futures_io` |
| `tokio-util` | no | `amf0::Codec`, `amf3::Codec`, `amf0::MessageCodec`, `amf3::MessageCodec` |

Omitted: `bytes`. `BytesMut` is reachable without copies through
`BufMut::writer()` with `write_value` / `to_writer` (they write straight to
the writer) and `Bytes` derefs to `&[u8]` for the slice decoders; a `Buf`
API would add surface without removing a copy.

Without `alloc` the crate only has `Format` and the marker constants (the
value model needs allocation). Dependencies: only the workspace entries
(`serde`, `serde_json`, `tokio` with `io-util`, `tokio-util` with `codec`,
`futures-io`, `bytes` for the codec's `BytesMut`), all optional, plus
`utilify-js-json` (optional). Dev: `proptest`, `tokio` (`rt`, `macros`),
`tokio-test`, `serde` (`derive`), `serde_bytes`.

## Resource limits on every entry point

| Limit | Default | Applies to |
|---|---|---|
| `DecodeOptions::max_depth` | 1024 | every Value decoder (slice, `Read`, async, codec, packets); iterative |
| `DecodeOptions::serde_max_depth` | 64 | serde deserialisers (recursive through user types); measured on 512 KiB in debug builds: the deepest-using path (objects into `amf3::Value`) overflows at 107 levels, every other path later |
| `EncodeOptions::serde_max_depth` | 64 | serde serialisers and the `Serialize` impls of the value types |
| `DecodeOptions::max_expanded_values` / `max_expanded_bytes` | 2^24 / 128 MiB | serde deserialisation: every value re-read through an object reference, and every string / sealed-name byte delivered through a string or traits reference |
| `ToJsonOptions::max_values` / `max_string_bytes` | 2^24 / 128 MiB | JSON conversion (both JSON features); unchanged charging rules |
| `ToJsonOptions::serde_json_max_depth` | 128 | `serde_json` output (its values drop recursively); failed conversions dismantle partial values iteratively |
| `EncodeOptions::max_buffered_bytes` | 64 MiB | serde: all temporary buffers together, and `Writer::serialize` |
| Initial container capacity | 16 | all decoders: declared counts never reserve |

Streaming readers never allocate from a declared length; memory grows only
with bytes actually received. Linear-time properties kept: AMF 3 string
interning by address then content (Value encoder), traits matched on
interned names, union-find equality, JSON keys recognised by address, the
externalizable class check once per decoded string. The serde serialiser
keys traits on `'static` name addresses (no content hashing per struct) and
interns strings by content once per occurrence (linear in the serialised
data).

## Migration from the current API

- `Error` is now a struct: match on `error.kind()` (`ErrorKind` variants
  carry the old payloads without `offset`) and use `error.offset()`
  (`Option<u64>`).
- `DecodeOptions` is `Clone`, not `Copy` (it holds the registry).
  `externalizable_classes(&[&str])` becomes
  `externalizable(ExternalizableRegistry)`; `DecodeOptions::FLEX` keeps its
  meaning.
- `amf3::Object::external` is `Option<Vec<ExternalPart>>` instead of
  `Option<Box<Value>>` (`ExternalPart::Value(v)` for the Flex classes).
- `amf0::Date` moves to the crate root (`amf0::Date` remains a re-export).
- The `json` module, `JsonOptions`, `decode_to_json`, `encode_from_json`
  need the `utilify-js-json` feature; `serde_json` equivalents are new.
- `Error::Json` is `ErrorKind::Json` (feature `utilify-js-json`).

## Test plan

- Specification vectors for every marker and header form (existing,
  updated to `ErrorKind`), packet vectors (§4), AVM+ switch.
- No public AMF conformance suite exists; keep cross-checks by hand-built
  vectors from the specification text.
- Streaming: every slice vector and proptest value decoded through a
  reader that returns one byte at a time, through the codec fed in random
  chunks, and through both async runtimes, must equal the slice result
  (values, consumed length, error kind and offset).
- serde: round trips of derived structs, enums, options, maps, bytes,
  dates and `Externalized` for both versions; sealed traits reused by
  reference; borrowed `&str` / `&[u8]` through string references;
  references to earlier objects expanded; cycles and expansion budgets;
  probe mismatch; value types through `serde_json`.
- Regression tests from every review round kept (budgets, sharing,
  linear-time counters, capacity bounds), plus counters for the new paths.
- Deep nesting at every limit on a 512 KiB stack: Value decoders, serde
  deserialisers and serialisers, value `Serialize`.
- Feature combinations: `--no-default-features`, `--features alloc`, each
  feature alone, `--all-features`; `cargo +1.85 check --lib` for
  `--all-features` and `--no-default-features`.
- Wire reader: an event vector per production; the differential property
  test above, on generated, mutated and arbitrary input.
- Fuzz targets (≥120 s each): `wire` (no panic, agreement with the
  decoders), `amf0`, `amf3` (decode, round trip, JSON),
  `json_encode`, `stream` (chunked reader and codec agree with slices),
  `serde` (deserialise arbitrary input into dynamic types and re-serialise),
  `packet`.
