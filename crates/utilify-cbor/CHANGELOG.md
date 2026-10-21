# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Changed

- The `tokio-util` codecs process one whole frame per `decode`/`encode`
  call and limit frames to `max_frame_size` (default
  `DEFAULT_MAX_FRAME_SIZE`, 32 KiB) in both directions; encoders fail with
  `ItemTooLarge` before writing to `dst`. New `codec::RawCodec` yields
  and validates one item's bytes without decoding.
- The codecs re-check each encoded frame with their decoder's limits
  (depth including a generated self-described tag) before appending it;
  `SerdeCodec` applies its `max_depth` when encoding.
- `Value::serialize_with` bounds the bignum leading-zero scan and chunk
  counts by `max_item_size` before scanning or joining; `SerdeCodec` and
  the async serde writers document that `T: Serialize` work is the
  caller's (use `CborCodec`, `serialize_with` or `write_value` for a
  bounded `Value` path).
- Deterministic key sorting compares contiguous keys directly (faster),
  and contiguous captured keys hold no separate segment list.
- The serde `Serializer` writes bignums (tags 2 and 3 on byte strings,
  e.g. `Tagged<ByteBuf>`) in preferred form (§3.4.3), so every serde path
  (`to_vec`, `to_writer`, sync and async writers, `SerdeCodec`, with or
  without the self-described tag) gives the same bytes;
  `EncodeOptions::preferred_bignums(false)` keeps them as given.
- Async `SequenceWriter::serialize` re-encodes (deterministic, definite
  lengths, ...) cooperatively after the caller's `Serialize`, with the
  state kept in the writer across cancellation; self-described plain
  items are written with the tag head prepended, without re-encoding.
- `expect_end` on sync and async sequence readers reports buffered bytes
  and unfinished (cancelled) reads as `TrailingData` and keeps the bytes
  for the next read.
- The `utilify-json` feature is now `utilify-js-json` (the crate was
  renamed).
- Writers (`io`, `tokio`, `futures`, codecs, `encode_to_writer`) stream
  values in pieces of at most 64 KiB; async serde writes are limited to
  `max_item_size`.
- Async methods yield after a bounded number of inner I/O calls; a
  cancelled async write poisons the writer.
- serde `size_hint`s are `None`; `Option` looks through tags; `Value`
  serializes bignums in preferred form.
- Readers check declared item counts against `max_item_size`; empty
  containers count against `max_depth` everywhere.
- RFC 8746: zero dimensions are invalid.
- JSON conversions take deep `serde_json` trees apart without recursion on
  every path and stringify converted keys with sorted members; `-0` is kept
  and out-of-range numbers are rejected.
- Diagnostic notation: encoding indicators on lengths, concatenated
  strings, hexadecimal floats, escapes in `'...'`, comments in `h''`.

- The streaming encoder walks containers, captured keys and bignums with
  cursors and writes every payload in bounded pieces (`Encoder::value`
  included); async serde writes check `max_item_size` at every step.
- `Value`'s serde round trip keeps the chunks of indefinite-length strings
  with this crate's serializer; the raw transport from this crate's
  deserializer is recognised by type, never by a map key.
- Transparent tags count against the serde depth limit while their content
  is decoded; readers require a byte for tag content and closing breaks
  before reading more.
- Diagnostic notation: concatenations take the type of their first part
  (text must be valid UTF-8); hexadecimal floats of any length are rounded
  correctly; comments in prefixed byte strings may hold quotes.

- Async readers build values, check them and produce errors in bounded
  steps (a resumable decoder); `read_raw` is frame-only; typed reads
  document their one-step deserialisation.
- The encoder walks chunk lists, bignum magnitudes and map-key sorting in
  bounded steps; async writers charge every step.
- Private serde protocols use reserved `$utilify_cbor::` newtype names
  only (no type names); `Value`'s indefinite-length strings keep their
  chunks (other formats see the chunk sequence); `collect_str` and every
  step of async serde writes respect `max_item_size`.
- Tag 24 content is checked under the configured limits.
- Diagnostic notation: byte-first concatenations reject text, `b64''`
  comments follow G.6 (ambiguous literals rejected), padding is checked,
  prefixed byte strings are decoded as they are scanned, hex-float
  exponents are compensated before classification.

- Every step of cooperative decoding, dropping and encoding does work
  bounded by a constant: tag content checks (dates, URIs, base64, tag 24)
  run on string pieces as they are read; key order, tags 40/1040, value
  cleanup and key sorting are resumable. Async readers read whole known
  lower bounds of an item at once (never past it).
- Through serde, indefinite-length strings are joined for other
  serializers (§3.2.3); this crate's serializer keeps text chunks.
- Reserved serde names accept only their exact payload shape, checked
  before anything is written.
- Diagnostic notation: padding must be exact, base64 alphabets are not
  mixed.

- Joining a `Value`'s byte chunks for serde is checked against the limit
  of a limited (async) serialization before allocating.
- Map key digest sets and the deterministic encoder's captured keys are
  freed in bounded steps; tag-24 text is checked for UTF-8 piece by piece.
- Reserved serde payloads: no `Option` forwarding, simple values only as
  `u8`, tag heads written only once their content starts.

- `Value::serialize_with(&EncodeOptions)` and `EncodeOptions::max_item_size`
  limit joining a `Value`'s byte chunks through serde (only the magnitude
  actually joined counts for bignums); the thread-local limit is gone.
- A value rejected by the end-of-stream check, the framer's closures and
  the deterministic writer's pending state are processed in bounded steps.
- Staged tag heads are dropped on every failing exit of their payload.

### Removed

- `From<&serde_json::Value> for Value` (now `TryFrom`) and the special
  handling of serde_json's private number key in `Value`'s `Deserialize`.

## [0.1.0] - unreleased

### Added

- CBOR (RFC 8949) data model, stack-safe decoder and encoder.
- Well-formedness (Appendix F) and validity (§5.3) checks with byte
  offsets; tag validity for the RFC 8949 tags and the RFC 8746 typed array
  tags (40, 41, 64–87, 1040).
- Preferred serialization and core / length-first deterministic encoding,
  for encoding and as decoder requirements; exact half-precision floats;
  `EncodeOptions::self_described`.
- CBOR sequences (RFC 8742).
- Diagnostic notation printer and parser (`diag::parse`, `Value: FromStr`),
  with the RFC 8610 Appendix G extensions.
- serde data format (feature `serde`): `to_vec`, `to_vec_with`,
  `to_writer`, `from_slice` (borrowed), `from_reader`, `to_value`,
  `from_value`, `Serializer`, `Deserializer`, `StreamDeserializer`;
  `Serialize`/`Deserialize` for `Value`; the `Tagged<T>` wrapper; bignums as
  `i128`/`u128`.
- Streaming over `std::io` (`io` module), tokio (`tokio`), futures-io
  (`futures`), `tokio-util` codecs (`codec`), all with the same limits and
  errors as slice decoding.
- Low-level streaming `Encoder` and the `Write` sink trait.
- Tag extension point: `TagValidator` trait (closures implement it) and
  `TagRegistry`; tag constants and `TypedArray` in `tag`.
- `Error`/`ErrorKind` with offsets, line/column for diagnostic notation,
  I/O errors as `source()`, `From` conversions with `std::io::Error`, serde
  error traits.
- `max_item_size` (default 64 MiB) and `recursion_limit` (default 128).
- `no_std` + `alloc` support; `Hash` for `Value`; `From<i128>`,
  `From<u128>`, `to_i128`, `to_u128`, `as_bignum`.
- CBOR ↔ JSON (§6.1, §6.2) for `serde_json::Value` (feature `serde_json`)
  and ECMAScript JSON values (feature `utilify-js-json`).

### Changed

- `Error` is a struct with `kind()` and `offset()`; the former variants
  are `ErrorKind` variants.
- `Value::Tag` holds a `TaggedValue` (formerly `Tagged`); `Tagged<T>` is
  the serde wrapper.
- `TagValidator` is a trait; `DecodeOptions::tag_validator` accepts any
  implementation.
- The JSON conversions moved to `json` behind features; `TagConverter`
  returns a CBOR `Value` that is then mapped by §6.1.
- Decoding reserves no memory from length headers, so hostile lengths in
  nested items cannot cause large allocations.
- With tag checks on, map keys are compared in the extended data model of
  §3.4.3; `EncodeOptions::encode_checked` rejects output whose keys
  collide.
- Tag 0 accepts second 60 only at 23:59:60 UTC on the last day of a month.
- `Value::to_definite` only changes length encodings.
- Deterministic encoding is linear in the input when map keys contain
  maps.
