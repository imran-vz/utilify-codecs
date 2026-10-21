# Changelog

All notable changes to this crate are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this crate
follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - unreleased

### Added

- Base58 encode/decode with leading-zero preservation (draft-msporny-base58-03).
- Bitcoin, Ripple and Flickr presets; custom alphabets of 58 Unicode characters.
- Strict decoding errors with character, character index and byte offset.
- Sub-quadratic conversion for large inputs.
- `_into` (append to `String` / `Vec<u8>`) and `_to_slice` (caller buffer;
  allocation-free up to 256 input bytes, or at any size without `alloc`)
  variants, with `max_encoded_len` / `max_decoded_len` for buffer sizing.
- `#![no_std]` support: `alloc` and `std` features; without either, the
  `_to_slice` API.
- `encode_to_fmt` and the `Base58Display` wrapper (`Alphabet::display`,
  `display`).
- `std::io` conveniences (`encode_to_writer`, `decode_to_writer`,
  `encode_from_reader`, `decode_from_reader`) with `Limits` (default 1 MiB)
  and `IoError`.
- `check` feature: Base58Check (`encode_check`, `decode_check` and their
  `_into` / `_to_slice` variants) using `sha2`.
- `serde` feature: `utilify_base58::serde` helper modules (`option`, `check`,
  `check::option`, custom alphabet and limit functions).

### Changed

- Errors are structs with a `kind()` accessor (`DecodeErrorKind`,
  `EncodeErrorKind`, `AlphabetErrorKind`) and position accessors
  (`index()`, `byte_offset()`), instead of public enums.
