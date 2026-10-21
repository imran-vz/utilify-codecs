# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate
follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - unreleased

### Added

- Base45 encoding and strict decoding per RFC 9285 (Sections 4 and 6),
  with errors that carry an `ErrorKind` and a byte position.
- Custom 45-symbol alphabets (any Unicode characters), validated for length
  and uniqueness; `Alphabet::new` and `Alphabet::from_symbols` are `const fn`.
- `NonAlphabet::Skip`, a lenient decoding mode that ignores characters
  outside the alphabet (the group checks still apply).
- Allocation-free APIs: `encode_to_slice`, `decode_to_slice`,
  `encode_to_fmt`, and `display` / `Base45Display` for lazy formatting.
- `encoded_len` (`None` on overflow), `decoded_len_estimate` and
  `Options::encoded_byte_len`.
- Every operation as a method on `Options`.
- `no_std` support: the slice, `fmt` and `Display` APIs need only `core`;
  feature `alloc` adds the `String` / `Vec` APIs.
- Streaming `EncoderWriter` / `DecoderReader` over `std::io` (feature
  `std`, default), in bounded memory, with positions counted from the start
  of the stream; `From<Error> for std::io::Error`.
- Async adapters over `tokio::io` (feature `tokio`) and `futures-io`
  (feature `futures-io`).
- `serde` helper modules `utilify_base45::serde` and
  `utilify_base45::serde::option` (feature `serde`).
- Differential fixtures from the `base45` npm package.
- Async decoders yield (`Pending` after waking the task) after a bounded
  number of inner reads that produce no output.
- Async encoders share one budget of 16 inner calls per `poll_*` call
  between the drain and the inner flush / shutdown / close, charging
  one-byte writes and `Interrupted` (now retried) too, so a writer that
  takes a byte at a time no longer keeps one poll running.
- The `tokio` decoder initialises at most 516 bytes of the caller's
  `ReadBuf` per read (it used to initialise all of it).

### Fixed

- Owned decoders no longer reserve output before validating input: they
  validate in an allocation-free pass, then reserve the exact length; on
  error a caller's `Vec` is unchanged, capacity included.
- Documented retry semantics of the encoders after inner-writer errors
  (complete output, inner `shutdown` / `close` re-called).
- Documentation builds without warnings for `--no-default-features`.

### Changed

- `Error` is a struct with `kind()` and `position()`; the variants moved to
  `ErrorKind` (plus `OutputTooSmall`).
- `encode_with` / `decode_with` became `Options::encode` / `Options::decode`;
  `encode_into` and `decode_into` without options use RFC 9285, and
  `decode_into` returns the number of bytes appended and restores `out` on
  error.
