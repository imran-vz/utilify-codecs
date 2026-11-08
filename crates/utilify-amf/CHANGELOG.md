# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- `wire` module: a wire-level reader (`wire::Reader`, an iterator of
  `wire::Event`) for inspecting AMF 0 and AMF 3 as encoded: offsets,
  markers, raw AMF 3 U29 headers, inline values versus unresolved (but
  checked) references, traits as encoded, declared counts, vector kinds and
  fixed flags. Externalizable objects without a handler end the reader
  with `Amf3Event::OpaqueExternalizable`. Depth-bounded, never panics,
  errors carry the offset. Externalizable handlers now also see
  `Part::Value(None)` from this reader.

- serde data format for both versions (feature `serde`): `to_vec`,
  `to_writer`, `to_value`, `from_slice` (zero-copy, references read again
  within `max_expanded_values` / `max_expanded_bytes`, cycles rejected),
  `from_reader`, `from_value`, public `Serializer` / `Deserializer`.
  Structs are AMF 3 objects with sealed traits (names learnt by probing the
  `Serialize` impl, so values still stream), `Date`, `amf3::Externalized`,
  `Serialize` / `Deserialize` for the value types.
- Resumable decoders behind every entry point: `read_value` /
  `write_value` over `std::io`, `tokio` and `futures-io` modules, and
  `tokio_util` codecs (`amf0::Codec`, `amf3::Codec`).
- AMF packets (AMF 0 §4): `packet::{Packet, Header, Message, decode,
  encode}` with length checks.
- Externalizable classes: `Externalizable` handlers (bytes / value parts),
  `ExternalizableRegistry` (runtime or `const`), `SingleValue`.
- `serde_json` conversions (`json::amf*_to_serde_json`, `From` /
  `TryFrom`), `no_std` + `alloc` build, `encode_into`, value conversions
  and accessors.

- Review round 1: resumable value encoders and streaming async
  `write_value`; per-poll budgets in the async readers and writers;
  `EncodeOptions::max_buffered_bytes` for async serde `to_writer`;
  `ToJsonOptions::serde_json_max_depth`; `u128` / `i128` from integral
  doubles; codec EOF offsets equal the slice decoders'.

- Review round 2: async `Reader` / `Writer` adapters holding all progress
  (cancel-safe reading; `ErrorKind::PartialWrite` after a cut-short
  write); one per-call budget over every inner call; container children
  scheduled incrementally; one shared buffer budget for serde's temporary
  buffers; non-human-readable vector elements; `encode_into` validates
  first and leaves the caller's buffer (capacity included) alone on error.

- Review round 3: async writers resume a value after an I/O error or a
  dropped future (same value; checked against what was delivered), and
  `flush` fails while a value is incomplete; validation and numeric-vector
  decoding run in budgeted pieces; externalizable handlers are asked once
  per part; vector-element, byte-part and key deserialisers handle
  options, newtypes and checked double-to-integer conversion; sync
  writers, serde `to_writer` and codecs validate before writing;
  `max_buffered_bytes` also covers probed names, the traits lookup key,
  and the value types' reference tables (built only when references need
  them); map keys and class names are written without copies, and strings
  over 256 bytes are not kept in the serialiser's string table; packet
  encoding rejects versions other than 0 and 3.

- Review round 4: the reserved serde names are `$utilify_amf::Date` and
  `$utilify_amf::Externalized` (a newtype around `{class_name, body}`,
  checked before anything is written); the serialisers' retained string
  and traits tables are charged to `max_buffered_bytes` (past it, values
  go inline); the value types' `Serialize` remembers only referenced
  targets, within a default budget or `Value::serialize_with(&options)`;
  decoders pause after a bounded number of tokens and read long payloads
  in pieces; `DecodeOptions::max_message_len` and `Reader::read_message`;
  externalizable decisions made while framing are reused when
  deserialising, so handlers are asked once per part everywhere.

- Review round 5: lossy UTF-8 in long payloads is converted as the bytes
  arrive (an incomplete sequence is carried to the next piece; the result
  equals `String::from_utf8_lossy` for every split); the shape of an
  `Externalized` payload (`class_name` key, then `body`, nothing else) is
  checked before any byte is written or table entry made; the async
  readers free a finished message's value and reference tables (and a
  failed value's partial tree) in budgeted pieces, keeping the result
  until then so a dropped future loses nothing; docs build without
  warnings for every single-feature configuration.

- Review round 6: an AMF 0 value's AMF 3 tables (after an AVM+ switch)
  are no longer cleared when its root completes but go to the reader's
  budgeted cleanup like AMF 3's; `read_message` queues the unused
  externalizable decisions instead of dropping them. Each value is read
  for one method: while it is partly read or its result awaits cleanup,
  the other read methods fail; calling the same method again collects it.

- Review rounds 7–8: a failed value's open frames go to the cleanup queue
  in constant work and are taken apart one per unit;
  `DecodeOptions::max_value_nodes` (default `DEFAULT_MAX_VALUE_NODES`,
  2^24) and `ErrorKind::NodeLimitExceeded` bound the decoding steps of
  every value, partial ones and externalizable bodies of empty parts
  included.

- Review round 9: `DecodeOptions::max_value_bytes` (default
  `DEFAULT_MAX_VALUE_BYTES`, 64 MiB) and `ErrorKind::ValueSizeLimitExceeded`
  bound the memory of every value: payloads and numeric vectors at their
  declared length, a slot per value, table entries, externalizable parts
  and decisions. Both limits are checked before a token's work starts (a
  token that runs out of input puts its charge back, so a resumed token is
  charged once). serde slice deserialisation charges externalizable parts
  and decisions against both. The default `max_value_nodes` is now 2^20.

- Review round 10: numeric vectors charge one step per block of 1024
  elements by element index (and one for the end), so every chunking of
  the input gets the same verdict; the cooperative work budget stays
  separate. Sealed-trait names are charged a slot each, and a traits
  entry is paid for before its names leave the frame, so on failure they
  go to the budgeted cleanup.

- Review round 11: the codecs process one frame per call, bounded by
  `max_frame_len` (default `DEFAULT_MAX_FRAME_LEN`, 64 KiB, within
  `max_message_len`) and the value limits; the decoder never looks past
  the frame limit, and the encoder checks the encoded frame against its
  decoder's options before touching the destination. New frame-only
  `amf0::MessageCodec` / `amf3::MessageCodec` (raw bytes of one value per
  frame; the encoder checks pre-encoded bytes frame as exactly one value).

- Review round 12: the AMF 3 value encoder finds repeated strings and
  traits by address, and by content only for strings of at most 256 bytes
  and traits of at most 256 sealed names, so no long string is hashed and
  no large traits signature is built (async writers' pieces and codec
  preflight stay bounded; such repeats in other allocations go inline,
  which AMF 3 allows). Member names are checked as each member is reached,
  so encoding stops at a frame limit without scanning a whole container.

- Review round 13: `EncodeOptions::max_reference_entries` (default
  `DEFAULT_MAX_REFERENCE_ENTRIES`, 2^14) caps each of the AMF 3 value
  encoder's lookup tables; past it new strings and traits go inline (their
  table indices still counted). Table entries hold no allocations (traits
  signatures are a hash plus a slice of a shared ID list), so dropping an
  encoder is constant work, and resumable encodings pause after 256 tasks,
  so async writers do bounded work per poll. A class name longer than every
  registered one is unknown at once, before any hashing or comparing.

- Review round 14: past `max_reference_entries` the encoder keeps nothing
  per string (the string confirming a content match is kept in the capped
  table itself), so memory stays flat however often a new string repeats.

### Removed

- The free async functions (`tokio::read_value`, …): their progress lived
  in the future, so they could not be cancel-safe. Use the adapters.

### Changed

- serde: the default `serde_max_depth` is 64 (measured on a 512 KiB stack
  in debug builds); `is_human_readable()` is `false` for the serialisers as
  for the deserialisers; `size_hint` is `None`; class names delivered
  through traits references, synthesised dense-index keys, and vector
  elements and keys in the value types' `Serialize` are charged against
  the expansion budgets.
- `encode_into` and the codec encoders leave the destination unchanged on
  error.

- **Breaking:** `Error` is a struct with `kind()` (`ErrorKind`) and
  `offset()` (`u64`); I/O errors are wrapped with their source.
- **Breaking:** `DecodeOptions` is `Clone` (it holds the registry);
  `externalizable_classes` became `externalizable(registry)`.
- **Breaking:** `amf3::Object::external` holds `Vec<ExternalPart>`.
- **Breaking:** `amf0::Date` is now the crate-root `Date` (re-exported).
- **Breaking:** the `utilify-js-json` conversions, `JsonOptions`,
  `decode_to_json` and `encode_from_json` need the `utilify-js-json` feature.

## 0.1.0 (unreleased)

- AMF 0 value model, strict decoder and encoder (AMF 0 specification §2,
  §3.1): all types including references, ECMA arrays, typed objects, long
  strings, XML documents and the AVM+ switch to AMF 3.
- AMF 3 value model, strict decoder and encoder (AMF 3 specification §1.3,
  §2.2, §3): U29 integers, string, object and traits reference tables,
  dynamic and externalizable objects (registered classes), arrays with an
  associative part, byte arrays, vectors, dictionaries, XML and dates.
- Errors with byte offsets; configurable nesting limit; iterative decoding,
  encoding, drop, clone and comparison.
- JSON conversion through `utilify-js-json` (`json` module), with references
  resolved and cycles and expansion bounded.
- `decode_to_json` / `encode_from_json` with `JsonOptions` (format plus
  decoder, encoder and JSON-conversion options).
- AMF 3 strings from the string table are `Arc<str>` and object traits are
  `Arc<Traits>`: string and traits references share their table entry, so
  decoding takes memory linear in the input.
- AMF 3 object references must use the marker of the value they point to
  (`Error::ReferenceTypeMismatch`).
- The AMF 3 encoder rejects externalizable objects with dynamic members and
  dynamic externalizable traits instead of dropping the members.
- JSON conversion charges every element of byte arrays and numeric vectors
  against `ToJsonOptions::max_values`, and bounds the bytes of strings and
  keys with `ToJsonOptions::max_string_bytes`
  (`Error::StringExpansionLimitExceeded`).
- Decoders start every container with a capacity of at most 16 elements
  and grow it as elements decode, so nested length headers cannot multiply
  reservations against the same remaining input.
- The AMF 3 encoder interns strings (by address, then by content, so each
  string allocation is hashed once) and keys its string and traits tables
  on the interned IDs; `PartialEq` for AMF 3 values (and for `Array`,
  `Object`, `ObjectVector`, `Dictionary`, now implemented by hand) compares
  each pair of shared strings or traits once, and AMF 0 `PartialEq` (also
  by hand for `Object`, `EcmaArray`, `StrictArray`) uses one such memo for
  all its AVM+ values. Encoding and comparing values with many references
  to long strings, or many traits sharing long member names, are linear.
- The AMF 3 decoder checks an externalizable class name against the
  registered classes once per decoded string: not on traits references,
  and not again for inline traits that name the class by string
  reference.
- **Breaking:** `amf3::Traits` no longer implements `Hash` (hashing read a
  shared member name once per occurrence, so it was quadratic in the input
  size). Its `PartialEq` (still `Eq`) is now hand-written and compares each
  pair of distinct shared strings once.
- JSON conversion recognises repeated keys (AMF 0 property names, AMF 3
  sealed and dynamic member names, associative keys and string dictionary
  keys) by the address of the shared string before reading its text, so
  objects that repeat one long name convert in linear time. Repeated keys
  still keep their first position and last value, and budgets are charged
  as before.
- JSON conversion charges the keys it synthesises (dictionary keys and the
  dense indices of arrays with an associative part) against
  `ToJsonOptions::max_string_bytes`.
- Equality merges equal shared strings and traits into classes
  (union-find over both operands, with each allocation's content hashed
  once) instead of remembering allocation pairs, so values whose equal
  strings are shared in different patterns on each side compare in linear
  time.
- JSON conversion charges a date the length of its ISO string (24 bytes,
  27 for extended years) and an invalid date (`null`) nothing, instead of
  27 bytes for every date.
