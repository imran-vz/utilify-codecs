# utilify-base58 design

## Scope

The crate implements **draft-msporny-base58-03** ("The Base58 Encoding
Scheme"): §2 alphabet, §3 encoding (leading zero bytes become the first
symbol; the rest is the big-endian integer in base 58), §4 decoding (strict:
any character outside the alphabet is an error), §5 test vectors.

Also covered:

- **Alphabets.** Bitcoin (§2, the default), Ripple (XRP Ledger), Flickr, and
  custom alphabets of any 58 distinct Unicode scalar values. The draft says
  other alphabets "MUST NOT" be used *with that specification*; they are
  offered because real data uses them, and the digit algorithm is identical.
- **Base58Check** (feature `check`): payload followed by the first four bytes
  of SHA-256(SHA-256(payload)), as documented on the Bitcoin wiki
  ("Base58Check encoding") and in Bitcoin Core's `base58.h` interface
  description. The payload is opaque: version bytes are the caller's data
  (Bitcoin uses one version byte, other systems use multi-byte prefixes), so
  the crate checks the checksum, not the version.

Out of scope, with reasons:

- **Address formats** (Bitcoin P2PKH, WIF, XRPL account IDs, Solana keys…):
  they are applications of Base58/Base58Check with their own version tables;
  a codec crate should not embed them.
- **Lenient decoding** (skipping whitespace or foreign characters): the draft
  defines decoding only for alphabet strings, and filtering is one line with
  `Alphabet::digit` (documented in the README).
- **True streaming / async.** See "Streaming" below.

## Public API

```text
Alphabet                      (Clone, Eq, Hash, Debug, Display, FromStr, Default)
  BITCOIN, RIPPLE, FLICKR     const presets
  new(&str), from_chars(&[char]) -> Result<Alphabet, AlphabetError>
  symbols(), digit(char), is_ascii(), max_symbol_len()
  max_encoded_len(n), max_decoded_len(n)              buffer sizing (core)
  encode_to_slice(&[u8], &mut [u8]) -> Result<usize, EncodeError>     (core)
  decode_to_slice(input, &mut [u8]) -> Result<usize, DecodeError>     (core)
  encode(&[u8]) -> String                                              (alloc)
  encode_into(&[u8], &mut String) -> usize                             (alloc)
  encode_to_fmt(&[u8], &mut impl fmt::Write) -> fmt::Result            (alloc)
  display(&[u8]) -> Base58Display<'_>                                  (alloc)
  decode(input) -> Result<Vec<u8>, DecodeError>                        (alloc)
  decode_into(input, &mut Vec<u8>) -> Result<usize, DecodeError>       (alloc)
  encode_to_writer(&[u8], impl io::Write) -> Result<usize, IoError>    (std)
  decode_to_writer(input, impl io::Write) -> Result<usize, IoError>    (std)
  encode_from_reader(impl io::Read, Limits) -> Result<String, IoError> (std)
  decode_from_reader(impl io::Read, Limits) -> Result<Vec<u8>, IoError>(std)
  encode_check / encode_check_into / encode_check_to_slice             (check)
  decode_check / decode_check_into / decode_check_to_slice             (check)
  max_encoded_check_len(n)                                             (check)
  TryFrom<&str>, TryFrom<&[char]>
CHECKSUM_LEN                     (check) = 4

encode, encode_into, encode_to_slice, decode, decode_into, decode_to_slice,
display                          Bitcoin-alphabet shortcuts at the crate root
encode_check, decode_check       (check) Bitcoin-alphabet shortcuts

Limits                           #[non_exhaustive], Copy, Default
  DEFAULT (max_input_len = 1 MiB), new(), with_max_input_len(n) (const fn),
  max_input_len()

Base58Display<'a>                Display wrapper, no intermediate String

DecodeError  { kind() -> DecodeErrorKind, index(), byte_offset() }
EncodeError  { kind() -> EncodeErrorKind, byte_offset() }
AlphabetError{ kind() -> AlphabetErrorKind, index() }
IoError      { kind() -> IoErrorKind, decode_error(), encode_error(),
               io_error(), into_io_error() }                           (std)
Result<T, E = DecodeError>

serde::{serialize, deserialize, serialize_with_alphabet,
        deserialize_with_alphabet, option::{serialize, deserialize}}   (serde)
serde::check::{same shape}                                     (serde + check)
```

`input` parameters are `impl AsRef<[u8]>` (a `&str`, `String` or raw bytes;
non-UTF-8 bytes are a positioned `InvalidUtf8` error).

**Extension point:** custom alphabets (`Alphabet::new`), which every API
accepts. The serde helpers take an alphabet through the `*_with_alphabet`
functions, so a three-line `with` module covers Ripple or any custom
alphabet.

### Errors

One error type per direction (`DecodeError`, `EncodeError`), one for alphabet
construction, and `IoError` for the `std::io` functions. Each is a struct
with a `kind()` accessor returning a `#[non_exhaustive]`, `Copy` kind enum,
plus positions:

- `DecodeErrorKind::InvalidCharacter { character }`: `index()` (characters)
  and `byte_offset()` (bytes) of the character.
- `InvalidUtf8`: both positions of the first invalid sequence.
- `InputTooLong { limit }`: `byte_offset() == Some(limit)`.
- `BufferTooSmall` (`_to_slice`): no position; size buffers with
  `max_decoded_len`.
- `MissingChecksum { len }`, `ChecksumMismatch { expected, found }`
  (`check`): no position (the checksum covers the whole input).

All are `Clone + PartialEq + Eq + Send + Sync + 'static` and implement
`core::error::Error` (stable since 1.81, below the 1.85 MSRV) in every
build. `IoError` keeps the `std::io::Error` as `source()` and converts into
`std::io::Error` (`InvalidData` for decode/limit errors). Breaking change from
the enum-based errors: positions are accessors, matching uses `kind()`.

## Feature flags

| Feature | Default | Effect |
|---|---|---|
| `std` | yes | `std::io` functions, `IoError`, `From<…> for std::io::Error`. Implies `alloc`. |
| `alloc` | via `std` | `String`/`Vec` APIs, `Display` wrapper, the sub-quadratic conversion (`num-bigint`). |
| `serde` | no | `#[serde(with = "utilify_base58::serde")]` helpers. Implies `alloc`. |
| `check` | no | Base58Check (double SHA-256 checksum) via `sha2`. Works without `alloc` (`_to_slice`). |

With no features the crate is `#![no_std]` without `alloc`: alphabets and the
`encode_to_slice` / `decode_to_slice`, which then never allocate (in-place,
quadratic schoolbook conversion). With `alloc`, `_to_slice` is
allocation-free only up to 256 input bytes.

Standard integrations left out:

- `serde_json`: there is no value type; JSON is reached through `serde`.
- `tokio`, `futures-io`: Base58 is one big integer. No output symbol is known
  until the whole input has been read (the most significant digit depends on
  every input byte), so there is no streaming encoder or decoder, only
  "read everything, convert, write everything". The conversion is
  CPU-bound and superlinear (about 0.9 s per MiB to encode in release
  builds), so an async wrapper would block the executor while looking
  non-blocking. Async callers should `read_to_end` with a `take(limit)` and
  convert in `spawn_blocking` (example in the README). The sync `Read`/`Write`
  functions are offered as documented whole-input conveniences with a limit.
- `tokio-util`: Base58 has no framing.
- `bytes`: `encode_into`/`decode_into`/`_to_slice` already write into caller
  buffers; `BufMut` would not remove a copy.

## Dependencies

- `num-bigint` 0.5 (optional, `alloc`; `default-features = false`, no_std):
  sub-quadratic radix conversion. Unchanged from before; rust-num project,
  hundreds of millions of downloads.
- `sha2` 0.10 (optional, `check`; `default-features = false`, no_std):
  RustCrypto's SHA-256, the de facto standard implementation (hundreds of
  millions of downloads, maintained). 0.10 rather than 0.11 because 0.11
  requires Rust 1.88, above the MSRV.
- `serde` (workspace, optional).

Dev: `proptest`, `serde_json`, `serde` (derive).

## Algorithms and resource limits

- Allocating APIs: digits-to-bytes by a balanced product tree, bytes-to-digits
  by `num-bigint` radix conversion; short inputs use a schoolbook loop.
  Memory is linear in the input; no recursion (stack-safe on 512 KiB).
- `_to_slice`: the result is built in place inside the caller's buffer
  (encode: base-58 digits accumulate at the tail, then symbols are written
  left to right, which never overtakes unread digits because every symbol is
  at least one byte; decode: base-256 bytes accumulate at the tail, then move
  to the front). No allocation for inputs up to 256 bytes, or at any size
  without `alloc`; with `alloc`, longer inputs use the sub-quadratic path with
  temporary allocations, so the cost never becomes quadratic by accident.
- **Limits.** Slice/`&str` APIs take input that is already in the caller's
  memory; output is at most `max_encoded_len`/`max_decoded_len`, so they
  carry no limit (callers decoding untrusted text cheaply check `len()`
  first; documented with timings). Every API that *acquires* input applies
  `Limits::max_input_len` (finite default 1 MiB, about 0.4 s to decode):
  `*_from_reader` (reads at most `limit + 1` bytes, never buffers more) and
  serde deserialisation (`Limits::DEFAULT`, or explicit limits via
  `deserialize_with_alphabet`).

## Migration

| Before | After |
|---|---|
| `DecodeError::InvalidCharacter { character, index, byte_offset }` | `e.kind() == DecodeErrorKind::InvalidCharacter { character }`, `e.index()`, `e.byte_offset()` |
| `DecodeError::InvalidUtf8 { byte_offset }` | `DecodeErrorKind::InvalidUtf8`, `e.byte_offset()` |
| `AlphabetError::WrongLength { length }` / `DuplicateSymbol {..}` | `e.kind()` returns `AlphabetErrorKind::…` with the same fields |
| `encode`, `decode`, `Alphabet::*` | unchanged signatures |

## Test plan

- §5 vectors and §2 table through every entry point (`encode`, `_into`,
  `_to_slice`, `display`, `encode_to_fmt`, writers, readers).
- Bitcoin Core `base58_encode_decode.json` through every entry point.
- Base58Check: known addresses/keys (Bitcoin genesis address, WIF example,
  XRPL ACCOUNT_ZERO/ACCOUNT_ONE), corrupted checksums, short inputs.
- Differential fixtures from `bs58`/`bs58check`/`base-x` (npm, black box,
  `tools/reference/base58/`), Bitcoin, Ripple and Flickr alphabets.
- Property tests: round trips; in-place `_to_slice` equals the allocating
  path in both directions and every buffer size around the exact length;
  decode never panics; canonical re-encoding.
- serde: `Vec<u8>`, `[u8; N]`, `Option`, custom alphabet, limit, errors, via
  `serde_json`.
- I/O: chunked readers, limit boundary (`limit` ok, `limit + 1` rejected),
  failing writers/readers, error conversion and `source()`.
- Large inputs and a 512 KiB stack run.
- Feature combinations: none, `alloc`, `std`, `serde`, `check`, all; MSRV
  1.85 for none and all.
- Fuzz: `decode`, `round_trip`, `slice` (in-place vs allocating), `check`,
  `serde`, `io`, each at least 120 s.
