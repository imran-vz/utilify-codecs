# utilify-base92

Base92 encoding and decoding, as defined by its author, Nathan Hwang
(thenoviceoof), in the [base92 README] (section DESIGN DECISIONS, cited
below as "DD ¶n" for its n-th paragraph). Strict by default, with opt-in
lenient decoding; `no_std` (with or without `alloc`), streaming
`std::io` adapters, tokio and futures-io async adapters, and `serde`
helpers.

[base92 README]: https://github.com/thenoviceoof/base92/blob/3eba90508d19a166070db0605c4adaa46cbe904e/README.md

## Quick start

```rust
use utilify_base92::{decode, encode, ErrorKind};

// README, USAGE.
assert_eq!(encode(b"hello world"), "Fc_$aOTdKnsM*k");
assert_eq!(decode("DJ8gER!")?, [0x61, 0xf2, 0x05, 0x99, 0x42]);
assert_eq!(encode(b""), "~");

let err = decode("Fc_$ aO").unwrap_err();
assert_eq!(err.kind(), ErrorKind::InvalidCharacter { byte: b' ' });
assert_eq!(err.position(), 4);
# Ok::<(), utilify_base92::Error>(())
```

## The format

From the README:

- DD ¶1, ¶3: the alphabet is the 94 printable ASCII characters minus `~`,
  `` ` `` and `"`: 91 characters, valued in ASCII order (`!` = 0, `#` = 1,
  ... `}` = 90).
- DD ¶3: `~` on its own denotes the empty string. DD ¶6: decoding the empty
  string also gives the empty string ("passing an empty string to decode
  will not cause it to barf, so it's not a requirement to use ~").
- DD ¶5: the input is taken 13 bits at a time; each 13-bit value `v`
  becomes two characters by division and modulo, and DD ¶9: "the high
  divisor product" first, so `v / 91` then `v % 91`.
- DD ¶7, ¶8: output length grows monotonically with input length; 13 bytes
  map to 16 characters.

The README does not spell out the final group, and its USAGE examples don't
pin it down either: `"hello world"` ends with 10 leftover bits and two
characters, `61 f2 05 99 42` with 1 leftover bit and one character. This
crate's rule: up to 6 leftover bits are zero-padded to 6 and become one
character (6 bits is the most one of 91 characters can carry), and 7 to 12
are zero-padded to 13 and become two. It is the shortest rule consistent
with DD ¶7 and ¶8, and it agrees with the author's Python package (`base92`
2.0.0) on every input of the crate's differential test corpus.

Strict decoding (the default) rejects:

| Input | `ErrorKind` | Position |
|---|---|---|
| a byte outside the alphabet | `InvalidCharacter { byte }` | the byte |
| `~` anywhere but as the whole input | `MisplacedEmptyMarker` | the `~` |
| a length no byte string encodes to (1, 6 or 11 characters mod 16) | `InvalidLength { length }` | end of input |
| a pair worth 8192 or more, or a final single character worth 64 or more | `GroupOutOfRange { value }` | the group |
| non-zero padding bits in the final group | `NonZeroPadding` | the final group |

Errors are reported in input order; the length and padding checks run at
the end of the input. So every non-empty byte string has exactly one
accepted encoding: if `decode(s)` returns non-empty bytes, `encode` of those
bytes gives back `s`. The empty byte string has two, `"~"` and `""`.

## Options

`Options::SPEC` is the default; `Options::LENIENT` turns on both decoding
relaxations. The `const` builder methods:

| Option | Default | Effect |
|---|---|---|
| `empty_marker(bool)` | `true` | DD ¶3's `~` for empty input. With `false`, empty input encodes to `""` and `~` is an invalid character (DD ¶6: `~` is not required). Non-empty input encodes the same either way. |
| `strict(bool)` | `true` | With `false`, decoding skips the length and padding checks: any length is accepted, and the final bits that don't fill a byte are dropped whatever their value. Invalid characters and out-of-range groups are still errors. |
| `ignore_whitespace(bool)` | `false` | With `true`, decoding skips ASCII space, `\t`, `\n`, `\x0c` and `\r` (none is in the alphabet, DD ¶1), so wrapped text and trailing newlines decode. Positions still count every byte. |

Lenient decoding returns the same bytes as strict decoding on every string
strict decoding accepts; it only accepts more.

```rust
use utilify_base92::{decode, decode_with, encode_with, ErrorKind, Options};

assert_eq!(encode_with(b"", Options::SPEC.empty_marker(false)), "");
// "D," is the encoding of "a". "D-" sets a padding bit.
assert_eq!(decode("D-").unwrap_err().kind(), ErrorKind::NonZeroPadding);
assert_eq!(decode_with("D-", Options::SPEC.strict(false))?, b"a");
assert_eq!(decode_with("D,\n", Options::SPEC.ignore_whitespace(true))?, b"a");
# Ok::<(), utilify_base92::Error>(())
```

## API

| | Encode | Decode |
|---|---|---|
| allocate (`alloc`) | `encode`, `encode_with` | `decode`, `decode_with` |
| append (`alloc`) | `encode_into(&[u8], &mut String, _)` | `decode_into(_, &mut Vec<u8>, _)` |
| caller's slice (core) | `encode_to_slice` | `decode_to_slice` |
| sizes (core) | `encoded_len` | `max_decoded_len` |
| `core::fmt` (core) | `Base92Display` | |
| `std::io` (`std`) | `EncoderWriter` | `DecoderReader` |
| tokio (`tokio`) | `tokio::EncoderWriter` | `tokio::DecoderReader` |
| futures-io (`futures-io`) | `futures_io::EncoderWriter` | `futures_io::DecoderReader` |
| serde (`serde`) | `serde::serialize` | `serde::deserialize` |

All of them run on one incremental engine, so they produce the same output
and the same errors (kind and position) for the same input, whatever the
chunking of a stream.

```rust
use std::io::{Read, Write};
use utilify_base92::{Base92Display, DecoderReader, EncoderWriter};

let mut enc = EncoderWriter::new(Vec::new());
enc.write_all(b"hello world")?;
let text = enc.finish()?; // writes the final group
assert_eq!(text, b"Fc_$aOTdKnsM*k");

let mut out = Vec::new();
DecoderReader::new(text.as_slice()).read_to_end(&mut out)?;
assert_eq!(out, b"hello world");

assert_eq!(format!("<{}>", Base92Display::new(b"a")), "<D,>");
# Ok::<(), std::io::Error>(())
```

The decoder adapters fail with `std::io::ErrorKind::InvalidData` and the
crate's `Error` as the inner error, after yielding the bytes decoded before
the error. `From<Error> for std::io::Error` is provided.

Async, with tokio (the futures-io adapters are the same, with `close`
instead of `shutdown`):

```rust
# #[cfg(feature = "tokio")]
# tokio_test::block_on(async {
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base92::tokio::{DecoderReader, EncoderWriter};

let mut enc = EncoderWriter::new(Vec::new());
enc.write_all(b"hello world").await?;
enc.shutdown().await?; // writes the final group
let text = enc.into_inner();

let mut out = Vec::new();
DecoderReader::new(text.as_slice()).read_to_end(&mut out).await?;
assert_eq!(out, b"hello world");
# Ok::<(), std::io::Error>(())
# }).unwrap();
```

serde, for byte fields as base92 strings:

```rust
# #[cfg(feature = "serde")]
# fn main() {
#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    #[serde(with = "utilify_base92::serde")]
    data: Vec<u8>,
    #[serde(with = "utilify_base92::serde::option", default)]
    extra: Option<[u8; 4]>,
}
let json = serde_json::to_string(&Record { data: b"hi".to_vec(), extra: None }).unwrap();
assert_eq!(json, r#"{"data":"Fd*","extra":null}"#);
# }
# #[cfg(not(feature = "serde"))]
# fn main() {}
```

Runnable examples: `examples/streaming.rs`, `examples/serde.rs`,
`examples/tokio.rs`, `examples/futures.rs`.

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `EncoderWriter`, `DecoderReader`, `From<Error> for std::io::Error` |
| `alloc` | via `std` | `encode*`, `decode*` returning or appending to `String` / `Vec` |
| `serde` | no | `serde` and `serde::option` helper modules (implies `alloc`) |
| `tokio` | no | `tokio::{EncoderWriter, DecoderReader}` (implies `std`) |
| `futures-io` | no | `futures_io::{EncoderWriter, DecoderReader}` (implies `std`) |

With `default-features = false` the crate is `#![no_std]` and needs no
allocator: `encode_to_slice`, `decode_to_slice`, `Base92Display`, the length
functions and the error type (`core::error::Error`) remain.

## Limits

Base92 has no nesting or length fields, so there is nothing to configure.
Everything runs in linear time without recursion. Decoding validates the
input before allocating, then reserves exactly the decoded size, so invalid
input allocates nothing and `decode_into` leaves the caller's buffer
untouched (capacity included) on error; encoding reserves the exact
`encoded_len`. Every async `poll_*` call makes at most 32 inner reads or
writes (short writes and `Interrupted` retries included) before it wakes
the task and yields, and every async method is cancel-safe (see the
`tokio` and `futures_io` module docs).

The writers' errors all come from the inner writer and can be retried, as
with `std::io::BufWriter`: a retried `finish` (or flush, shutdown, close)
writes everything still outstanding and returns `Ok` only once every byte
is written. The streaming and async adapters use two
fixed 1 KiB buffers (one for writers) whatever the stream length, and
`Base92Display` a 64-byte stack buffer.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.
