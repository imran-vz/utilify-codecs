# utilify-cobs design

## Scope

Specifications:

- S. Cheshire and M. Baker, "Consistent Overhead Byte Stuffing", IEEE/ACM
  Transactions on Networking 7(2), April 1999: §III.A (code blocks, Table 1),
  §III.B (encoding, phantom zero, the final-`0xFF`-block optimization),
  §III.C / §IV.B (overhead bounds), Appendix Listings 1 and 2.
- C. McQueen, "Consistent Overhead Byte Stuffing—Reduced (COBS/R)", 2010.

Covered: encoding and decoding of both variants, the 0x00 frame delimiter
(the framing the paper is designed for, §I and §III), strict decoding by
default with documented lenient relaxations, incremental (byte-at-a-time)
encoding and decoding, framed streams over `std::io`, tokio, futures-io and
`tokio-util` codecs.

Out of scope, with reasons:

- COBS/ZPE (the paper's zero-pair-elimination variant): it is a different
  code table and wire format, not an option of COBS, and has no widely used
  implementations to interoperate with. It could be added later as a new
  `Variant` without breaking changes (`Variant` is `#[non_exhaustive]`).
  Documented in the README.
- Delimiters other than `0x00` (the "eliminate any byte value" generalisation
  of §III): it is an XOR of the output with the chosen byte, which callers can
  apply themselves. The crate stays on the paper's 0x00 form.

## Public API (all at the crate root; modules are private except the async ones)

Core (always available, `no_std`, no `alloc`):

- `Variant { Cobs, CobsR }`, `Options` (presets `STANDARD`, `COBS_R`,
  `PAPER_LISTING`; `const fn` setters `variant`, `delimiter`,
  `always_append_phantom`, `lenient`, `skip_empty_frames`, `max_frame_len`;
  getters), `DEFAULT_MAX_FRAME_LEN`.
- `const fn max_encoded_len(n, &Options)`, `const fn max_overhead(n)`,
  `const fn max_decoded_len(m)`; `encoded_len`, `decoded_len`.
- `encode_to_slice`, `decode_to_slice`, `decode_in_place`.
- `Encoder`: incremental encoder with a 255-byte block buffer.
  `push(byte, sink)`, `encode(data, sink) -> (consumed, Result)`,
  `finish(sink)`; the sink is an atomic `FnMut(&[u8]) -> Result<(), E>`
  with `E: From<Error>` (a UART block queue, a slice, a `Vec`).
- `Decoder`: byte-at-a-time state machine: `push(byte) -> Result<Event>`,
  `finish() -> Result<Event>`, `reset()`, `is_idle()`.
  `Event::{Pending, Byte(u8), FrameEnd { trailing }}`. A frame always ends at
  `0x00`; after an error the decoder skips to the next `0x00` (resynchronises).
- `FrameDecoder<B: AsMut<[u8]>>`: `Decoder` plus a caller buffer
  (`[u8; N]`, `&mut [u8]`, `Vec`): `push(byte) -> Result<Option<&[u8]>>`,
  `feed(&[u8]) -> (consumed, Option<Result<&[u8]>>)`, `finish()`.
- `Error` (struct) with `kind() -> ErrorKind` and `position() ->
  Option<usize>`; `ErrorKind` (`#[non_exhaustive]`: `Empty`, `ZeroByte`,
  `Truncated { code, available }`, `MissingDelimiter`,
  `OutputTooSmall { required, capacity }`, `FrameTooLong { limit }`, and with
  `std` `Io(std::io::ErrorKind)`); `Result<T, E = Error>`.

`alloc`: `encode`, `encode_with`, `encode_into`, `decode`, `decode_with`,
`decode_into`.

`std`: `FrameReader<R: Read>` (`read_frame() -> Result<Option<&[u8]>>`,
`read_frame_vec()`, `Iterator<Item = Result<Vec<u8>>>`),
`FrameWriter<W: Write>` (`write_frame`, `flush`, `pending`, `has_pending`), `From<Error> for io::Error`, `From<io::Error> for
Error`, `Error::source()` returns the wrapped `io::Error`.

`tokio`: `utilify_cobs::tokio::{FrameReader, FrameWriter}` over
`tokio::io::AsyncRead` / `AsyncWrite`, same names, options and limits as the
sync types (`async fn read_frame`, `read_frame_vec`, `write_frame`,
`flush`, plus `shutdown`). `futures-io`:
`utilify_cobs::futures_io::{FrameReader, FrameWriter}`, the same over
`futures_io` (with `close` in place of `shutdown`, following each
ecosystem's naming). Both use `core::future::poll_fn` only: no runtime
coupling, no spawned tasks. `read_frame` is cancel-safe (state lives in the
reader); `write_frame` keeps unsent bytes and completes them first on the
next call or flush, so a cancelled write never leaves a torn frame behind.
Writers encode as they write, 8 KiB of payload at a time into a reused
buffer, never a whole frame: the caller's payload slice is read as the sink
accepts output. When the call that lent the slice ends before the frame is
done (I/O error part-way, or a dropped future), a guard copies the
unencoded rest (at most `max_frame_len` bytes, the only copy) into the
writer, and later calls finish the frame from it.

`tokio-util`: `CobsCodec` implementing `Decoder<Item = BytesMut>` (in-place
decode of the split-off frame: no copy) and `Encoder<T: AsRef<[u8]>>`. It
is frame-only already (it yields the raw decoded bytes of each frame and
nothing more), so no separate frame-only codec is needed.

`bytes`: `encode_to_buf(&[u8], &mut impl BufMut, &Options)` and
`decode_to_buf`, which write straight into a `BufMut` (checked against
`remaining_mut`, so a fixed `&mut [u8]` never panics).

Extension points: COBS has none in the specification (no tags, no alphabets).
The sink-based `Encoder` and the event-based `Decoder` are the hooks for
custom transports.

### Omitted standard integrations

- `serde` / `serde_json`: COBS frames opaque bytes and has no data model. A
  `#[serde(with)]` helper would turn one byte string into another, which no
  format needs; serde users frame their serialised bytes with `CobsCodec`,
  `FrameWriter` or `encode_into`. Leaving it out keeps the dependency tree
  empty by default.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `std::io` framing, `io::Error` conversions |
| `alloc` | via `std` | `Vec` APIs |
| `tokio` | no | `std`, `tokio::{FrameReader, FrameWriter}` (`tokio`, no features) |
| `futures-io` | no | `std`, `futures_io::{FrameReader, FrameWriter}` |
| `tokio-util` | no | `std`, `bytes`, `CobsCodec` (`tokio-util/codec`) |
| `bytes` | no | `alloc`, `encode_to_buf`, `decode_to_buf` |

`no_std` story: `#![no_std]`; the core works with neither `std` nor `alloc`
(slice, in-place, incremental). `core::error::Error` is implemented in every
configuration. Dependencies: only the workspace entries, all optional.

## Resource limits

- Slice, in-place and `Vec` APIs: output is bounded by the input
  (`max_encoded_len`, `decoded ≤ encoded`), linear time, no recursion. No
  limit needed or applied; the caller already holds the input.
- `Options::max_frame_len` (default `DEFAULT_MAX_FRAME_LEN` = 1 MiB, saturated
  on 16-bit targets) caps the *decoded* length of a frame in every streaming
  and framing entry point: `Decoder`, `FrameDecoder` (also capped by its
  buffer), `FrameReader` (both), `FrameWriter` (both, rejects longer
  payloads), `CobsCodec` (both directions). Over-long input frames give
  `FrameTooLong` as soon as the limit is crossed; the decoder then discards
  up to the next delimiter, so memory never exceeds the limit (the codec
  holds at most `limit + limit / 254 + 2` encoded bytes).
- `CobsCodec` (synchronous by `tokio_util`'s contract) does one frame per
  call, bounded: the delimiter search covers only the window `W` (the
  shortest body that cannot decode within the limit, about `limit * 255 /
  254 + 2`); without a delimiter there it reports `FrameTooLong`, drops the
  window and discards up to the delimiter at most `max(W, 64 KiB)` more
  bytes per call
  (reporting the error again, position `None`, if more of the frame is
  buffered, so the call returns and no input waits behind an `Ok(None)`).
  `skip_empty_frames` skips at most `MAX_SKIPPED_EMPTY_FRAMES` = 64 Ki
  delimiters per call (one bulk scan) and then returns the next empty frame
  instead (again so that `decode_eof` never has to stop with input left).
  `encode` does one payload of at most the limit, and refuses longer ones,
  so it never emits a frame its decoder rejects. Measured (release, Apple
  M4 Pro): a full 1 MiB frame 1.1 ms per call; worst mixed call (window
  of an over-long frame + 64 Ki delimiters + a 1 MiB frame) 1–3 ms across
  runs; an 8 MiB limit takes about 10 ms per frame. Before the change, one call
  skipping 8 MiB of delimiters took 54 ms.
- Read buffers are fixed at 8 KiB; the `Encoder` holds 255 bytes.

## Library-standard §3 rules

- Reserve from validated work: `decode_into` / `decode_with` run
  `decoded_len` first and reserve exactly the decoded size; invalid input
  allocates nothing and leaves the caller's `Vec` (length and capacity)
  unchanged. Encoding reserves `max_encoded_len(n)`: every input is valid,
  and the output is at least `n` bytes (COBS/R can produce exactly `n`) and
  at most `max_encoded_len(n)`, so the reservation is tight.
  `tests/alloc.rs` checks this with the shared counting allocator.
- I/O contracts: `write_frame` returning `Err` accepted nothing (a frame
  none of which was sent is dropped); a frame partly sent is accepted,
  `Ok` is returned and the error is reported by the next call. `flush`,
  async `shutdown` / `close` only fail on wrapped-writer errors and are
  retryable: the retry redoes all outstanding work. Data errors are
  terminal until `reset`: `Decoder::finish` (and `FrameDecoder::finish`)
  keep returning their error, as do `push`/`feed` afterwards; the
  `Encoder`'s `FrameTooLong` is terminal for the frame (`finish` never
  completes a truncated frame). `FrameReader` reports a cut-off final frame
  once and then reads as at end of input (an iterator ends).
- `Encoder` sinks must be atomic (`Err` = nothing accepted); with that,
  `push` fails without consuming its byte, `encode` returns the count
  consumed and `finish` resumes where it failed. `Write::write_all` is not
  atomic; I/O users are pointed to `FrameWriter`. The `Encoder` checks
  `max_frame_len` before writing, so it never emits a frame its `Decoder`
  would reject. The sink error type must be `From<Error>`.
- Cooperative async: each public async method (`read_frame`,
  `write_frame`, `flush`, `shutdown` / `close`) is a single `poll_fn` whose
  every poll creates one `Budget` (16 inner calls, 64 KiB written, 128 KiB
  of payload encoded) and threads it through all phases: draining an
  earlier frame, writing the new one, flushing, shutting down. Every inner
  call is charged, successful or `Interrupted`, no write is offered more
  than the remaining byte allowance, and each 8 KiB encoding piece is
  charged to the encode allowance. When the budget is spent the task is
  woken and `Pending` returned; all progress lives in the reader / writer
  state. The only allocation is the 8.5 KiB write buffer (once per writer)
  and, when a write is cut short, the copy of the frame's unencoded rest.
  Measured (release): first poll of an 8 MiB frame into a pending sink
  0.004 ms and 8.5 KiB allocated (was 5.4 ms and 8.4 MB). The codec's
  per-call bounds are under "Resource limits". `tests/async_budget.rs` and
  `tests/bounds.rs` cover both integrations and the codec.

## Migration from 0.1 draft API

- `Error` was an enum with fields; it is now a struct: match on
  `err.kind()` (`ErrorKind::ZeroByte`, `ErrorKind::Truncated { code,
  available }`, …) and read `err.position()`.
- Everything else is kept with the same names and behaviour. New:
  `decode_in_place`, `Encoder`, `Decoder`, `FrameDecoder`, framing, async,
  codec and `bytes` APIs, `Options::{max_frame_len, skip_empty_frames}`.
- `std` is now a default feature; `default-features = false` gives `no_std`.

## Test plan

- `tests/spec_vectors.rs`: paper figures, Table 1, §III.B optimization,
  Listing 1 form, Wikipedia examples (also as one framed stream), COBS/R
  examples, error kinds and positions, slice and in-place APIs.
- `tests/properties.rs` (proptest): round trips for every option
  combination (Vec, slice, in-place, `bytes`), agreement with a
  transcription of Listings 1 and 2, canonical decoding, never panics.
- `tests/streaming.rs` (proptest): incremental `Encoder` = `encode_with`
  under any chunking; `Decoder::push`, `FrameDecoder::feed`, `FrameReader`
  and `CobsCodec` all equal a model built from `decode_with` on each
  `0x00`-separated segment, for valid, damaged and random streams, every
  option combination and frame limits from 0 up; codec buffer bound; a
  512 KiB-stack run.
- `tests/differential.rs`: 539 inputs encoded by the Python `cobs` 1.2.2
  package (COBS and COBS/R), generated black-box by
  `tools/reference/cobs/generate.py`; byte-identical in both directions.
- `tests/io.rs`: `FrameReader` / `FrameWriter` with `WouldBlock`,
  `Interrupted`, failing and short writers (no torn frames), limits,
  resynchronisation, EOF handling, error conversions and traits.
- `tests/async_io.rs`: tokio and futures-io mirrors with a reader that
  trickles bytes and returns `Pending`, cancellation of `read_frame` and
  `write_frame`, `tokio-test` mocks, `FramedRead` / `FramedWrite`.
- `tests/no_alloc.rs`: the core API with fixed buffers, run under
  `--no-default-features`.
- Feature checks: `--no-default-features`, each feature alone,
  `--all-features`; MSRV 1.85 for all of them.
- Fuzz targets: `decode` (all slice decoders agree, in-place leaves invalid
  input untouched), `round_trip` (including the incremental `Encoder`),
  `stream` (`Decoder` / `FrameDecoder` / `FrameReader` agree under
  fuzzer-chosen chunking and limits) and `codec` (`CobsCodec` = `FrameReader`,
  bounded buffer), 150 s each.
