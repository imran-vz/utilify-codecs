# utilify-quoted-printable

Quoted-Printable encoding and decoding as defined by
[RFC 2045 §6.7](https://www.rfc-editor.org/rfc/rfc2045#section-6.7), plus the
"Q" encoding of [RFC 2047 §4.2](https://www.rfc-editor.org/rfc/rfc2047#section-4.2),
with a strict decoder and a lenient decoder that follows the RFC's robustness
advice. Slice functions, incremental encoders and decoders, `std::io` and
async adapters, and `serde` helpers; `no_std` with `alloc`.

```rust
use utilify_quoted_printable::{decode, decode_with, encode, DecodeOptions};

let encoded = encode("Grüße = greetings\r\n".as_bytes());
assert_eq!(encoded, "Gr=C3=BC=C3=9Fe =3D greetings\r\n");
assert_eq!(decode(encoded.as_bytes()).unwrap(), "Grüße = greetings\r\n".as_bytes());

// Strict decoding rejects what RFC 2045 calls illegal; lenient decoding
// passes it through.
assert!(decode(b"50% =off").is_err());
assert_eq!(decode_with(b"50% =off", &DecodeOptions::LENIENT).unwrap(), b"50% =off");
```

## API

| | Encode | Decode |
|---|---|---|
| Slices | `encode`, `encode_with` | `decode`, `decode_with` |
| Append to a buffer | `encode_into` | `decode_into` |
| `core::fmt::Write` | `encode_to_fmt` | |
| Incremental, no I/O | `Encoder` | `Decoder` |
| `std::io` | `EncoderWriter` (`Write`) | `DecoderReader` (`Read`) |
| tokio | `tokio::EncoderWriter` | `tokio::DecoderReader` |
| futures-io | `futures_io::EncoderWriter` | `futures_io::DecoderReader` |
| "Q" (RFC 2047) | `encode_q`, `encode_q_with`, `encode_q_into` | `decode_q`, `decode_q_into` |

All of them run the same encoder and decoder, so splitting the input into
chunks of any size never changes the output or the error: escapes, soft
line breaks, CRLF pairs and trailing white space may straddle chunks.

```rust
use std::io::{Read, Write};
use utilify_quoted_printable::{DecoderReader, EncoderWriter};

let mut writer = EncoderWriter::new(Vec::new());
writer.write_all(b"caf\xE9 au lait ")?;
writer.finish()?; // the last octet is only written now (rule 3)
let encoded = writer.into_inner();
assert_eq!(encoded, b"caf=E9 au lait=20");

let mut decoded = Vec::new();
DecoderReader::new(&encoded[..]).read_to_end(&mut decoded)?;
assert_eq!(decoded, b"caf\xE9 au lait ");
# Ok::<(), std::io::Error>(())
```

Async (feature `tokio`; `futures-io` is the same with `close` for
`shutdown`):

```rust
# #[cfg(feature = "tokio")]
# tokio_test::block_on(async {
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_quoted_printable::tokio::{DecoderReader, EncoderWriter};

let mut writer = EncoderWriter::new(Vec::new());
writer.write_all(b"a = b").await?;
writer.shutdown().await?; // finishes the encoding
let mut decoded = Vec::new();
DecoderReader::new(&writer.get_ref()[..]).read_to_end(&mut decoded).await?;
assert_eq!(decoded, b"a = b");
# Ok::<(), std::io::Error>(())
# }).unwrap();
```

serde (feature `serde`), for `#[serde(with = "…")]` on byte fields:
`utilify_quoted_printable::serde` (strict), `::serde::lenient`, `::serde::q`.
The byte helpers encode in binary mode, so CR and LF are escaped and every
byte string round-trips exactly.

```rust
# #[cfg(feature = "serde")] {
#[derive(serde::Serialize, serde::Deserialize)]
struct Part {
    #[serde(with = "utilify_quoted_printable::serde")]
    body: Vec<u8>,
}
let json = serde_json::to_string(&Part { body: b"caf\xE9".to_vec() }).unwrap();
assert_eq!(json, r#"{"body":"caf=E9"}"#);
# }
```

Runnable examples: `examples/stream.rs` (stdin to stdout), `async_tokio.rs`,
`async_futures.rs`, `serde.rs`.

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`; `EncoderWriter`, `DecoderReader`; `From<Error> for std::io::Error` |
| `alloc` | via `std` | every encoder and decoder, for `no_std` + `alloc` |
| `serde` | | `serde` helper modules |
| `tokio` | | `tokio::{EncoderWriter, DecoderReader}` |
| `futures-io` | | `futures_io::{EncoderWriter, DecoderReader}` |

Without `alloc` only the option and error types are available.

## What is implemented

**Encoder** (`EncodeOptions`), RFC 2045 §6.7:

- Rule 1: octets are written as `=XX` with uppercase hex digits.
- Rule 2: octets 33–60 and 62–126 are written literally.
- Rule 3: TAB and SPACE are literal except as the last character of a line,
  where they are encoded (`=09`, `=20`).
- Rule 4: in `Mode::Text` (default), CRLF and bare LF in the input become hard
  line breaks and a bare CR becomes `=0D`; in `Mode::Binary`, CR and LF are
  always encoded (`=0D=0A`), as the "WARNING TO IMPLEMENTORS" requires.
- Rule 5: soft line breaks keep every encoded line within 76 characters
  (configurable with `line_length`), counting the `=` but not the line ending.
  Lines are filled greedily and an `=XX` escape is never split.
- Output line ending: CRLF (default) or LF.

**Decoder** (`DecodeOptions`):

| Input | `Strictness::Strict` (default) | `Strictness::Lenient` |
|---|---|---|
| `=XX`, uppercase hex | octet | octet |
| `=xx`, lowercase hex (NOTE 1) | `Error::InvalidEscape` | octet |
| `=` + anything else (NOTE 2) | `Error::InvalidEscape` | `=` and the next character kept as is |
| `=` as the last input character (NOTE 3) | `Error::EqualsAtEnd` | soft line break (see below) |
| control octets, octets > 126 (NOTE 4) | `Error::InvalidCharacter` | kept as is |
| bare CR or LF (NOTE 4) | `Error::BareLineBreak` | LF ends a line; CR kept as is |
| line > 76 characters (NOTE 5) | `Error::LineTooLong` | decoded |
| trailing SPACE/TAB on a line (rule 3) | deleted | deleted |
| `=` then trailing white space then CRLF | soft line break | soft line break |

Hard line breaks decode to CRLF (default) or LF (`line_ending`).

Two choices where the RFC leaves room: for NOTE 4 the RFC says a robust
decoder "might exclude" illegal octets; the lenient decoder keeps them
instead, so no data is lost. For NOTE 3, a final `=` is treated as a soft line
break rather than kept: a MIME body part whose CRLF before the boundary
belongs to the boundary delimiter (RFC 2046 §5.1.1) ends this way when its
content has no final line break.

**Errors**: `Error` is a positioned enum (byte offset into the input or
stream) with `kind()`, `position()` and `line_column(input)`. The first error
in input order is reported; an overlong line is reported when its end is
seen, with its full length. The I/O adapters return decoding errors as
`std::io::Error`s of kind `InvalidData` that wrap the `Error`.

**"Q" encoding** (`encode_q`, `decode_q`), RFC 2047 §4.2: the
`encoded-text` only, without the `=?charset?Q?…?=` framing (see
`utilify-rfc2047` for that). `encode_q` writes SPACE as `_` and only the
characters RFC 2047 §5 (3) allows everywhere (letters, digits, `! * + - /`)
literally, with uppercase hex digits; `encode_q_with` takes a `QPlacement`
for the wider sets of §5 (1) `*text` and §5 (2) `comment`. `decode_q`
accepts lowercase hex digits in both strict and lenient mode, because RFC
2047 §4.2 rule 1 only says uppercase "should be used" (RFC 2045's
`hex-octet` requires it, so `decode` stays stricter). Strict mode rejects an
invalid `=` and any octet rule 3 does not allow literally.

**Out of scope**: MIME entity parsing (headers, multipart boundaries) and
character sets; the crate works on the octets of one body part or one
`encoded-text`.

## Limits

Everything runs in linear time without recursion. Slice outputs are at most
about three times (encode) or twice (decode) the input. The incremental
encoder holds back at most two octets; the decoder holds back at most an
unfinished escape and a run of SPACE/TAB that may be transport padding,
run-length encoded: at most 76 octets' worth in strict mode, and in lenient
mode at most `DecodeOptions::max_whitespace_segments` (default 1024)
alternations between SPACE and TAB; a run that needs more fails with
`Error::WhitespaceLimit` instead of being decoded differently. Decoders
reserve nothing up front and grow the caller's buffer only as decoded octets
need room; on error the caller's buffer is left unchanged. The I/O adapters read and encode 8 KiB at a time,
and readers return at most 64 KiB of decoded octets per read or poll (a long
white-space run is handed out in pieces of that size).

## Testing

Besides the RFC examples, property tests and fuzz targets, the decoder is
checked against valid Quoted-Printable written by an independent encoder
(mimelib 0.3.1, `tests/fixtures/mimelib_encoded.json`, generated by
`tools/reference/quoted-printable/generate.mjs`): the strict decoder must
accept every case and produce the same octets as that library's decoder.
Streaming results are checked against the slice functions for every split
point of tricky inputs and for random chunkings.

Built for Utilify.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.
