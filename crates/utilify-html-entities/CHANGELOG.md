# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0] - Unreleased

### Added

- Decoding of HTML character references per the WHATWG tokenizer (text and
  attribute contexts, strict or recovering, parse error reporting with byte
  offset, line and column).
- `Cow<str>` results that borrow the input when nothing changes; `_into`
  (append to a `String`) and `_to` (`core::fmt::Write`) variants;
  `decode_report_to` with an error callback; `encode_display`.
- `StreamDecoder` and `StreamEncoder`: sans-I/O, fixed-size, for `&str` or
  `&[u8]` chunks; references and UTF-8 sequences may be split anywhere.
- `io` module (`std`): `DecoderReader`, `DecoderWriter`, `EncoderReader`,
  `EncoderWriter`.
- `tokio` and `futures-io` features: the same adapters over the async I/O
  traits.
- `no_std` support: with no features, the `fmt::Write` and streaming APIs;
  `alloc` adds the `Cow` / `String` APIs.
- Encoding with configurable escape sets (`EscapeSet` presets for the
  serializer's text and attribute sets, unquoted-attribute-safe, ASCII-only,
  plus custom sets), `Names::{None, Basic, All}`, decimal or hex numeric
  references, hex case and zero-padding (at most 8 digits), and a
  deterministic preferred name per character. `EncodeOptions` presets
  `MINIMAL`, `SERIALIZE_TEXT`, `SERIALIZE_ATTRIBUTE`, `UNQUOTED_ATTRIBUTE`,
  `ASCII_ONLY`, `NAMED`.
- `Error` with `kind()`, `position()` and `parse_error()`; `ParseErrorKind`
  with `code()`, `from_code()` and `FromStr`; `Result` alias.
- Named reference table generated from WHATWG entities.json.
- `Unrepresentable` policy; `StreamDecoder::reset`, `StreamEncoder::reset`.
- I/O contracts: transactional writer calls, sticky finalisation errors,
  one cooperative budget per async `poll_*` call (16 inner calls, shared by
  the drain and the final flush / shutdown / close, charged for one-byte
  writes and `Interrupted`, which writers retry), capped first reservations;
  `&` is always escaped.
- Conformance tests: html5lib-tests tokenizer cases (slice and stream
  decoders), differential fixtures from parse5.
