# utilify-base85 design

## Scope

The crate implements the base-85 family of byte-to-text encodings:

| Format | Specification | Covered |
|---|---|---|
| Adobe Ascii85 | PostScript Language Reference, 3rd ed. (PLRM) §3.13.3 "ASCII85Encode / ASCII85Decode"; ISO 32000-1 §7.4.3 | all of it: groups, `z`, partial final group, white space, `~>` EOD marker, "impossible combinations", the encoder's line breaking (`line_width`, 80 in the filter and string presets) |
| ASCII base-85 strings | PLRM 3rd ed. §3.2.2 | `<~` … `~>` (`Delimiters::Required`) |
| btoa shorthand | btoa 4.2: `y` for four spaces | the `y` shorthand on the data body |
| Z85 | ZeroMQ RFC 32/Z85 | all of it (strict lengths, alphabet, test case) |
| RFC 1924 | RFC 1924 §4–§6 | 128-bit addresses (exactly 20 digits) and its alphabet |
| Custom alphabets | (extension) | any 85 distinct ASCII symbols, custom shorthands |
| Unicode alphabets | (extension) | any 85 distinct `char`s, `&str` ↔ bytes, optional `char` zero shorthand (`UnicodeOptions`) |

Out of scope:

- **btoa file framing** (`xbtoa Begin` / `xbtoa End N … E … S … R …`
  trailer with checksums). btoa has no published specification; the
  checksum algorithms are defined only by the program's source, which the
  clean-room rule forbids reading. The crate covers the encoded body and the
  `y` / `z` shorthands, which are documented behaviour.
- **btoa versions before 4** (different final-group handling): obsolete and
  unspecified.
- Presets: `ASCII85` is the §3.13.3 / ISO 32000-1 §7.4.3 filter (the
  encoder writes `~>` and breaks lines at 80, the decoder requires `~>` and
  does not recognise `<~`, which is §3.2.2 string syntax and absent from PDF
  streams); `ADOBE` is the §3.2.2 string (`<~ … ~>`, 80 columns);
  `ASCII85_BARE` is the groups alone, for embedding.
- **Stopping a stream at `~>` and handing the rest to another consumer**
  (the PostScript filter behaviour). The decoders follow the strict default
  of this crate (only white space may follow `~>`). See open questions.

## Public API

```text
utilify_base85
├── encode(&[u8]) -> String                      (alloc; Ascii85)
├── decode(impl AsRef<[u8]>) -> Result<Vec<u8>>  (alloc; Ascii85)
├── Alphabet          ASCII85 / Z85 / RFC1924 consts, const fn new, FromStr,
│                     symbols(), as_str(), value(), contains(), Display
├── Options           presets ASCII85 (PLRM filter: `~>`, ≤80 cols), ADOBE
│                     (`<~ ~>` strings, ≤80 cols), ASCII85_BARE, BTOA, Z85,
│                     Z85_PADDED, RFC1924
│   ├── builder (const fn): alphabet, zero_group, space_group, partial,
│   │   delimiters, ignore_whitespace, skip_invalid, line_width
│   ├── getters: get_alphabet, get_zero_group, … get_line_width
│   ├── validate()
│   ├── encode / encode_into (alloc), encode_to_slice   (core)
│   ├── display(&[u8]) -> Result<Base85Display>  (core; `write!` into any fmt::Write)
│   ├── decode / decode_into (alloc), decode_to_slice    (core)
│   ├── encoded_len(&[u8]) exact, max_encoded_len(usize)
│   └── decoded_len(input) exact, max_decoded_len(usize)
├── Delimiters        None / End (filter EOD) / Optional / Required
├── Base85Display<'a> Display wrapper
├── Error, ErrorKind, Result<T, E = Error>
├── EncoderWriter<W: Write>, DecoderReader<R: Read>          (std)
├── tokio::{EncoderWriter, DecoderReader}                    (tokio)
├── futures::{EncoderWriter, DecoderReader}                  (futures-io)
├── serde::{serialize_with, deserialize_with,
│           ascii85, adobe, btoa, z85, z85_padded, rfc1924
│           (each with serialize/deserialize and an `option` submodule)}
├── rfc1924::{encode (alloc), encode_to_array, decode}       (core)
├── UnicodeAlphabet   any 85 distinct chars; ASCII85 / Z85 / RFC1924 consts,
│                     const fn new, from_ascii, FromStr, value(), to_ascii()
├── UnicodeOptions    new(alphabet), zero_group(Option<char>), partial,
│                     ignore_whitespace, skip_invalid, validate(); encode /
│                     encode_into (alloc), display, encoded_len (UTF-8 bytes);
│                     decode / decode_into (alloc), decode_to_slice,
│                     decoded_len, max_* (core)
└── UnicodeDisplay<'a> Display wrapper
```

Internals: one sans-I/O encoder state machine (`EncState`: pending partial
group, column for line breaking, byte count for the strict Z85 length rule)
and one decoder state machine (`DecState`: start / `<` look-ahead / body /
`~` look-ahead / after-EOD phases, group accumulator, position). Every entry
point (slices, `Vec`, `fmt::Write`, `Display`, sync and async streams,
serde) drives these two, so all of them accept the same inputs and report
the same error at the same position. Decoding is a single pass: the first
problem in input order is reported.

The stream adapters share two buffering cores (`stream::EncodeBuffer`,
`stream::DecodeBuffer`); the sync, tokio and futures adapters are thin
wrappers that only differ in how they move bytes. Async adapters require
`Unpin` inner streams (use `Box::pin` otherwise), never spawn tasks and do
not depend on a runtime.

Extension points: custom `Alphabet`s and shorthand characters.

Unicode alphabets are a separate codec (`unicode.rs`) rather than a
generalisation of `Alphabet`: the byte codec, its streams and serde helpers
keep their ASCII table lookup and `&[u8]` input untouched, and the Unicode
codec only needs `&str` ↔ bytes. It shares the decoder sinks (staged `Vec`,
slice, count) and the PLRM group arithmetic, and has no delimiters, space
shorthand, line breaking or streams (none is specified for non-ASCII text;
an ASCII `UnicodeAlphabet` converts with `to_ascii()`). Lookup is a 128-entry
table for ASCII symbols and a binary search over the 85 sorted symbols
otherwise. Errors report `position()` as the byte offset in the `&str` and
`char_index()` as the index in `char`s.

### Errors

`Error` is a small `Copy` struct: `kind() -> ErrorKind` (`#[non_exhaustive]`,
`Copy`, with payloads such as the offending byte or `char`), `position() ->
Option<u64>` (byte offset into the input or stream; `None` for option and
alphabet errors) and `char_index() -> Option<u64>` (only for
`UnicodeOptions` decoding errors). `Display`, `core::error::Error`, `Clone`, `Copy`,
`PartialEq`, `Eq`, `Hash`, `Send + Sync + 'static`.

The stream adapters implement `std::io::Read` / `Write` (and the async
traits), so they return `std::io::Error`; codec errors travel inside it
(`ErrorKind::InvalidData`, or `InvalidInput` for option / length errors)
and are recovered with `Error::try_from(io_error)` or `get_ref()`.
`From<Error> for std::io::Error` is provided. No crate API returns the
crate `Error` while also doing I/O, so `Error` never wraps an `io::Error`
and stays `Copy`.

The serde `ser::Error` / `de::Error` traits are for data formats; this is a
byte encoding, so the helpers convert `Error` with `Error::custom`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `std::io` adapters, `From<Error> for io::Error` |
| `alloc` | via `std` | `String` / `Vec` APIs |
| `serde` | no | `serde` helper modules (needs `alloc`) |
| `tokio` | no | `tokio::{EncoderWriter, DecoderReader}` (needs `std`) |
| `futures-io` | no | `futures::{EncoderWriter, DecoderReader}` (needs `std`) |

Omitted standard features:

- `serde_json`: there is no value type to convert.
- `tokio-util`: base-85 does not frame messages; a `Decoder` would have to
  invent a framing (newline? `~>`?). Users can combine `tokio_util`'s
  `LinesCodec` with `Options::decode`.
- `bytes`: the `_into` APIs already append to caller buffers with no extra
  copy; `BytesMut` derefs to `&mut [u8]` for `encode_to_slice` /
  `decode_to_slice`.

`no_std`: with no features, everything that writes into caller memory
works (`encode_to_slice`, `display`, `decode_to_slice`,
the length functions, `rfc1924::{encode_to_array, decode}`), and
`core::error::Error` is implemented. `alloc` adds the owned APIs.

Dependencies: only the optional workspace entries `serde`, `tokio`
(no features: the I/O traits only) and `futures-io`. Dev: `proptest`,
`serde`/`serde_json`, `tokio` (rt, macros, io-util), `futures-util`
(io and executor-free tests via `futures_util::io` + a minimal block_on
written in the test).

## I/O and async contracts

- `EncoderWriter::write` returns `Err` only before accepting any byte of
  that call (pending output is drained first; encoding into the buffer
  cannot fail).
- Finalisation (`try_finish` / `finish`, `shutdown`, `close`) runs once; a
  codec failure is stored and returned by every later call (I/O errors of
  the inner writer can be retried); writes after finalisation fail.
- Async `poll_read` reads at most 16 × 4 KiB of input that yields no output
  per poll, then calls `wake_by_ref` and returns `Pending`, keeping state.
- Async writers make at most 16 inner calls per outer poll: one budget
  (`budget.rs`) per `poll_write`, `poll_flush` or `poll_shutdown` /
  `poll_close`, shared by every drain in it and by the final inner flush or
  shutdown / close, and charged for each call (successful short writes and
  `Interrupted`, which is retried, included); then `wake_by_ref` + `Pending`
  with the rest still buffered. The `tokio` reader initialises at most
  16 KiB of the caller's `ReadBuf` per poll.
- Cancel safety: all progress lives in the adapters, so `read`, `write`,
  `flush` and `shutdown` / `close` are cancel-safe (a dropped `write` took
  none of its bytes; a repeated `shutdown` resumes draining); looping
  combinators (`read_exact`, `read_to_end`, `write_all`) are not, as usual.
  Documented in the `tokio` and `futures` module docs.

## Resource limits

Base-85 needs no configurable limits: no recursion, linear time, and

- slice / `Vec` decoding: output ≤ 4 × input (the `z` shorthand), and
  without shorthands ≤ 4/5 × input + 3; the owned decoders (and so serde)
  reserve nothing up front: output is staged in a 4 KiB local buffer and
  appended to the caller's `Vec` only as validated chunks, so an early
  error never grows the caller's buffer (checked with the workspace
  counting allocator);
- `encode_into` reserves the exact `encoded_len` and writes straight into
  the caller's `String`;
- slice encoding: output ≤ 5/4 × input + 7 (+ line breaks);
- stream adapters: O(1) memory (a fixed 1 KiB–8 KiB buffer plus one
  group), whatever the stream length; a `z`-only stream is decoded into the
  caller's buffer in bounded steps;
- serde helpers: bounded by the deserializer's string.

The 512 KiB stack test covers slices and streams.

## Migration

- `Error` enum → `Error { kind, position }` struct + `ErrorKind`.
  Positions (and the strict Z85 stream length) are `u64`, exact for
  streams beyond 4 GiB on 32-bit targets; strict Z85 stream alignment is
  decided by the pending partial group, not by a byte counter.
  `Error::InvalidByte { byte, position }` becomes
  `ErrorKind::InvalidByte { byte }` with `position() == Some(position)`.
  `NonAscii` gains the byte. `MissingStartDelimiter` /
  `MissingEndDelimiter` gain a position.
- Error precedence: decoding is single pass, so the first error in input
  order is reported (before, delimiter errors were checked before the
  body).
- `Options::decode` takes `impl AsRef<[u8]>`; `rfc1924::decode` too.
- New: `line_width`, `_into` / `_to_slice` / `_to_fmt` variants, length
  functions, `Base85Display`, streams, async, serde, `no_std`.

## Test plan

- `tests/spec.rs`: PLRM, RFC 32, RFC 1924 vectors and rules (kept, adapted
  to the new error type), line breaking.
- `tests/differential.rs`: fixtures generated by
  `tools/reference/base85/gen.py` from Python's `base64` module
  (`a85encode` with and without `adobe`, `foldspaces`, `wrapcol`;
  `b85encode`; `z85encode`) over a seeded corpus; every output is encoded
  and decoded by the crate and compared.
- `tests/streaming.rs`: `EncoderWriter` / `DecoderReader` with every
  preset, 1-byte and odd chunking, errors identical to slice decoding,
  bounded-memory `z` stream, drop behaviour.
- `tests/async_tokio.rs`, `tests/async_futures.rs`: the same over async
  streams with chunked mock readers / writers.
- `tests/serde.rs`: `serde_json` round trips for each preset module, the
  `option` variants, arrays, error messages with positions.
- `tests/properties.rs`: round trips, never-panics, slice / `_into` /
  `_to_slice` / stream agreement, `encoded_len` and `decoded_len`
  exactness, `max_*` bounds.
- `tests/api.rs`: `_into` / `_to_slice` / lengths / `Display`, line
  breaking, error order, getters, `Send + Sync`, `io::Error` conversion.
- Feature combinations: `--no-default-features`, `--features alloc`, each
  feature alone, `--all-features`, with `cargo check`, plus MSRV 1.85.
- Fuzz targets: `decode_spec`, `round_trip`, `rfc1924` (existing),
  `streaming` (adapters with fuzzer-chosen chunking agree with slices,
  for Ok and Err), `serde` (helpers through `serde_json`), `slices`
  (`_to_slice` with fuzzer-chosen output sizes), `unicode`
  (`UnicodeOptions` decoding and round trips); each ≥ 120 s.
- `tests/unicode.rs`: PLRM and RFC 32 vectors through ASCII
  `UnicodeAlphabet`s, emoji / mixed-width alphabets, byte and character
  error positions, validation errors, proptests (round trip over random
  1–4-byte alphabets, never panics, entry points agree, agreement with
  `Options` for ASCII alphabets).

## Open questions

- Should there be an opt-in "stop at `~>`" mode for `DecoderReader` (needs
  `BufRead` to avoid over-reading)? Useful for PostScript / PDF parsers.
