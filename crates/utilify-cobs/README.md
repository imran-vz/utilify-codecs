# utilify-cobs

Consistent Overhead Byte Stuffing (COBS) and COBS/R for Rust: a `no_std`
encoder and strict decoder, byte-at-a-time state machines for serial links
and embedded targets, and framed streams over `std::io`, tokio, futures-io and
`tokio-util` codecs.

COBS turns any byte string into one with no `0x00` bytes, so `0x00` can mark
packet boundaries. It adds at least one byte and at most one byte per 254
bytes of input.

## Specifications

- S. Cheshire and M. Baker, "Consistent Overhead Byte Stuffing",
  IEEE/ACM Transactions on Networking, vol. 7, no. 2, April 1999.
  - §III.A, Table 1: code blocks (`0x01`–`0xFE`: `n-1` data bytes and an
    implied zero; `0xFF`: 254 data bytes with no implied zero; `0x00` not
    allowed).
  - §III.B: encoding, with the phantom zero appended to every packet and the
    optimization for packets that end with a `0xFF` block.
  - §III.C and §IV.B: overhead bounds (see [`max_encoded_len`]).
  - Appendix, Listings 1 and 2 (`StuffData` / `UnStuffData`).
- C. McQueen, "Consistent Overhead Byte Stuffing—Reduced (COBS/R)", 2010
  (`Variant::CobsR`).

Out of scope: the paper's zero-pair-elimination variant (COBS/ZPE), which is
a different wire format with no widely used implementations, and delimiters
other than `0x00` (XOR the output with your delimiter byte instead).

## Quick start

```rust
use utilify_cobs::{decode, decode_with, encode, encode_with, ErrorKind, Options};

// Cheshire & Baker, Fig. 3.
let packet = [0x45, 0x00, 0x00, 0x2C, 0x4C, 0x79, 0x00, 0x00, 0x40, 0x06, 0x4F, 0x37];
let stuffed = encode(&packet);
assert_eq!(stuffed, [0x02, 0x45, 0x01, 0x04, 0x2C, 0x4C, 0x79, 0x01, 0x05, 0x40, 0x06, 0x4F, 0x37]);
assert_eq!(decode(&stuffed).unwrap(), packet);

// Framed with a 0x00 delimiter.
let framed = Options::STANDARD.delimiter(true);
assert_eq!(encode_with(b"\x11\x00", &framed), b"\x02\x11\x01\x00");
assert_eq!(decode_with(b"\x02\x11\x01\x00", &framed).unwrap(), b"\x11\x00");

// Strict decoding reports what is wrong and where.
let err = decode(b"\x02\x11\x00\x01").unwrap_err();
assert_eq!((err.kind(), err.position()), (ErrorKind::ZeroByte, Some(2)));
let err = decode(b"\x05\x11").unwrap_err();
assert_eq!(err.kind(), ErrorKind::Truncated { code: 5, available: 1 });
assert_eq!(decode_with(b"\x05\x11", &Options::STANDARD.lenient(true)).unwrap(), b"\x11");
```

## API overview

| Need | API | Features |
|---|---|---|
| Encode / decode into a slice | `encode_to_slice`, `decode_to_slice`, `decode_in_place`, `const fn max_encoded_len` | none (`no_std`, no `alloc`) |
| Byte-at-a-time input (UART ISR) | `Decoder` (state machine), `FrameDecoder<[u8; N]>` | none |
| Encode as data arrives | `Encoder` (255-byte state, atomic sink callback; use `FrameWriter` for `std::io`) | none |
| `Vec` APIs | `encode`, `encode_with`, `encode_into`, `decode`, `decode_with`, `decode_into` | `alloc` |
| Framed `std::io` | `FrameReader<R: Read>`, `FrameWriter<W: Write>` | `std` |
| tokio | `utilify_cobs::tokio::{FrameReader, FrameWriter}` | `tokio` |
| futures-io (any runtime) | `utilify_cobs::futures_io::{FrameReader, FrameWriter}` | `futures-io` |
| `tokio_util::codec` | `CobsCodec` (`Framed`, `FramedRead`, `FramedWrite`) | `tokio-util` |
| `bytes::BufMut` | `encode_to_buf`, `decode_to_buf` | `bytes` |

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`; `FrameReader` / `FrameWriter`; `std::io::Error` conversions |
| `alloc` | via `std` | `Vec` APIs on `no_std` |
| `tokio` | no | `std`; async frame reader and writer over `tokio::io` |
| `futures-io` | no | `std`; async frame reader and writer over `futures_io` |
| `tokio-util` | no | `std`, `bytes`; `CobsCodec` |
| `bytes` | no | `alloc`; `encode_to_buf`, `decode_to_buf` |

With `default-features = false` the crate is `#![no_std]` and needs no
allocator. `core::error::Error` is implemented in every configuration.

There is no `serde` feature: COBS frames opaque bytes and has no data model.
Serialise with any serde format, then frame the bytes with `CobsCodec`,
`FrameWriter` or `encode_into`.

## Behaviour and options

Encoding adds no frame delimiter on the slice and `Vec` APIs unless you turn
on `Options::delimiter`; the frame readers, writers, `Decoder` and the codec
always use `0x00` delimiters. By default, a packet that ends with a full
254-byte block gets no trailing `0x01` block (the §III.B optimization, also
used in the Wikipedia examples). `Options::PAPER_LISTING` reproduces the
paper's Listing 1 output, which always encodes the phantom zero. Decoders
accept both forms.

| Preset | Variant | Final `0xFF` block | Decoding |
|---|---|---|---|
| `Options::STANDARD` (default) | COBS | no trailing `0x01` | strict |
| `Options::PAPER_LISTING` | COBS | trailing `0x01` (Listing 1) | strict |
| `Options::COBS_R` | COBS/R | no trailing `0x01` | strict |

The default decoder is strict. Its `Error` has a `kind()` and a
`position()` (offset into the input, or into the current frame for streams):

- `ErrorKind::ZeroByte`: a `0x00` byte inside the encoded data;
- `ErrorKind::Truncated`: the final code byte points past the end;
- `ErrorKind::Empty`: empty input, or an empty frame between two delimiters;
- `ErrorKind::MissingDelimiter`: input (or a stream) ends without the `0x00`
  delimiter;
- `ErrorKind::FrameTooLong`, `ErrorKind::OutputTooSmall`, `ErrorKind::Io`.

`Options::lenient(true)` relaxes the decoder for recovering data from
damaged or cut-off packets. The paper treats these inputs as invalid. Valid
input decodes the same either way.

| Input | Strict (default) | Lenient |
|---|---|---|
| Final code points past the end, e.g. `05 11` | `Truncated` | the bytes present (`11`), with no implied zero |
| Empty encoded input / empty frame | `Empty` | empty output / empty frame |
| Stream ends inside a frame | `MissingDelimiter` | the frame, as if delimited |
| `0x00` inside the encoded data | `ZeroByte` | `ZeroByte` |

Under `Variant::CobsR` a final code that points past the end is a valid
reduced block, so lenient decoding does not change that case.
`Options::skip_empty_frames(true)` makes streaming decoders ignore repeated
delimiters (senders often emit an extra `0x00` before each frame).
`CobsCodec` skips at most `CobsCodec::MAX_SKIPPED_EMPTY_FRAMES` (64 Ki) of
them per `decode` call and returns the next one as an empty frame, so a call
never runs on.

## Limits

| Limit | Default | Applies to |
|---|---|---|
| `Options::max_frame_len` (decoded bytes per frame) | `DEFAULT_MAX_FRAME_LEN` = 1 MiB | `Decoder`, `FrameDecoder` (also capped by its buffer), all frame readers and writers, `CobsCodec` (both directions) |
| Read buffer of frame readers | 8 KiB | `FrameReader` (sync and async) |
| Write buffer of frame writers | about 8 KiB | `FrameWriter` (sync and async): frames are encoded as they are written |
| Work per async poll | 16 inner calls, 64 KiB written, 128 KiB encoded | async `FrameReader` / `FrameWriter`, shared by every phase of the call |
| Work per codec call | one frame (`max_frame_len`), the rest of an over-long frame (as much again, or 64 KiB), 64 Ki empty frames | `CobsCodec` (at most about 3 ms with the default limit, release build) |

The slice and `Vec` APIs need no limit: their output is bounded by their
input (`max_encoded_len`, and decoded output is never longer than the
encoded input). All work is linear in the input; nothing recurses.

When a streamed frame crosses `max_frame_len`, the decoder reports
`FrameTooLong` at once and skips input up to the next delimiter, so memory
stays bounded and decoding resumes with the next frame. Every other decoding
error also affects only its own frame.

## Examples

No allocator, byte at a time (a UART receive interrupt, say):

```rust
use utilify_cobs::{FrameDecoder, Options, encode_to_slice, max_encoded_len};

const OPTS: Options = Options::STANDARD.delimiter(true);
let mut wire = [0u8; max_encoded_len(16, &OPTS)];
let n = encode_to_slice(b"\x01\x00\x02", &mut wire, &OPTS).unwrap();

let mut rx = FrameDecoder::new([0u8; 16], Options::STANDARD);
let mut frames = 0;
for &byte in &wire[..n] {
    if let Some(frame) = rx.push(byte).unwrap() {
        assert_eq!(frame, b"\x01\x00\x02");
        frames += 1;
    }
}
assert_eq!(frames, 1);
```

`std::io`:

```rust
use utilify_cobs::{FrameReader, FrameWriter, Options};

let mut writer = FrameWriter::new(Vec::new(), Options::STANDARD);
writer.write_frame(b"first").unwrap();
writer.write_frame(b"\x00second").unwrap();
let wire = writer.into_inner();

let frames: Vec<Vec<u8>> = FrameReader::new(&wire[..], Options::STANDARD)
    .collect::<Result<_, _>>()
    .unwrap();
assert_eq!(frames, [&b"first"[..], b"\x00second"]);
```

tokio (feature `tokio`; `futures_io` has the same API):

```rust
# #[cfg(feature = "tokio")]
# tokio_test::block_on(async {
use utilify_cobs::{Options, tokio::FrameReader};

let wire: &[u8] = b"\x04abc\x00";
let mut reader = FrameReader::new(wire, Options::STANDARD);
assert_eq!(reader.read_frame().await.unwrap(), Some(&b"abc"[..]));
# });
```

`tokio_util::codec` (feature `tokio-util`):

```rust
# #[cfg(feature = "tokio-util")]
# {
use bytes::BytesMut;
use tokio_util::codec::Decoder;
use utilify_cobs::{CobsCodec, Options};

let mut codec = CobsCodec::new(Options::STANDARD.max_frame_len(4096));
let mut buf = BytesMut::from(&b"\x02\x11\x01\x00\x03"[..]);
assert_eq!(&codec.decode(&mut buf).unwrap().unwrap()[..], b"\x11\x00");
assert_eq!(codec.decode(&mut buf).unwrap(), None); // waiting for more input
# }
```

`bytes` (feature `bytes`):

```rust
# #[cfg(feature = "bytes")]
# {
use bytes::BytesMut;
use utilify_cobs::{Options, encode_to_buf};

let mut out = BytesMut::new();
encode_to_buf(b"abc", &mut out, &Options::STANDARD).unwrap();
assert_eq!(&out[..], b"\x04abc");
# }
```

The `examples/` directory has runnable programs for each integration
(`cargo run --example std_io`, `embedded`, `tokio_codec --features
tokio,tokio-util`, `futures_io --features futures-io`).

## MSRV

Rust 1.85 (edition 2024) for every feature combination. No `unsafe`.

## License

MIT OR Apache-2.0.
