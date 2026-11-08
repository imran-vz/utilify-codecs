# utilify-tlv design

## Scope

Specifications:

- ISO/IEC 7816-4:2005 §5.2 *BER-TLV data objects* (§5.2.2 padding `00`/`FF`,
  §5.2.2.1 tag field of one to three bytes, §5.2.2.2 length field `00`-`7F`,
  `81`-`84`). ISO/IEC 7816-4:2020 has the same rules in §6.3, §6.4 and §8.1.
- EMV 4.4 Book 3 Annex B *Rules for BER-TLV Data Objects* (B1 tag, B2 length,
  B3 value; `00` padding before, between and after objects, also inside
  templates).
- ITU-T X.690 (02/2021) §8.1.2 (identifier octets), §8.1.3 (definite length
  octets), §8.1.5 (end-of-contents); X.680 §8.6 (universal tag 0 reserved).
- Fixed-size TLV has no single specification: it is the family of
  "type, length, value" encodings with fixed-width fields used by many
  protocols. The options cover the real variation: field widths (a tag of 0
  to 32 bytes, where 0 means length-value records, and a length of 1 to 32
  bytes), byte order, a fixed-size or BER (X.690 §8.1.3 definite form)
  length field after the tag, and whether the length counts the header
  (RFC 2865 §5 RADIUS attributes, RFC 1661 §6 PPP configuration options) or
  only the value (IEEE 802.11 elements, most proprietary formats).
- Fields wider than 8 bytes: tags and lengths are `u64` (a `u128` or byte
  array would complicate every record type for no known format), so a
  wider field is read as an integer whose extra most-significant bytes must
  be zero; otherwise `TagOverflow` / `LengthOverflow`. Encoders pad with
  zeros. The width cap of 32 bytes keeps `HeaderBytes` fixed-size (64
  bytes); wider fields could only add zeros, and no known format uses
  them, so the cap stays even though BER lengths now go further.
- A BER length after a fixed-size tag allows up to 126 subsequent bytes
  (X.690 §8.1.3.5), like `BerOptions::max_length_bytes`: `length_size` is
  then validated against `ber::MAX_LENGTH_BYTES`, not `MAX_FIELD_SIZE`.
  The framer's header buffer is 32 + 1 + 126 = 159 bytes (was 65);
  `HeaderBytes` is unchanged because encoders write the minimal form
  (at most 9 length bytes). A BER length cannot be combined with `length_includes_header`
  (its size would depend on itself, and no format does this).

Covered: the whole BER-TLV profile of ISO/IEC 7816-4 and EMV (tags of any
class with one to four bytes, short and long definite lengths of up to 126
subsequent bytes (X.690 §8.1.3.5; values up to `u64::MAX`), constructed objects to a bounded depth, both padding
regimes), strict by default with named relaxations; fixed-size TLV parsing
and encoding; streaming over `std::io`, tokio, futures-io and `tokio-util`.

Out of scope, with reasons:

- **Indefinite lengths** (`80` … `00 00`, X.690 §8.1.3.6): ISO/IEC 7816-4
  and EMV use definite lengths only. Full BER/DER with indefinite lengths and
  universal-type semantics belongs to an ASN.1 crate (`utilify-asn1`).
- **Data-element dictionaries** (EMV Annex A tag names and formats, ISO/IEC
  7816-6 interindustry tags): they are tables, not encoding rules, and are
  versioned separately; the crate exposes tags, classes and numbers so a
  dictionary can be layered on top.
- **SIMPLE-TLV and COMPACT-TLV** (ISO/IEC 7816-4 §5.2.1 / §8.1.1): SIMPLE-TLV
  is fixed-size TLV with a `FF xx xx` length escape; COMPACT-TLV packs tag
  and length into one nibble each. Neither is BER-TLV; they could be added
  later as their own modules without breaking changes.
- **Bit-packed TLV** (e.g. LLDP's 7-bit type / 9-bit length): not byte
  aligned; out of the fixed-size TLV model.

## Public API

Modules: `ber`, `fixed`, `io` (std), `tokio` (feature), `futures_io`
(feature), `codec` (feature); `Error`, `ErrorKind`, `Field`, `Result` at the
root.

### `ber` (core unless noted)

- `Tag` (encoded bytes as a big-endian `u32`): `from_raw` (const),
  `from_bytes`, `new(Class, constructed, number)` (shortest form), `raw`,
  `byte_len`, `to_bytes() -> TagBytes`, `class`, `is_constructed`, `number`,
  `is_minimal`. Traits: `Debug`, `Display`/`UpperHex`/`LowerHex` (`9F02`),
  `FromStr` (hex), `TryFrom<u32>`, `TryFrom<&[u8]>`, `From<Tag> for u32`,
  `Ord`, `Hash`. `InvalidTag` error.
- `Class`, `Padding`, `BerOptions` (`#[non_exhaustive]`, `const fn`
  setters, presets `STRICT` (default), `ISO_7816`, `EMV`). Profile rules
  beyond X.690: `allow_ff_tags` (ISO/IEC 7816-4 §5.2.2.1 forbids `FF` as a
  first tag byte by default; off in the ISO presets, on for EMV; the
  data-coding byte can enable them, configured as
  `ISO_7816.allow_ff_tags(true).padding(Padding::Zero)`) and
  `emv_length_limits` (EMV Annex B2: `81 xx` at most, `82 xx xx` only for
  tags `71`, `72`, `86`; on for EMV, whose `max_length_bytes` is 2).
- `encode_length(len) -> LengthBytes`, `TagBytes`, `LengthBytes`
  (`AsRef<[u8]>`, `Deref`), and with `alloc` `encode_length_into`.
- `decode_length(input, &opts) -> Result<(Length, usize)>`: one length
  field on its own, with `max_length_bytes` and `require_minimal_length`.
  `Length` is `Definite(u64)` or `Indefinite` (exhaustive: X.690 has no
  other form); the indefinite form is a value, not an error, so callers
  with full BER can handle it, while the TLV parsers keep rejecting it.
  `Length::to_bytes`, `Length::definite`. The parsers and the fixed-size
  BER length mode share the same sans-IO length decoder.
- Zero-copy borrowing parser: `iter(input, &opts) -> Iter<'a>`, an iterator
  of `Result<Tlv<'a>>` over sibling objects. `Tlv<'a>`: `tag`, `value`,
  `raw`, `offset`, `value_offset`, `length`, `header_len`, `depth`,
  `is_constructed`, `children() -> Iter<'a>` (nested objects on demand,
  depth-checked), `find(tag)`. The lazy iterator only checks what it yields:
  a malformed child is reported when the caller descends into it.
- `alloc`: `parse(input, &opts) -> BerTree<'a>` (whole input checked to the
  depth limit; the tree is flat in pre-order so building and dropping it
  never recurses), `validate(input, &opts)`. `BerTree`: `roots`, `iter`,
  `find`, `len`, `is_empty`, `input`, `options`, `reencode`,
  `reencode_into`, `IntoIterator for &BerTree`. `Node<'t, 'a>`: the `Tlv`
  accessors plus `parent`, `children`, `has_parsed_children`, `find`,
  `tlv()`.
- `alloc`: writer/builder `BerWriter` (`begin`/`end`/`primitive`/`raw`/
  `finish`, linear in the output at any depth), `encode(tag, value)`,
  `encode_into`.
- `alloc`: owned record `Record<V = Vec<u8>>` (`tag`, `value`, `offset`),
  produced by the stream readers and codec, with `children(&opts)` and
  `encode_into`/`to_vec`.

### `fixed`

- `Endian`, `LengthEncoding` (`Fixed`, `Ber`), `MAX_FIELD_SIZE`,
  `FixedOptions` (`#[non_exhaustive]`, `const fn` setters: `tag_size`,
  `length_size`, `length_encoding`, `require_minimal_length`, `endian`,
  `length_includes_header`, `max_value_len`). With `LengthEncoding::Ber`,
  `length_size` is the most bytes after a long-form first length byte
  (the role of `BerOptions::max_length_bytes`) and `header_len()` the
  largest header.
- Core: `iter(input, &opts) -> Iter<'a>` of `Result<Tlv<'a>>` (`tag`,
  `tag_bytes`, `value`, `raw`, `offset`, `value_offset`, `header_len`);
  `encode_header(tag, value_len, &opts) -> HeaderBytes`.
- `alloc`: `parse`, `encode`, `encode_into` (atomic on error), owned
  `Record<V = Vec<u8>>`.

### Streaming

- `io` (std): `BerReader<R: Read>`, `FixedReader<R: Read>` with
  `read_record() -> Result<Option<Record>>`, `Iterator`, `position`,
  `get_ref`/`get_mut`/`into_inner`; `write_ber`, `write_fixed` over
  `io::Write`. Readers never read past the end of the current record (the
  inner reader is left exactly after it), keep the value buffer within
  `min(declared length, max(8 KiB, 2 × received))` (see Resource limits),
  and resume after `Interrupted`/`WouldBlock`.
- `tokio` / `futures_io`: the same names over `AsyncRead`/`AsyncWrite`
  (`async fn read_record`, `write_ber`, `write_fixed`). Implemented with
  `core::future::poll_fn` over the traits only: no runtime coupling, no
  spawned tasks. `read_record` is cancel-safe (state lives in the reader).
- One sans-IO framer per format (crate-private) drives all three, so the
  sync and both async readers share one implementation and one accept set.
- `codec` (tokio-util): `BerCodec`, `FixedCodec`: `Decoder<Item =
  Record<Bytes>>` (value split off the buffer without copying) and
  `Encoder<Record<V>>` / `Encoder<(Tag, V)>` (`(u64, V)` for fixed).
  `BerCodec::max_frame_len` bounds the record handled per call;
  `BerCodec::frame_only` is the frame-only variant (raw value bytes).

Encoders: `write_ber` (sync and async) takes `&BerOptions` and, like the
BER codec, checks the record with the decoder's own rules first (options,
tag and length rules, `FF` and padding first bytes, depth, value limit,
nested objects); `fixed::encode_header` (and so `fixed::encode*`,
`write_fixed`, `FixedCodec`) checks options, widths and `max_value_len`.
Nothing is written when a check fails (an I/O error from the inner writer
can still leave a partial record, as with `write_all`), and the output
always decodes under the same options (property-tested).

Stream readers and the codec apply exactly the checks of the slice parser to
each top-level record: header, limits, and (when `parse_constructed`) a full
validation of nested objects, with stream offsets in errors. A property test
and a fuzz target check that they agree with `ber::parse` record by record
and on the first error.

Extension points: BER-TLV has none in the specification beyond the tag
space; the lazy `Tlv`/`Iter` API and `Tag::{class, number}` are the hooks
for application dictionaries and schema layers.

### Errors

`Error` (struct, `#[non_exhaustive]`): `kind() -> ErrorKind`, `offset() ->
Option<u64>` (byte offset in the input or stream). `ErrorKind`
(`#[non_exhaustive]`, `Copy`): `InvalidOptions`, `UnexpectedEnd { field }`,
`TruncatedValue { length, available }`, `TagTooLong { max }`,
`NonMinimalTag`, `ReservedTag`, `IndefiniteLength`, `InvalidLength { byte }`,
`NonMinimalLength`, `LengthOverflow`, `LengthTooSmall { length, header }`,
`ValueLimit { length, limit }`, `FrameLimit { length, limit }`,
`PaddingLimit { limit }`, `DepthLimit { limit }`, `TagOutOfRange`,
`ValueTooLong`, `Unbalanced`, and with `std` `Io(io::ErrorKind)`. `Display`,
`core::error::Error` (`source()` is the `io::Error`), `Clone`, `PartialEq`
(kind and offset), `Send + Sync + 'static`; `From<io::Error>`, `From<Error>
for io::Error`. With `serde` there is no serde `Error` impl to provide (the
crate is not a serde data format, see below). `Result<T, E = Error>`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `io` module, `ErrorKind::Io`, `io::Error` conversions |
| `alloc` | via `std` | trees, writer, `Vec` APIs, owned `Record`s |
| `serde` | no | `Serialize`/`Deserialize` for `Tag`, `ber::Record`, `fixed::Record` |
| `tokio` | no | `std`, `tokio::{BerReader, FixedReader, write_ber, write_fixed}` |
| `futures-io` | no | `std`, `futures_io::{…}` (same names) |
| `tokio-util` | no | `std`, `codec::{BerCodec, FixedCodec}` (`tokio-util/codec`, `bytes`) |

`no_std`: `#![no_std]`; with neither `std` nor `alloc` the crate offers tags,
lengths, options, the lazy BER iterator, the fixed-size iterator and header
encoders. `core::error::Error` is implemented in every configuration.

Omitted standard integrations, and why:

- **serde data format** (`to_vec`/`from_slice`): BER-TLV carries no type
  information or field names; mapping serde's data model onto it would invent
  a private schema (that is ASN.1's job, with a module definition). The
  principled mappings are value types: a `Tag` serialises as its ISO/EMV hex
  notation (`"9F02"`) in human-readable formats and as its encoded bytes
  otherwise; a `Record` as `{ tag, value (bytes), offset }`. Trees are not
  serialised: a tree is a view of its input, whose bytes are the faithful
  serialisation, and nesting through serde would recurse on the call stack.
- **`serde_json`**: no JSON mapping is defined by the specifications; the
  serde impls already give `serde_json::to_value`.
- **`bytes` as its own feature**: the only place `Buf`/`BufMut` removes a
  copy is the codec, which uses `Bytes`/`BytesMut` already. Writers append
  to `Vec<u8>` or write to `io::Write`.

Dependencies: only workspace entries, all optional (`serde`, `tokio`,
`futures-io`, `tokio-util`, `bytes`). Dev-dependencies add the workspace's `utilify-alloc-counter` and `serde_test`
(maintained by the serde authors, ~1M downloads per month) to test the
compact (non-human-readable) serde path.

## Resource limits

- `BerOptions::max_depth` (default 64): every entry point (lazy `children`,
  `parse`, `validate`, readers, codec). Nothing recurses on the call stack;
  explicit stacks are bounded by the depth reached, which is bounded by the
  input size.
- `max_value_len` (default 16 MiB, in both option types): the largest value
  length accepted anywhere (slice parsers, readers, codecs, and the
  encoders, which refuse to produce longer values). Readers allocate the
  value buffer only after the header passed the limits, with exact
  reservations growing from 8 KiB by doubling and capped at the declared
  length: capacity ≤ `min(declared, max(8 KiB, 2 × received))`. A header
  alone therefore costs at most 8 KiB, never the declared size. The codecs
  never reserve; `FramedRead` grows the buffer as data arrives, and a
  partial record is retained only after its header passed the checks.
  Measured with the counting allocator in `tests/memory.rs`.
- Codecs: one record per `decode`/`encode` call, done in that call (a
  codec cannot yield), so `BerCodec::max_frame_len` (default 1 MiB, the
  encoded size: header and value) bounds what one call checks. Measured
  in release on the worst cases (two-byte children `5A 00`, empty
  constructed children `70 00`): 2.6-4.2 ms at the limit, against 22 ms
  for the 8 MiB frame the old default accepted. The encoder refuses
  records over the limit (nothing written), so it never emits what its
  decoder rejects. `BerCodec::frame_only(&opts)` (`parse_constructed(false)`,
  no frame limit) is the frame-only codec: constant work per record, raw
  value bytes, checked elsewhere by the caller. `FixedCodec` does constant
  work per record.
- Codecs: decoding errors are sticky. `BerCodec::max_padding_run`
  (default 64 KiB) bounds the padding skipped between records, because a
  `Decoder` cannot return `Pending` and `FramedRead` keeps reading while
  the reader is ready (tokio's own I/O types participate in tokio's coop
  budget; custom always-ready readers do not).
- Cooperative async: one budget per poll of `read_record` / `write_*`,
  shared by every loop in it: 128 inner I/O calls (successful, short or
  `Interrupted`) and 32 Ki work units (one per nested object checked or
  end of a constructed value, per 8 padding bytes inside a value, per 64
  bytes of value buffer zeroed). When it is spent the call wakes itself
  and returns `Pending`. Readers keep all progress in the framer (the
  child check is a resumable state, `ChildCheck`, with the exact checks
  and errors of `ber::validate`; a proptest compares them with every
  allowance), so `read_record` stays cancel-safe; `write_ber` checks the
  nested objects across polls before writing its first byte. Value
  buffers reserve by doubling (exact, so capacity ≤ `min(declared,
  max(8 KiB, 2 × received))`) but zero at most 64 KiB per step, charged;
  only the reallocation copies are unbudgeted. Measured in release on an
  8 MiB constructed value of two-byte children: 133 polls of at most
  0.3 ms (was one poll of 23 ms); writing to a pending sink returns from
  its first poll after 0.18 ms without calling the sink (was 22 ms).
- `max_tag_len` (1-4, default 3) and `max_length_bytes` (1-126, default
  4) bound header sizes: 131 bytes at most (4 + 1 + 126), 159 for
  fixed-size TLV with a BER length (32 + 1 + 126). Each sync and async
  stream reader (`BerReader`, `FixedReader`) holds one such header buffer
  inline, sized for the maximum whatever the options:
  131 bytes for BER (was 13) and 159 for fixed (was 65), so a reader
  grows by about 120 bytes and nothing is allocated per header. The
  codecs parse headers in place from the read buffer. Lengths decode in
  one pass over at most 126 bytes, and beyond 8 subsequent bytes the
  extra leading bytes must be zero (`u64`, else `LengthOverflow`).
  Encoders always write the minimal form, so their header buffers stay
  13 bytes (BER) and 64 (`HeaderBytes`).
- Trees use one node per object (each object has at least two bytes), so
  memory is linear in the input. All work is linear in the input size.

## Migration

- `parse_ber` → `ber::parse`; `parse_fixed` → `fixed::parse`;
  `encode_fixed` → `fixed::encode`; `FixedIter::new` → `fixed::iter`;
  `FixedTlv` (public fields) → `fixed::Tlv` (accessors).
- `Error` enum → `Error` struct: match `err.kind()` and read `err.offset()`
  (now `Option<u64>`).
- `Tag::to_bytes` returns `TagBytes` (no allocation); `encode_length(len,
  &mut Vec)` → `encode_length_into`; `encode_length(len)` returns
  `LengthBytes`.
- `BerOptions`/`FixedOptions` are `#[non_exhaustive]` (use presets and
  setters) and gained `max_value_len`; `FixedOptions` gained
  `length_includes_header`.
- Checks inside one object now run depth → length overflow → value limit →
  truncation (the depth check used to follow truncation).
- `std` is a default feature; `default-features = false` gives `no_std`.

## Test plan

- `tests/spec_vectors.rs`: X.690 §8.1 examples, ISO/IEC 7816-4 §5.2 and EMV
  Annex B rules, EMV records (PPSE, GPO, GENERATE AC, READ RECORD), every
  error with its offset; the lazy API on the same vectors.
- `tests/differential.rs`: BER-TLV corpus (deterministic seed) decoded
  black-box by `openssl asn1parse` (an independent BER parser), stored in
  `tests/fixtures/openssl_asn1parse.json` by `tools/reference/tlv/gen.mjs`;
  compares offsets, depths, header lengths, lengths, class, number and form.
- `tests/properties.rs` (proptest): writer → parser round trips, padding
  transparency, never panics, lazy walk = tree, fixed round trips for every
  field width / byte order / length mode.
- `tests/streaming.rs`: `io` readers with one-byte, chunked, `Interrupted`
  and `WouldBlock` readers; limits; exact positioning; property tests that
  readers and codec (random chunking) agree with the slice parser.
- `tests/async_io.rs`: tokio and futures-io readers/writers, cancellation
  resume, `FramedRead`/`FramedWrite` with the codecs (tokio-test mocks).
- `tests/serde.rs`: JSON and compact (`serde_test`) round trips, invalid tags
  rejected.
- `tests/deep_nesting.rs`: parse, validate, reader and codec at and beyond
  the depth limit on 512 KiB stacks; linear-time writer.
- Feature checks: `--no-default-features`, `alloc`, each feature alone,
  `--all-features`; MSRV 1.85 for both extremes.
- Fuzz targets (≥ 120 s each): `ber` (tree, lazy walk and re-encoding agree),
  `fixed`, `stream` (BER and fixed readers and codecs with fuzzer-chosen
  chunking against the slice parsers), `serde` (JSON → records/tags → JSON).
