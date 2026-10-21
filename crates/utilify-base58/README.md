# utilify-base58

Base58 and Base58Check encoding for Rust, following
[draft-msporny-base58-03](https://datatracker.ietf.org/doc/html/draft-msporny-base58-03):

- leading-zero preservation (each leading `0x00` byte is the first symbol
  of the alphabet, and back);
- alphabet presets ([`Alphabet::BITCOIN`], [`Alphabet::RIPPLE`],
  [`Alphabet::FLICKR`]) and custom alphabets of any 58 distinct Unicode
  characters;
- strict decoding: no whitespace skipping, and errors that name the offending
  character and its position (in characters and in bytes);
- `_to_slice` APIs that write into the caller's buffer (allocation-free up
  to 256 input bytes, or at any size without `alloc`) and a `no_std` build
  (with or without `alloc`);
- Base58Check (double SHA-256 checksum, feature `check`);
- serde helpers for `#[serde(with = "utilify_base58::serde")]`;
- sub-quadratic conversion for large inputs.

## Quick start

```rust
# #[cfg(feature = "alloc")] {
use utilify_base58::{decode, encode, Alphabet, DecodeErrorKind};

assert_eq!(encode(b"Hello World!"), "2NEpo7TZRRrLZSi2U");
assert_eq!(decode("11233QC4")?, [0x00, 0x00, 0x28, 0x7f, 0xb4, 0xcd]);

let ripple = Alphabet::RIPPLE;
assert_eq!(ripple.decode(ripple.encode(b"\0\0xrp"))?, b"\0\0xrp");

let err = decode("2NEp o7").unwrap_err();
assert_eq!(err.kind(), DecodeErrorKind::InvalidCharacter { character: ' ' });
assert_eq!((err.index(), err.byte_offset()), (Some(4), Some(4)));
# }
# Ok::<(), utilify_base58::DecodeError>(())
```

## Specifications

- [draft-msporny-base58-03](https://datatracker.ietf.org/doc/html/draft-msporny-base58-03),
  "The Base58 Encoding Scheme": §2 alphabet, §3 encoding, §4 decoding,
  §5 test vectors. Bitcoin Core's public conformance vectors
  (`src/test/data/base58_encode_decode.json`) are replayed by the test suite.
- Base58Check: Base58 of `payload || checksum`, where the checksum is the
  first four bytes of SHA-256(SHA-256(payload)) (Bitcoin wiki, "Base58Check
  encoding"; Bitcoin Core `base58.h`).

The draft says the Ripple and Flickr alphabets "MUST NOT be used" with that
specification; they are offered here because real data uses them. The
encoding algorithm is the same for every alphabet.

Out of scope: address formats built on Base58Check (Bitcoin P2PKH and WIF,
XRPL account IDs, …), which have their own version tables. The crate treats
the payload, version bytes included, as opaque data.

## API at a glance

Every operation is a method on [`Alphabet`]; the crate-root functions are
shortcuts for the Bitcoin alphabet.

| Operation | Encode | Decode | Needs |
|---|---|---|---|
| New `String` / `Vec` | `encode` | `decode` | `alloc` |
| Append to a buffer | `encode_into(&mut String)` | `decode_into(&mut Vec<u8>)` | `alloc` |
| Into a slice (allocation-free up to 256 input bytes, or always without `alloc`) | `encode_to_slice` | `decode_to_slice` | — |
| `core::fmt` | `encode_to_fmt`, `display` | | `alloc` |
| `std::io` | `encode_to_writer`, `encode_from_reader` | `decode_to_writer`, `decode_from_reader` | `std` |
| Base58Check | `encode_check`, `encode_check_into`, `encode_check_to_slice` | `decode_check`, `decode_check_into`, `decode_check_to_slice` | `check` |

Decoders take `impl AsRef<[u8]>`: a `&str`, a `String` or raw bytes
(non-UTF-8 input is a positioned [`DecodeErrorKind::InvalidUtf8`] error).

## Features

| Feature | Default | What it adds |
|---|---|---|
| `std` | yes | `std::io` functions and `IoError`. Implies `alloc`. |
| `alloc` | via `std` | `String`/`Vec` APIs, `Display` wrapper, sub-quadratic conversion (`num-bigint`). |
| `serde` | no | `#[serde(with = "…")]` helper modules. Implies `alloc`. |
| `check` | no | Base58Check via RustCrypto `sha2`; works without `alloc`. |

With `default-features = false` the crate is `#![no_std]` and offers the
alphabets and the `_to_slice` functions, which then never allocate.

Async (`tokio`, `futures-io`) and `tokio-util` codecs are deliberately not
offered: Base58 is one big integer, so nothing can be emitted before the
whole input is known, and the conversion is CPU-bound. See
[Streaming and async](#streaming-and-async).

## Into caller buffers

```rust
use utilify_base58::Alphabet;

let a = Alphabet::BITCOIN;
let mut text = [0u8; 64];
let n = a.encode_to_slice(b"\0\0hello", &mut text)?;
assert_eq!(&text[..n], b"11Cn8eVZg");

let mut bytes = [0u8; 64];
let m = a.decode_to_slice(&text[..n], &mut bytes)?;
assert_eq!(&bytes[..m], b"\0\0hello");
# Ok::<(), Box<dyn std::error::Error>>(())
```

Size buffers with [`Alphabet::max_encoded_len`] and
[`Alphabet::max_decoded_len`]; a too-small buffer is a `BufferTooSmall`
error, never a panic. Up to 256 input bytes (bytes to encode, or text
bytes to decode) the conversion runs in place in the output buffer and does
not allocate; it is the quadratic schoolbook algorithm, which is fast for
keys, hashes and addresses. Without the `alloc` feature this in-place path
is used at every size, so nothing ever allocates. With `alloc` enabled
(the default), longer inputs switch to the sub-quadratic big-integer
algorithm, which **allocates temporaries** (a few KiB for a few hundred
bytes) while still writing the result into your buffer.

## Base58Check (feature `check`)

```rust
# #[cfg(all(feature = "check", feature = "alloc"))] {
use utilify_base58::{decode_check, encode_check, DecodeErrorKind};

let address = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa";
let payload = decode_check(address)?;
assert_eq!(payload[0], 0x00); // version byte
assert_eq!(encode_check(&payload), address);

let err = decode_check("1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNb").unwrap_err();
assert!(matches!(err.kind(), DecodeErrorKind::ChecksumMismatch { .. }));
# }
# Ok::<(), utilify_base58::DecodeError>(())
```

## Serde (feature `serde`)

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Key {
    #[serde(with = "utilify_base58::serde")]
    public: [u8; 4],
    #[serde(with = "utilify_base58::serde::option")]
    label: Option<Vec<u8>>,
}

let json = serde_json::to_string(&Key { public: [0, 0, 0x28, 0x7f], label: None }).unwrap();
assert_eq!(json, r#"{"public":"1145k","label":null}"#);
# }
```

`utilify_base58::serde::check` (and `::check::option`) do the same with
Base58Check. Other alphabets and limits go through
`serialize_with_alphabet` / `deserialize_with_alphabet`. Deserialization
applies [`Limits::DEFAULT`]. See `examples/serde.rs`.

## Streaming and async

Base58 is not streamable: the first output symbol depends on every input
byte. The `std::io` functions are conveniences that buffer the whole input;
readers stop after [`Limits::max_input_len`] bytes (default 1 MiB):

```rust
# #[cfg(feature = "std")] {
use utilify_base58::{Alphabet, Limits};

let limits = Limits::new().with_max_input_len(4096);
let bytes = Alphabet::BITCOIN.decode_from_reader(&b"2NEpo7TZRRrLZSi2U"[..], limits)?;
assert_eq!(bytes, b"Hello World!");

let mut out = Vec::new();
Alphabet::BITCOIN.encode_to_writer(&bytes, &mut out)?;
assert_eq!(out, b"2NEpo7TZRRrLZSi2U");
# }
# Ok::<(), Box<dyn std::error::Error>>(())
```

In async code, read with a limit and convert off the executor, for example
with tokio:

```rust,ignore
use tokio::io::AsyncReadExt;

let mut text = Vec::new();
reader.take(limit as u64 + 1).read_to_end(&mut text).await?;
if text.len() > limit { /* reject */ }
let bytes = tokio::task::spawn_blocking(move || utilify_base58::decode(text)).await??;
```

## Alphabets

An [`Alphabet`] is 58 distinct Unicode scalar values; the symbol at index
`i` is digit `i`, and the first symbol also stands for each leading zero
byte. [`Alphabet::BITCOIN`] is the alphabet of draft-msporny-base58-03 §2
and the default for the crate-root functions. [`Alphabet::new`] takes the
symbols literally: no escapes, ranges or other argument syntax. A non-BMP
character such as an emoji is one symbol, and encoded output is always
valid Unicode.

## Decoding is strict

The draft (§4) defines decoding only for strings made of alphabet symbols,
so decoding rejects anything else, whitespace included, with
[`DecodeErrorKind::InvalidCharacter`]; [`DecodeError::index`] and
[`DecodeError::byte_offset`] give its character index and byte offset.

There is no option to skip foreign characters, because a lenient decoder
silently changes the meaning of malformed input, and the filter is one line
with [`Alphabet::digit`]. Filter before decoding, so leading zeros are
counted on the cleaned text:

```rust
# #[cfg(feature = "alloc")] {
use utilify_base58::Alphabet;

let a = Alphabet::BITCOIN;
let cleaned: String = "1 1Cn8 eVZg\n".chars().filter(|&c| a.digit(c).is_some()).collect();
assert_eq!(a.decode(&cleaned)?, b"\0\0hello");
# }
# Ok::<(), utilify_base58::DecodeError>(())
```

## Limits and performance

| Entry point | Limit |
|---|---|
| `*_from_reader` | `Limits::max_input_len` (default 1 MiB); at most `limit + 1` bytes are buffered |
| serde deserialization | `Limits::DEFAULT`, or explicit limits via `deserialize_with_alphabet` |
| slice / `&str` APIs | none: the input is already in memory, and the output is at most `max_encoded_len` / `max_decoded_len`. Check `len()` first for untrusted input |

Encoding uses `num-bigint`'s radix conversion; decoding builds the integer
with a balanced product tree over 10-digit leaves, so both directions avoid
the quadratic digit-by-digit loop. In release builds 100 KB encodes in about
40 ms and decodes in about 15 ms; 1 MiB takes about 0.9 s and 0.4 s. No
code path recurses. Run `cargo run --release --example bench -p utilify-base58`
for timings.

## MSRV and license

Rust 1.85 for every feature combination. Licensed under either of MIT or
Apache-2.0 at your option.

Built for [Utilify](https://github.com/imran-vz/Netwatch); usable on its own.
