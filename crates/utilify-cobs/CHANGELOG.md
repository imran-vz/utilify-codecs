# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed

- Frame writers (sync and async) encode a frame piece by piece through an
  8 KiB buffer as the wrapped writer accepts it, instead of encoding the
  whole frame first: an async poll encodes at most 128 KiB of payload
  (charged to the per-poll budget, including `flush` / `shutdown` /
  `close`). A frame cut short by an I/O error or a cancelled future is
  still sent whole: its unencoded rest is copied into the writer.
  `pending()` now holds only the encoded part; new `has_pending()`.
- `CobsCodec::decode` bounds its work per call: the delimiter search stops
  at the most bytes a frame within `max_frame_len` can take, the rest of an
  over-long frame is discarded at most that much (or 64 KiB) per call (the
  error is reported again if more is buffered), and at most
  `CobsCodec::MAX_SKIPPED_EMPTY_FRAMES` (64 Ki) empty frames are skipped per
  call, after which one is returned as an empty frame.

## [0.1.0] - unreleased

### Added

- COBS (Cheshire & Baker 1999) and COBS/R encoding and strict decoding,
  optional `0x00` frame delimiter, opt-in lenient decoding, the paper's
  Listing 1 output form (`Options::PAPER_LISTING`).
- `no_std` core without `alloc`: `encode_to_slice`, `decode_to_slice`,
  `decode_in_place`, `const fn max_encoded_len`, length helpers.
- Incremental `Encoder` (255-byte state, sink callback) and byte-at-a-time
  `Decoder` state machine with resynchronisation after errors;
  `FrameDecoder` over a caller buffer.
- `alloc`: `Vec` APIs (`encode`, `encode_with`, `encode_into`, `decode`,
  `decode_with`, `decode_into`).
- `std`: `FrameReader` / `FrameWriter` over `std::io`, `std::io::Error`
  conversions.
- `tokio` and `futures-io`: async `FrameReader` / `FrameWriter`.
- `tokio-util`: `CobsCodec` (in-place frame decoding into `BytesMut`).
- `bytes`: `encode_to_buf` / `decode_to_buf`.
- `Options::max_frame_len` (default 1 MiB) for every streaming and framing
  API, and `Options::skip_empty_frames`.
- `Error` with `kind()` (`ErrorKind`) and `position()`.
- Vec decoding validates before reserving and reserves exactly the decoded
  size; invalid input never allocates.
- Frame writers follow the `Write` contract (`Err` accepts nothing; a
  partly sent frame is accepted and its error reported by the next call);
  wrapped-writer failures in `flush` / `shutdown` / `close` are retryable;
  data errors of `Decoder::finish` and the `Encoder`'s frame limit are
  terminal until `reset`; `Encoder` operations are retryable after
  (atomic) sink errors and it enforces `max_frame_len`.
- Async readers and writers do bounded work per poll: one budget of 16
  inner calls (including `Interrupted`) and 64 KiB written, shared by every
  phase of the call, then they yield.
