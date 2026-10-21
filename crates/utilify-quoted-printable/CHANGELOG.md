# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate
follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - unreleased

### Added

- Quoted-Printable encoder (RFC 2045 §6.7): text and binary modes,
  configurable line length and line ending.
- Strict and lenient decoders with positioned errors.
- RFC 2047 §4.2 "Q" encoding: `encode_q` and `decode_q`. `decode_q` accepts
  lowercase hex digits even in strict mode (rule 1 only recommends
  uppercase).
- `encode_q_with` / `encode_q_into` with `QPlacement` for the RFC 2047 §5
  literal sets (`*text`, `comment`, `phrase`); `decode_q_into`.
- `encode_into`, `decode_into` (append to a buffer) and `encode_to_fmt`
  (`core::fmt::Write`).
- Incremental `Encoder` and `Decoder` that keep escape, soft-break, CRLF
  and white-space state across chunks; the slice functions use them.
- `EncoderWriter` (`std::io::Write`) and `DecoderReader` (`std::io::Read`),
  with async counterparts in the `tokio` and `futures_io` modules (features
  `tokio`, `futures-io`).
- `serde` helper modules for `#[serde(with = "…")]` (feature `serde`):
  strict, `lenient` and `q`.
- `Error::kind` (`ErrorKind`), `Error::position`, `Error::line_column`,
  `Result` alias, `From<Error> for std::io::Error`.
- `DecodeOptions::max_whitespace_segments` (default 1024) bounding the
  white space lenient decoding holds back (run-length encoded), and
  `Error::WhitespaceLimit` when a run exceeds it;
  `DecodeOptions::for_line_length`.
- `Default` for `Mode`, `LineEnding`, `Strictness`; `LineEnding::as_str`.
- `no_std` support: features `std` (default) and `alloc`.

### Changed

- Decoders do not reserve up front and leave the caller's buffer unchanged
  on error; readers hand out long white-space runs in bounded pieces (at
  most 64 KiB of decoded octets per read or poll, whatever the buffer size;
  held white space is queued without traversing it).
- Async adapters use one per-poll budget for every inner call; writer
  finalisation errors from the wrapped writer are retryable.
- A pending escape or overlong line is reported before a bare LF after it.

- Decoders report the first error in input order; an overlong line is
  reported when its end is seen.
