# utilify-base45 design

## Scope

Specification: [RFC 9285](https://www.rfc-editor.org/rfc/rfc9285), "The
Base45 Data Encoding" (August 2022). The crate covers all of it:

- Section 4: the arithmetic (two bytes `[a, b]` → `n = 256a + b` → digits
  `c, d, e` with `n = c + 45d + 2025e`, least significant first; a trailing
  byte → two digits).
- Section 4.2, Table 1: the 45-symbol alphabet.
- Sections 4.3 and 4.4: every example is a test vector.
- Section 6: strict decoding (reject characters outside the alphabet,
  triplets above 65535, the "not evenly divisible by 3" tails: a final pair
  above 255 and a dangling single symbol), every octet value including NUL.

Nothing in the RFC is out of scope. Two documented extensions go beyond it:
custom 45-symbol alphabets (any Unicode scalar values; the arithmetic is
unchanged) and `NonAlphabet::Skip`, an opt-in relaxation of the Section 6
character rule (the group checks still apply). Section 5 (QR code
alphanumeric mode) and the "further encoding" remarks of Section 6 (URL
percent-encoding of space, `%`, `+`, `/`, `:`) are outside a byte-to-text
codec: they are about the transport, not Base45 itself; the README says so.

## Public API (after)

Free functions use the RFC 9285 alphabet and strict decoding; the same
operations exist as methods on `Options` for other configurations.

| Operation | Free fn (RFC defaults) | `Options` method | Needs |
|---|---|---|---|
| encode to `String` | `encode(&[u8])` | `opts.encode(&[u8])` | `alloc` |
| append to `String` | `encode_into(&[u8], &mut String)` | `opts.encode_into(..)` | `alloc` |
| into `&mut [u8]` | `encode_to_slice(&[u8], &mut [u8]) -> Result<usize>` | same | core |
| to `fmt::Write` | `encode_to_fmt(&[u8], &mut W)` | same | core |
| lazy `Display` | `display(&[u8]) -> Base45Display` | `opts.display(..)` | core |
| decode to `Vec` | `decode(impl AsRef<[u8]>)` | `opts.decode(..)` | `alloc` |
| append to `Vec` | `decode_into(&[u8], &mut Vec<u8>) -> Result<usize>` | same | `alloc` |
| into `&mut [u8]` | `decode_to_slice(&[u8], &mut [u8]) -> Result<usize>` | same | core |
| sizes | `encoded_len(n) -> Option<usize>`, `decoded_len_estimate(n)` | `opts.encoded_byte_len(&[u8])` | core |

- `Alphabet` (`Copy`, `const fn new(&str)`, `const fn from_symbols`,
  `Alphabet::RFC9285`, `Display`/`FromStr`): custom alphabets can be
  `const`. This is the extension point the format has.
- `Options` (`Copy`, `Default`, `const fn` setters, preset
  `Options::RFC9285`), `NonAlphabet::{Reject, Skip}`.
- Streaming (`std`): `EncoderWriter<W: Write>` (`new`, `with_options`,
  `finish(&mut self) -> io::Result<W>`, best-effort finish on drop,
  `get_ref`/`get_mut`), `DecoderReader<R: Read>` (`new`, `with_options`,
  `get_ref`/`get_mut`/`into_inner`). Fixed internal buffers: bounded memory
  for any stream length.
- Async: `utilify_base45::tokio::{EncoderWriter, DecoderReader}` over
  `tokio::io::{AsyncWrite, AsyncRead}` and
  `utilify_base45::futures_io::{EncoderWriter, DecoderReader}` over
  `futures_io::{AsyncWrite, AsyncRead}`. Same names, options, buffers and
  error positions as the sync adapters; the encoder is finished by
  `shutdown` / `close`. Inner types must be `Unpin` (no `unsafe` and no
  pin-projection dependency; `Box::pin` covers the rest). No tasks are
  spawned.
- `utilify_base45::serde`: `serialize` / `deserialize` for
  `#[serde(with = "utilify_base45::serde")]` on any `T: AsRef<[u8]>`
  (serialize) / `T: TryFrom<Vec<u8>>` (deserialize, so `Vec<u8>`,
  `[u8; N]`, `Box<[u8]>` work), and `utilify_base45::serde::option` for
  `Option<T>`. The deserializer accepts strings (borrowed or owned) and byte
  strings holding the text.

One decoding engine (an incremental state machine with an incremental UTF-8
reader using maximal-subpart error recovery) serves the slice, `Vec`,
streaming and async paths, so they accept exactly the same inputs and report
exactly the same errors and positions.

### Errors

- `Error` (`Copy`, `Eq`, `Hash`, `#[non_exhaustive]` struct): `kind()`,
  `position()` (byte offset in the input / stream; for group errors, the
  group's first symbol). `ErrorKind` (`#[non_exhaustive]`):
  `InvalidCharacter { character: Option<char> }`,
  `TripletOutOfRange { value }`, `PairOutOfRange { value }`,
  `DanglingSymbol`, `OutputTooSmall`. Implements `core::error::Error`.
- `AlphabetError` stays a separate enum: it is a configuration error (from
  `Alphabet::new`), not a data error, and has no position.
- I/O: the adapters implement `Read` / `Write` / `AsyncRead` /
  `AsyncWrite`, so they must return `std::io::Error`. Decoding errors are
  returned as `io::Error` of kind `InvalidData` whose inner error is the
  crate's `Error` (`get_ref()` / `into_inner()` + `downcast`); I/O errors of
  the inner reader / writer pass through unchanged. `From<Error> for
  io::Error` is provided. A separate I/O error type would only re-wrap
  `io::Error` and not fit the traits.
- Retry semantics: decoding (codec) errors are sticky, including those
  found at the end of the input. Encoding cannot fail, so encoder errors
  always come from the wrapped writer; like `BufWriter`, `write` / `flush` /
  `finish` / `shutdown` / `close` may be retried: buffered output is kept,
  the retry writes all of it (and re-calls the inner `shutdown` / `close`),
  and `Ok` means every byte was accepted. Tests use one-shot-failing sinks
  at every write position.
- `decode_into` validates in an allocation-free first pass and then grows
  `out` once by the exact length, so on error the `Vec` is unchanged
  (length, contents and capacity). `decode_to_slice` leaves `out`
  unspecified on error (documented).
- `serde`: errors go through `D::Error::custom` with the crate's `Display`
  text (which includes the position). The crate is not a serde data format,
  so it does not implement `serde::de::Error`.
- `type Result<T, E = Error>`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `EncoderWriter`, `DecoderReader`, `From<Error> for io::Error` |
| `alloc` | via `std` | `String` / `Vec` APIs |
| `serde` | no | `serde` helper module (implies `alloc`) |
| `tokio` | no | `tokio` module (implies `std`) |
| `futures-io` | no | `futures_io` module (implies `std`) |

Omitted standard features: `serde_json` (no value type), `tokio-util`
(Base45 is not framed: there are no message boundaries to split a stream
into; `DecoderReader` covers streaming), `bytes` (the slice APIs already
write into any `&mut [u8]`, including `BytesMut` spare capacity; nothing
would save a copy).

`no_std`: the crate is `#![no_std]`; the slice, `fmt` and `Display` APIs
need only `core`; `alloc` adds the owned APIs.

Dependencies: none by default. Optional: `serde`, `tokio`, `futures-io`
(workspace entries). Dev: `proptest`, `serde` (derive), `serde_json`,
`tokio` (rt, macros, io-util), `tokio-test`, `futures-util`, and the
workspace's test-only `utilify-alloc-counter` (allocation regression test).

## Resource limits

Base45 has no nesting and no length fields, so there is nothing to bound
beyond the input itself:

- Slice and streaming decoders make a single linear pass; the owned decoders
  make two (validate and count, then decode). Output is at most 2/3 of the input
  length (`decoded_len_estimate`). Reservations follow validated work: the
  owned decoders (`decode`, `decode_into`, serde) first validate the whole
  input without allocating, then reserve exactly the decoded length. Errors
  leave `out` unchanged.
- Encoders reserve once; the reservation never exceeds `isize::MAX` (kept
  from the earlier regression fix).
- Async decoders are cooperative: a `poll_read` makes at most 16 inner reads
  (12 KiB) without producing output, then wakes the task and returns
  `Pending`, keeping its state (an always-ready reader of skipped characters
  cannot hold the executor). Async encoders are cooperative too: each
  `poll_write`, `poll_flush` and `poll_shutdown` / `poll_close` has one
  budget of 16 inner calls (`budget.rs`) shared by every drain in it and by
  the inner flush or shutdown, charged for each call (successful one-byte
  writes and `Interrupted`, which is retried, included). The sync `DecoderReader` loops only while its
  inner reader returns data; `WouldBlock` and other errors are passed
  straight through, so it never spins on a non-blocking reader, and blocking
  on input that decodes to nothing is the `Read` contract.
- Streaming and async adapters use fixed buffers (768 bytes in, 512 out for
  the decoder; 1 KiB for the encoder) whatever the stream length; positions
  saturate at `usize::MAX`.
- serde: decodes the string it is given (output ≤ input).

No recursion anywhere, so stack use is constant.

## Migration (before → after)

- `Error` enum with fields → `Error` struct with `kind()` / `position()` and
  `ErrorKind` enum (same variants minus `position`, plus `OutputTooSmall`).
- `encode_with(input, &opts)` → `opts.encode(input)`;
  `decode_with(input, &opts)` → `opts.decode(input)`.
- `encode_into(input, &opts, &mut s)` → `encode_into(input, &mut s)` or
  `opts.encode_into(input, &mut s)`; `decode_into` likewise, now returning
  the number of bytes appended and truncating `out` back on error.
- `Alphabet::new` / `from_symbols` are `const fn`.
- New: slice APIs, `encode_to_fmt`, `display`, `decoded_len_estimate`,
  `encoded_byte_len`, streaming, async, serde, `no_std`.

No other workspace crate depends on utilify-base45.

## Test plan

- RFC 9285 vectors (Sections 4.2-4.4, 6) for every entry point (slice,
  `Vec`, `fmt`, `Display`, streaming with 1-byte and random chunking, async).
- Exhaustive pair and triplet checks (kept).
- Differential: fixtures from the `base45` npm package (black box,
  `tools/reference/utilify-base45/`), replayed by `tests/differential.rs`.
- Property tests: round trips for all APIs and options; stream/slice parity
  for arbitrary input and chunking (same output, same error); never panics.
- serde round trips through `serde_json` (`Vec<u8>`, `[u8; N]`, `Option`,
  borrowed and owned strings, error positions).
- tokio and futures-io tests with chunked and pending inner I/O.
- Allocation regression (`tests/alloc.rs`, `utilify-alloc-counter`): large inputs rejected at
  byte 0 or entirely skipped never allocate more than 64 KiB.
- Cooperative async: an always-ready noise reader makes a poll return
  `Pending` within the budget; decoding resumes afterwards.
- Feature checks (and `cargo doc -D warnings` for `--no-default-features`
  and `alloc`): `--no-default-features`, `alloc`, each feature alone,
  `--all-features`; MSRV 1.85 for the library.
- Fuzz targets: `decode`, `decode_options`, `round_trip` (kept), plus
  `slice` (slice APIs vs `Vec` APIs with fuzzer-chosen buffer sizes),
  `stream` (reader/writer with fuzzer-chosen chunking vs slice APIs) and
  `serde` (helper deserialization vs `decode`).
