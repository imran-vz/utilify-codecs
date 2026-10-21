# utilify-base92 design

## Scope

### Specification

Base92 has no formal standard. Its definition is the author's description in
the base92 README by Nathan Hwang (thenoviceoof),
<https://github.com/thenoviceoof/base92/blob/3eba90508d19a166070db0605c4adaa46cbe904e/README.md>
(commit `3eba905`, 2025-06-03; the "DESIGN DECISIONS" text is unchanged
since 2013). The crate cites it as "README, DESIGN DECISIONS ¶n" (paragraph
`n` of that section) and "README, USAGE (C | Python)". The normative content:

| Ref | README text | Rule |
|---|---|---|
| DD ¶1 | "leave out some printable ASCII characters from the general encoding scheme: ~, \`, \"" | alphabet is `!`..`}` without `` ` `` and `"` |
| DD ¶3 | "we'll use ~ for a special denotation (an empty string) ... we end up with 91 characters" | `~` encodes empty input |
| DD ¶5 | "take 13 bits at a time and produce two output characters with them, using a division and modulo scheme similar to base85" | 13 bits -> `v / 91`, `v % 91` |
| DD ¶6 | "passing an empty string to decode will not cause it to barf, so it's not a requirement to use ~" | `""` decodes to empty |
| DD ¶7 | "output that grew in length that was nonmonotonic ... no longer the case" | length is monotonic |
| DD ¶8 | "base92 maps 13 bytes to 16 characters" | 104 bits = 8 pairs |
| DD ¶9 | "the high divisor product as the first bytes" | quotient character first |
| USAGE C | `base92encode("hello world", 11)` is `"Fc_$aOTdKnsM*k"` | vector |
| USAGE Python | `b92encode('\x61\xf2\x05\x99\x42')` is `'DJ8gER!'` | vector |

The README leaves the final partial group open; the crate's rule (≤ 6
leftover bits: one character, 6 bits; 7..12: a pair) is the shortest one that
satisfies DD ¶7 and ¶8 and both USAGE vectors, and agrees with the author's
Python package (`base92` 2.0.0 on PyPI) on every input in the differential
corpus. README text states this is the crate's choice.

### Covered

Everything the README defines: encoding, decoding, the `~` marker, and the
empty-string rule. Strict decoding (default) accepts exactly the canonical
encodings (plus `""`). Opt-in relaxations, each named for what it does:

- `strict(false)`: accepts any length and ignores padding bits (relaxes the
  canonical-form check implied by DD ¶5/¶8).
- `ignore_whitespace(true)`: skips ASCII whitespace (none is in the
  alphabet, DD ¶1), for wrapped or newline-terminated text.
- `empty_marker(false)`: no `~` (DD ¶6 says `~` is not required).

### Out of scope

- Custom alphabets: base92 is defined by one fixed alphabet (DD ¶1); a
  different alphabet is a different encoding.
- Line wrapping on encode: the README defines none.

## Public API

Private modules (`alphabet`, `options`, `error`, `engine`, `slice`,
`display`, `io`, `tokio`, `futures_io`, `serde`), re-exported at the root.

```text
// always (core)
const ALPHABET: &[u8; 91];  const EMPTY_MARKER: u8;
struct Options (Copy, Default = SPEC; const fn builders):
    SPEC, LENIENT; empty_marker, strict, ignore_whitespace + getters
const fn encoded_len(n, Options) -> Option<usize>
const fn max_decoded_len(chars) -> usize
fn encode_to_slice(&[u8], &mut [u8], Options) -> Result<usize>
fn decode_to_slice(impl AsRef<[u8]>, &mut [u8], Options) -> Result<usize>
struct Base92Display<'a> (core::fmt::Display): new, with_options
struct Error { kind(), position() } ; enum ErrorKind ; type Result
// alloc
fn encode(&[u8]) -> String ; encode_with ; encode_into(&[u8], &mut String, Options)
fn decode(impl AsRef<[u8]>) -> Result<Vec<u8>> ; decode_with ; decode_into(.., &mut Vec<u8>, ..) -> Result<usize>
// std
struct EncoderWriter<W: Write> : Write ; new, with_options, finish, get_ref, get_mut
struct DecoderReader<R: Read>  : Read  ; new, with_options, get_ref, get_mut, into_inner
impl From<Error> for std::io::Error
// tokio: tokio::{EncoderWriter, DecoderReader} over tokio AsyncWrite/AsyncRead
// futures-io: futures_io::{EncoderWriter, DecoderReader} over futures AsyncWrite/AsyncRead
// serde: serde::{serialize, deserialize}, serde::option::{serialize, deserialize}
```

One bit-level engine (`engine::Encoder`, `engine::Decoder`, both `no_std`,
fixed-size state) drives every entry point, so the slice, streaming and async
APIs give identical bytes and identical errors (same kind and position) by
construction.

Errors: one `Error` (`Copy`, `Eq`, `Hash`, `core::error::Error`) with a
`#[non_exhaustive] ErrorKind` and a `u64` byte offset (`u64` so stream
offsets cannot overflow on 32-bit targets). Errors are reported in input
order; the length and padding checks run at the end of input. The I/O
adapters must return `std::io::Error` (trait signatures); decode errors are
wrapped as `ErrorKind::InvalidData` with the `Error` as the inner error
(`get_ref().downcast_ref::<Error>()`), and the adapter stays failed
(repeats the error). serde errors use `de::Error::custom`. The crate has no
serde data format, so it does not implement `serde::de::Error` itself.

Extension points: none in the format (fixed alphabet, no tags).

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`; `EncoderWriter`, `DecoderReader`, `From<Error> for io::Error` |
| `alloc` | via `std` | `String`/`Vec` APIs |
| `serde` | no | `serde` helper modules (implies `alloc`) |
| `tokio` | no | async adapters over tokio I/O traits (implies `std`) |
| `futures-io` | no | async adapters over futures-io traits (implies `std`) |

Omitted, with reasons: `serde_json` (no value type; nothing to map),
`tokio-util` (base92 does not frame messages; the async adapters already
stream), `bytes` (`decode_into`/`encode_into` append to the caller's buffer;
a `BufMut` path would not remove a copy for an encoding this small).

`no_std`: with `--no-default-features` the crate is `#![no_std]` and needs no
allocator (slice, `Display` and length APIs). Dependencies: only the
workspace `serde`, `tokio`, `futures-io` entries, all optional.
Dev: `proptest`, `serde` (derive), `serde_json`, `tokio` (rt, macros,
io-util), `futures-util` (io), `tokio-test`.

## Resource limits

Base92 has no nesting and no length fields, so no configurable limit is
needed; every entry point is linear time with these memory bounds:

- Slice APIs: decoding first validates the whole input and counts its
  output without touching the caller's buffer, then reserves exactly that
  (never from the input length or the buffer's size); on error nothing is
  allocated and an `_into` buffer is unchanged, capacity included.
  Encoding reserves `encoded_len(input)` (exact; every input is valid).
- Async writers: inner-writer errors are retryable
  (like `BufWriter`): a retried finish / flush / shutdown / close rewrites
  everything outstanding, writes the final group, and calls the inner flush
  or close again. Encoding has no codec errors to make sticky; decoder
  (codec) errors are sticky.
- Async adapters: one budget of 32 inner calls per public `poll_*` call,
  shared by every loop in it (both finalisation drains and the inner
  flush / close included) and charged for every inner read or write
  (short or `Interrupted`); when it is spent with work left, they wake the
  task and return `Pending`, keeping all state in the adapter. Every async
  method is cancel-safe (documented per method in the module docs).
  The sync reader returns once it has output or reaches the end; every
  inner read consumes input, so it cannot spin without progress.
- `*_to_slice`: no allocation; the needed size is checked up front
  (`ErrorKind::OutputTooSmall`).
- Streaming and async adapters: one (writers) or two (readers) 1 KiB
  buffers, boxed once at construction, plus a few words of engine state,
  whatever the stream length.
- `Base92Display`: a fixed 64-byte stack buffer.
- serde: decodes the string the deserializer hands over; output is smaller
  than it.

No recursion anywhere.

## Migration

- `Error` enum -> `Error` struct with `kind()` / `position()`; variants
  move to `ErrorKind` (`InvalidLength { length }`, positions now `u64`).
- Error precedence: errors now come in input order (previously all character
  errors were reported first, and a bad length before range errors).
- New: `Options::LENIENT`, `ignore_whitespace`, `encode_into`,
  `encode_to_slice`, `decode_into`, `decode_to_slice`, `max_decoded_len`,
  `Base92Display`, I/O adapters, async adapters, serde helpers.
- `decode` and `decode_with` keep their signatures.

## Test plan

- `tests/spec.rs`: every README vector and rule, cited by paragraph; error
  kinds and positions; exhaustive canonicality on short strings.
- `tests/oracle.rs`: differential fixture from the author's Python package
  run black-box (`tools/reference/utilify-base92/gen.py`, seeded, 811
  cases); encode must match exactly, strict decode must round-trip. The
  oracle is Python rather than Node because the author's own package is
  the most authoritative reference; the generator runs it from an isolated
  venv with `python -I`.
- `tests/properties.rs`: round trips for every option combination;
  slice / `_into` / `_to_slice` / `Display` / streaming all agree with
  `encode_with` / `decode_with` (including errors) under arbitrary chunking;
  never panics.
- `tests/io.rs`, `tests/async_tokio.rs`, `tests/async_futures.rs`: adapters
  with 1-byte and short reads/writes, interrupted and failing I/O, sticky
  errors, finish on drop/shutdown.
- `tests/alloc_bound.rs`: `utilify-alloc-counter` checks that rejected,
  whitespace-only and late-failing inputs allocate from validated output.
- `tests/serde.rs`: JSON round trips for `Vec<u8>`, `[u8; N]`, `Option`,
  borrowed and owned strings, error messages.
- Feature checks: `--no-default-features`, `--features alloc`, each feature
  alone, `--all-features`; MSRV 1.85 for all of them.
- Fuzz: `decode_spec`, `decode_lenient`, `round_trip` (all slice variants),
  `streaming` (adapters vs slice API with fuzzed chunking), `serde`
  (helper vs `decode`), 120 s each.
