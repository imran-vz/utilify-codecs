# utilify-base45

Base45 encoding and decoding as specified by
[RFC 9285](https://www.rfc-editor.org/rfc/rfc9285) ("The Base45 Data
Encoding", August 2022): strict by default, with positioned errors,
allocation-free slice APIs and `no_std` support, streaming `std::io` and
async adapters, `serde` helpers, and custom 45-symbol alphabets. Built for
Utilify, usable anywhere.

```rust
use utilify_base45::{decode, encode, ErrorKind};

assert_eq!(encode(b"AB"), "BB8");               // RFC 9285, Section 4.3
assert_eq!(decode("QED8WEX0")?, b"ietf!");      // RFC 9285, Section 4.4

// Strict by default: errors carry what went wrong and the byte offset.
let e = decode("GGW").unwrap_err();
assert_eq!((e.kind(), e.position()), (ErrorKind::TripletOutOfRange { value: 65536 }, 0));
assert_eq!(decode("BB8A").unwrap_err().kind(), ErrorKind::DanglingSymbol);
assert_eq!(decode("BB8\n").unwrap_err().position(), 3);
# Ok::<(), utilify_base45::Error>(())
```

## What is implemented

All of RFC 9285:

- Section 4: two bytes `[a, b]` become `n = 256a + b`, written as
  base-45 digits `c, d, e` (least significant first, `n = c + 45d + 2025e`);
  a trailing single byte becomes two digits.
- Section 4.2, Table 1: the alphabet `0`–`9`, `A`–`Z`, space,
  `$ % * + - . / :` ([`Alphabet::RFC9285`]).
- Sections 4.3 and 4.4: the examples are test vectors.
- Section 6: the decoder rejects characters outside the alphabet, triplets
  above 65535 and, as implied by Section 4, a final pair above 255 and a
  dangling single symbol (input length ≡ 1 mod 3). Any byte value, including
  NUL, round-trips.

Out of scope, as they concern the transport rather than the encoding:
Section 5 (QR code alphanumeric mode, a property of the alphabet the caller
gets for free) and the Section 6 remark that Base45 text in a URL needs
percent-encoding (use a URL crate).

Every decoder takes arbitrary bytes (`&str`, `&[u8]`, ...), never panics,
runs in linear time (slice and streaming decoders in one pass; the owned
decoders validate in a first pass, then decode into an exact reservation),
and returns [`Error`] with an [`ErrorKind`] and the
byte position (for a group error, that of the group's first symbol).

## API

Free functions use the RFC 9285 alphabet and strict decoding; the same
operations are methods on [`Options`] for other configurations.

| | Encode | Decode | Needs |
|---|---|---|---|
| owned | `encode` → `String` | `decode` → `Vec<u8>` | `alloc` |
| append | `encode_into` (`&mut String`) | `decode_into` (`&mut Vec<u8>`) | `alloc` |
| no allocation | [`encode_to_slice`], [`encode_to_fmt`], [`display`] | [`decode_to_slice`] | core |
| streaming | `EncoderWriter` (`std::io::Write`) | `DecoderReader` (`std::io::Read`) | `std` |
| async | `tokio::EncoderWriter`, `futures_io::EncoderWriter` | `tokio::DecoderReader`, `futures_io::DecoderReader` | `tokio`, `futures-io` |
| sizes | [`encoded_len`], [`Options::encoded_byte_len`] | [`decoded_len_estimate`] | core |

```rust
let mut buf = [0u8; 16];
let n = utilify_base45::encode_to_slice(b"Hello!!", &mut buf)?;
assert_eq!(&buf[..n], b"%69 VD92EX0");

let mut out = [0u8; 8];
let m = utilify_base45::decode_to_slice(&buf[..n], &mut out)?;
assert_eq!(&out[..m], b"Hello!!");

// Lazy, allocation-free formatting.
assert_eq!(format!("HC1:{}", utilify_base45::display(b"AB")), "HC1:BB8");
# Ok::<(), utilify_base45::Error>(())
```

All entry points share one incremental decoder, so slice, streaming and
async decoding accept exactly the same inputs and report the same errors at
the same positions, however the input is split.

## Options

[`Options`] has `const fn` builder methods; [`Options::RFC9285`] (the
default) is the RFC 9285 alphabet with strict decoding.

- **Custom alphabet** ([`Options::with_alphabet`]): [`Alphabet::new`] (a
  `const fn`) takes any 45 distinct Unicode characters (validated:
  [`AlphabetError::WrongLength`], [`AlphabetError::DuplicateSymbol`]). The
  symbol at index `i` stands for digit `i`, replacing Table 1 of RFC 9285;
  the arithmetic of Section 4 is unchanged, so every digit, including
  zeros, is written with the alphabet's own symbol.
- **Characters outside the alphabet** ([`Options::with_non_alphabet`]):
  [`NonAlphabet::Reject`] (default) is the Section 6 rule.
  [`NonAlphabet::Skip`] ignores them, along with invalid UTF-8, and groups
  the remaining symbols, which helps with wrapped or separated input. This
  is more lenient than the RFC; the group checks (triplet above 65535,
  final pair above 255, dangling symbol) still apply.

```rust
use utilify_base45::{Alphabet, NonAlphabet, Options};

const OPTS: Options = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
assert_eq!(OPTS.decode("%69 VD92\nEX0")?, b"Hello!!");

let lower = Alphabet::new("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRS")?;
assert_eq!(Options::RFC9285.with_alphabet(lower).encode(b"AB"), "lli");
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Streaming (`std`)

`EncoderWriter` and `DecoderReader` work in bounded memory (fixed buffers
of about 1 KiB each) for streams of any length. Call
`EncoderWriter::finish` to write the last symbols. Decoding errors come back
as `std::io::Error` of kind `InvalidData` whose inner error is [`Error`],
with the position counted from the start of the stream.

```rust
# #[cfg(feature = "std")] {
use std::io::{Read, Write};
use utilify_base45::{DecoderReader, EncoderWriter};

let mut enc = EncoderWriter::new(Vec::new());
enc.write_all(b"Hello")?;
enc.write_all(b"!!")?;
let text = enc.finish()?;
assert_eq!(text, b"%69 VD92EX0");

let mut out = Vec::new();
DecoderReader::new(&text[..]).read_to_end(&mut out)?;
assert_eq!(out, b"Hello!!");
# }
# Ok::<(), std::io::Error>(())
```

## Async (`tokio`, `futures-io`)

`utilify_base45::tokio` and `utilify_base45::futures_io` hold the same
`EncoderWriter` / `DecoderReader` over `tokio::io::{AsyncWrite, AsyncRead}`
and `futures_io::{AsyncWrite, AsyncRead}`, with the same options, buffers and
errors. Shutting down (`shutdown()` / `close()`) finishes the encoder. They
never spawn tasks; inner types must be `Unpin` (use `Box::pin` otherwise).
See `examples/tokio.rs` and `examples/futures_io.rs`.

## serde (`serde`)

```rust
# #[cfg(feature = "serde")] {
#[derive(serde::Serialize, serde::Deserialize)]
struct Ticket {
    #[serde(with = "utilify_base45::serde")]
    payload: Vec<u8>,
    #[serde(with = "utilify_base45::serde::option", default)]
    extra: Option<[u8; 4]>,
}
# }
```

Fields may be any `AsRef<[u8]>` + `TryFrom<Vec<u8>>` type (`Vec<u8>`,
`[u8; N]`, `Box<[u8]>`). Decoding is strict RFC 9285; see
`examples/serde.rs`.

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `EncoderWriter`, `DecoderReader`, `From<Error> for std::io::Error` |
| `alloc` | via `std` | `String` / `Vec` APIs |
| `serde` | no | the `serde` helper modules |
| `tokio` | no | async adapters over `tokio::io` |
| `futures-io` | no | async adapters over `futures-io` |

With `default-features = false` the crate is `no_std` and needs only
`core` for the slice, `fmt` and `Display` APIs.

## Limits

Base45 has no nesting or length fields, so there is nothing to configure:
decoding is linear and its output is at most two thirds of the input
([`decoded_len_estimate`]); encoders never reserve past `isize::MAX`; the
streaming and async adapters use fixed buffers whatever the stream length.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.
