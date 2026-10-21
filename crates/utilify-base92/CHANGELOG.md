# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.1.0] - unreleased

### Added

- Base92 encoding and strict decoding per the base92 README (thenoviceoof,
  commit 3eba905), cited by paragraph of its DESIGN DECISIONS section.
- Options: `empty_marker(bool)`, `strict(bool)` (lenient decoding accepts
  any length and ignores padding bits), `ignore_whitespace(bool)` (skips
  ASCII whitespace); presets `Options::SPEC` (default) and
  `Options::LENIENT`.
- `encode_into` / `decode_into` (append to a caller's buffer),
  `encode_to_slice` / `decode_to_slice` (no allocation), `max_decoded_len`.
- `Base92Display` for allocation-free encoding through `core::fmt`.
- `no_std` support: without default features the slice, `Display` and
  length APIs need no allocator; feature `alloc` adds `String` / `Vec` APIs.
- `EncoderWriter` / `DecoderReader` over `std::io` in bounded memory.
- Feature `tokio`: `tokio::{EncoderWriter, DecoderReader}`; feature
  `futures-io`: `futures_io::{EncoderWriter, DecoderReader}`.
- Feature `serde`: `serde` and `serde::option` helper modules for
  `#[serde(with = "...")]`.
- `Error` with `kind()` (`ErrorKind`, non-exhaustive) and `position()`
  (byte offset, `u64`); `From<Error> for std::io::Error`; `Result` alias.
- Differential test fixture from the author's Python package (`base92`
  2.0.0), run black-box.

### Changed (from the pre-release API)

- `decode_into` (and `decode`, `decode_with`, serde) validates the input
  before allocating and then reserves exactly the decoded size, instead of
  reserving from the input length; on error the caller's buffer is
  unchanged, capacity included.
- Async adapters yield (`Pending` after waking the task) after 32 inner
  calls per poll, counting short writes and `Interrupted` retries, with one
  budget shared by every loop in the call; cancel safety is documented.

- `Error` is now a struct with `kind()` / `position()` instead of an enum
  with positioned variants.
- Errors are reported in input order; the length and padding checks run at
  the end of the input. Previously every character error was reported
  before a length error, and a length error before range errors.
- README: the invalid lengths are 1, 6 and 11 characters mod 16 (the old
  README said 9, which is the valid length of seven bytes).
