# utilify-base62 design

## Scope

Base62 has no standards-track specification. The crate implements Base62 as
big-integer radix conversion, defined by:

- **Positional notation** (Knuth, *TAOCP* Vol. 2, section 4.4 "Radix
  Conversion"): a digit string `d[0] … d[k-1]` in base 62 denotes
  `Σ d[i] · 62^(k-1-i)`; a byte string is a big-endian base-256 number.
- **Digit order** of the presets: GMP's `mpz_get_str` / `mpz_set_str` for
  bases 37 to 62 (`0-9A-Za-z`, GMP manual section 5.4 "Conversion
  Functions"); the inverted order `0-9a-zA-Z` is the other common one; any
  62 distinct characters can be used.
- **Leading-zero policy**, an explicit choice because the number alone loses
  leading zero bytes:
  - `Preserve` (default): one zero symbol per leading zero byte, the rule of
    Base58 (draft-msporny-base58-03, section 3); every byte string
    round-trips.
  - `Integer`: plain number conversion; leading zero bytes are dropped and a
    zero value is written as one zero symbol.
  - `FixedWidth` (new): `n` bytes always encode as exactly
    `w(n) = min { w : 62^w ≥ 256^n }` symbols, left-padded with the zero
    symbol; decoding requires a length `w(n)` for some `n` and a value below
    `256^n`. Lossless, and with an alphabet in code-point order (the GMP
    preset) the text sorts like the bytes. This is the convention of
    fixed-length Base62 identifiers such as KSUID (20 bytes ↔ 27 symbols).
- **Integers**: `u64` / `u128` values encode and decode directly (the common
  short-ID use) without allocation; under `FixedWidth` they use the widths
  of their 8- and 16-byte big-endian forms (11 and 22 symbols).

Out of scope:

- **Streaming / incremental conversion.** Every output digit depends on every
  input byte, so radix conversion cannot work in bounded memory over an
  unbounded stream. The crate offers whole-input `Read` / `Write` helpers
  that read at most the configured input limit instead.
- **Async I/O (`tokio`, `futures-io`) and `tokio-util` codecs.** With no
  streaming form, async mirrors could only buffer the whole (bounded) input
  and then run a CPU-bound, quadratic conversion on the executor thread. A
  caller who wants that writes `read_to_end` on `take(limit)` and calls
  `decode`; the crate does not encourage it with an API. Base62 has no
  framing, so a codec has nothing to frame.
- **`bytes`**: the conversion allocates its own big integer regardless, so
  `Buf` / `BufMut` would not remove a copy.
- **`serde_json`**: there is no value type.
- **Signed numbers, other bases, separators/check digits**: not part of
  Base62.

## Public API (after)

```text
Alphabet            62 symbols; GMP, INVERTED; new(&str), const from_ascii(&[u8; 62]);
                    symbols(), symbol(d), digit(c), is_ascii(), max_symbol_len();
                    Debug, Clone, PartialEq, Eq, Hash, Default, Display, FromStr, TryFrom<&str>
LeadingZeros        Preserve (default) | Integer | FixedWidth      (#[non_exhaustive])
InvalidSymbols      Reject (default) | Skip                        (#[non_exhaustive])
Options             const new(), DEFAULT, INTEGER, FIXED_WIDTH presets;
                    const with_alphabet / with_leading_zeros / with_invalid_symbols /
                    with_max_input_len; getters alphabet() …; max_encoded_len(n), max_decoded_len(n)
  integers (always) encode_u64 / encode_u128 -> EncodedInt; decode_u64 / decode_u128
  bytes (alloc)     encode, encode_into(&mut String), encode_to_slice(&mut [u8]),
                    encode_to_fmt(&mut impl fmt::Write), display(&[u8]) -> Display;
                    decode, decode_into(&mut Vec<u8>), decode_to_slice(&mut [u8])
  io (std)          encode_from_reader, encode_to_writer, decode_from_reader, decode_to_writer
EncodedInt          stack buffer: as_str(), Deref<Target = str>, AsRef<str>, Display, …
Display<'a>         lazily encodes bytes in fmt::Display (honours width / fill)
Error, ErrorKind    Error { kind, position: Option<usize> }; Result<T, E = Error>
free functions      encode, encode_into, decode, decode_into, display (alloc);
                    encode_u64, decode_u64, encode_u128, decode_u128 (always)
serde module        serialize / deserialize; serde::option; serde::u64; serde::u128;
                    serialize_with / deserialize_with taking &Options
```

Extension point: custom alphabets (`Alphabet::new`, `const Alphabet::from_ascii`)
and, for serde, `serialize_with` / `deserialize_with` so a field can use any
`Options` from a three-line wrapper module.

Errors: one `Error` for the crate, `#[non_exhaustive]`, `Copy + Clone +
PartialEq + Eq + Hash + Send + Sync + 'static`, with `kind()` (a
`#[non_exhaustive]` `ErrorKind`) and `position()` (byte offset, where one
exists). `ErrorKind`: `InvalidSymbol(char)`, `InvalidUtf8`,
`InputTooLong { limit }`, `OutputTooLong { limit }`, `InvalidLength { len }`, `Overflow`,
`BufferTooSmall { needed }`, `AlphabetLength { len }`,
`DuplicateSymbol(char)`. The I/O helpers return `std::io::Error` (the
idiom of `std::io` adapters); decoding errors become `InvalidData` with the
crate `Error` as the inner error (`From<Error> for io::Error`), so it stays
reachable through `get_ref()` + `downcast_ref` or `into_inner()`
(`io::Error::source()` forwards to the inner error's source, which is
`None`). The crate's `Error` does not
implement `serde::de::Error`: the crate is an encoding, not a serde data
format; the serde helpers report through the format's error with
`de::Error::custom` / `invalid_value`.

Error order for decoding: input limit first, then syntax (first invalid
symbol or malformed UTF-8, in input order), then length (`FixedWidth`, empty
integer), then range (`Overflow`).

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, the `Read` / `Write` helpers, `From<Error> for io::Error` |
| `alloc` | via `std` | byte-string APIs (needs `num-bigint`), `Display`, serde byte helpers |
| `serde` | no | `serde` helper module (integer helpers without `alloc`, byte helpers with it) |

Without any feature the crate is `no_std` without allocation: `Alphabet`,
`Options`, `Error` and the integer APIs. `core::error::Error` (Rust 1.81)
is implemented in every configuration.

Dependencies: `num-bigint` 0.5 (`default-features = false`; part of
rust-num, hundreds of millions of downloads, MSRV 1.60, `no_std` + `alloc`)
for the byte-string conversion, optional behind `alloc`; `serde` from the
workspace, optional.

## Resource limits

Radix conversion is quadratic in the input length, so there is one limit,
`Options::max_input_len` (default 64 KiB, about 10 ms of work;
`with_max_input_len(usize::MAX)` lifts it). It is the largest Base62 text, in
bytes, that a set of options deals in:

- every decoding entry point (bytes, integers, serde deserialisation,
  `decode_from_reader`) refuses longer input before any work, error
  `InputTooLong` at byte offset `limit`;
- the fallible encoders (`encode_to_slice`, `encode_to_writer`,
  `encode_from_reader`) refuse to produce longer text, error
  `OutputTooLong`, before touching the destination, so they never produce
  output their own decoder would reject. A lower bound from the input length
  and leading zeros rejects clearly oversized input before converting it;
  otherwise the exact length is checked after conversion (bounded work,
  since the input is at most about the limit);
- the reader helpers read at most `limit + 1` bytes, so memory is bounded
  by the limit. Raw input longer than the limit always encodes longer than
  the limit, except leading zeros under `Integer`, which are refused too.

Raw bytes and text are measured with the same limit because the limited
encoders exist to produce text for the same options' decoder. A caller that
wants to cap raw input enforces that cap on the source (for example
`reader.take(raw_limit)`) and sets one text limit,
`max_encoded_len(raw_limit)`, for both encoding and decoding, as
`examples/io_helpers.rs` does.

The infallible encoders (`encode`, `encode_into`, `encode_to_fmt`,
`Display`, serde serialisation) are not limited: the caller already holds
the bytes and the cost is documented; their text may exceed the decoder's
limit for large input. The integer APIs are constant-size. No recursion
anywhere.

Allocation follows validated work: decoding first scans the input (limit,
UTF-8, symbols) without allocating, checks the fixed-width length from the
symbol count, and only then reserves exactly the validated digit count;
output is reserved from the converted value. Oversized or invalid input
allocates nothing (checked with the workspace's counting allocator in
`tests/allocations.rs`).

`w(n)` is exact and constant-time for every `n < 2^64`: `⌊n·K⌋` with
`K = log_62(256)` is computed from a 190-bit fixed-point `K`; the
truncation error is below `2^-126`, and the continued fraction of `K` shows
no `n < 2^64` comes within `2^-66` of an integer (the closest is the
convergent denominator `5_795_314_259_739_611_067`, at about `2.138e-20`),
so the floor never crosses an integer. There is no big-integer fallback.

## Migration from the current API

- `Options::alphabet/leading_zeros/invalid_symbols(x)` setters →
  `with_alphabet/with_leading_zeros/with_invalid_symbols` (`const fn`);
  `get_alphabet()` etc. → `alphabet()` etc.
- `Error` enum (`Error::InvalidSymbol { position, symbol }`, …) → `Error`
  struct with `kind()` and `position()`; match on `ErrorKind`.
- Decoding now fails with `InputTooLong` above 64 KiB by default.
- `LeadingZeros` and `InvalidSymbols` are `#[non_exhaustive]`; new
  `LeadingZeros::FixedWidth`.
- `std` is a default feature; `--no-default-features` gives `no_std`.

## Test plan

- Spec vectors (`tests/spec_vectors.rs`): positional notation at digit
  boundaries, GMP versus inverted order, each leading-zero policy, fixed
  widths (`w(n)` table, KSUID published examples), integer APIs at `0`,
  `61`, `62`, `u64::MAX`, `u128::MAX`, errors with positions and order.
- Differential (`tests/differential.rs`): Python arbitrary-precision
  integers (`tools/base62/gen-fixtures.py`, fixed seed) for all three
  policies, `u64` / `u128` values and the exact `w(n)` table (Python
  integers for small `n`, 400-digit `decimal` logarithms for huge `n`, including every convergent denominator below `2^64` and its neighbours).
- Properties (`tests/properties.rs`, proptest): round trips per policy and
  alphabet, integer round trips, `_into` / `_to_slice` / `Display` /
  `encode_to_fmt` agree with `encode`, `max_*_len` bounds hold, sort order
  under `FixedWidth`, decode never panics.
- API tests: serde round trips (`serde_json` dev-dependency) including
  `Option`, integers, borrowed and owned strings, limits; I/O helpers with
  limits and error conversion; standard trait checks (`Send + Sync`).
- Allocations (`tests/allocations.rs`, `utilify-alloc-counter`): nothing
  allocated for oversized or invalid input; integer APIs never allocate;
  reader helpers stay near the limit.
- Doc builds with `-D warnings` and doctests in every feature
  configuration (the README is the crate doc only with `std`).
- Feature checks: `--no-default-features`, `--features alloc`, `std`,
  `serde`, `serde,alloc`, `--all-features`; clippy and MSRV 1.85 for the
  extremes.
- Fuzz targets: `decode`, `round_trip`, `alphabet` (existing, extended to
  `FixedWidth`), `integer` (u64/u128 decode and round trip), `serde`
  (deserialisation through `serde_json`), `io` (reader/writer helpers with
  small limits); 120 s each.
