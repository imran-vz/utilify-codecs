# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- `UnicodeAlphabet` (any 85 distinct `char`s; `const fn new`, `FromStr`,
  `TryFrom<&str>` / `TryFrom<&[char]>`, `From<Alphabet>`, `to_ascii`,
  presets `ASCII85` / `Z85` / `RFC1924`) and `UnicodeOptions` (encode to
  `String` / `UnicodeDisplay`, decode from `&str`; `zero_group(Option<char>)`,
  `partial`, `ignore_whitespace`, `skip_invalid`; `_into`, `_to_slice` and
  length functions).
- `Error::char_index` (character index of Unicode decoding errors, next to
  the byte offset in `position`) and `Error::with_char_index`.
- `ErrorKind::{InvalidChar, MisplacedShorthandChar, DuplicateChar,
  ShorthandCharInAlphabet}`.
- Fuzz target `unicode`.

## [0.1.0] - unreleased

### Added

- Adobe Ascii85 (with optional or required `<~ ~>` delimiters), btoa `y`
  shorthand, ZeroMQ Z85 (strict and padded), RFC 1924 addresses and
  alphabet, custom alphabets and shorthands, and lenient decoding options
  (white space, skipping invalid bytes, optional delimiters).
- `Options::line_width`: line breaking like the PostScript `ASCII85Encode`
  filter (PLRM §3.13.3); delimiters are never split.
- `_into` (append) and `_to_slice` variants, `Options::display`
  (`Base85Display`), `encoded_len` / `max_encoded_len` /
  `decoded_len` / `max_decoded_len`.
- `no_std` support: features `std` (default) and `alloc`.
- `EncoderWriter` / `DecoderReader` over `std::io`, and async mirrors in
  `tokio` (feature `tokio`) and `futures` (feature `futures-io`).
- `serde` helper modules (feature `serde`) for each preset, with `option`
  variants and `serialize_with` / `deserialize_with` for custom options.
- `Alphabet`: `const fn new`, `as_str`, `Display`, `FromStr`,
  `TryFrom<&[u8]>`, `Hash`.
- `rfc1924::encode_to_array` and `ENCODED_LEN`.
- Differential fixtures from CPython's `base64` module.

### Changed

- `Options::ASCII85` (and `encode` / `decode` / `Options::default`) is now
  the PLRM §3.13.3 filter form: `~>` EOD marker written and required, a
  newline at least every 80 characters, no `<~`. `Options::ADOBE` also
  breaks lines at 80. The previous behaviour is `Options::ASCII85_BARE`
  (new), with the serde module `serde::ascii85_bare`.
- New `Delimiters::End` (filter EOD marker only).
- Failed stream finalisation is terminal (same error on retry); new
  `EncoderWriter::try_finish`.
- Async `poll_read` yields after a bounded amount of output-free input;
  async writers yield after 16 inner calls per poll, one budget shared by
  the drain and the final inner flush / shutdown / close and charged for
  short writes and `Interrupted` (retried); the `tokio` reader initialises
  at most 16 KiB of the caller's `ReadBuf` per poll. Cancel safety of
  every async method is documented.
- Owned decoding reserves nothing up front and appends only staged,
  validated output (an early error leaves the caller's `Vec` untouched);
  `encode_into`
  writes directly into the caller's `String`.

- `Error` is a `Copy` struct with `kind()` (`ErrorKind`, non-exhaustive)
  and `position()`; `MissingStartDelimiter` / `MissingEndDelimiter` now
  have positions and `NonAscii` names the byte. Positions and
  `InvalidInputLength::len` are `u64`.
- Decoding is a single pass that reports the first error in input order
  (delimiter errors used to take precedence over errors in the body).
- `Options::decode`, `Options::encode` and `rfc1924::decode` take
  `impl AsRef<[u8]>`.
- `Options::validate` rejects `<` as a shorthand when delimiters are
  enabled (it would make a leading `<~` ambiguous).
