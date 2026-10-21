# Changelog

All notable changes to this crate are documented here, in the
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## [0.1.0] - Unreleased

### Added

- Base62 encoding and decoding as big-integer radix conversion.
- `Alphabet` with the `GMP` (`0-9A-Za-z`) and `INVERTED` (`0-9a-zA-Z`)
  presets, custom 62-symbol alphabets (`Alphabet::new`, `FromStr`,
  `TryFrom<&str>`, `const fn Alphabet::from_ascii`), `Display`, `Hash`.
- Leading-zero policies `LeadingZeros::Preserve` (default), `Integer` and
  `FixedWidth` (`w(n) = min { w : 62^w ≥ 256^n }` symbols for `n` bytes;
  lossless and sortable, the KSUID layout).
- Strict decoding with byte positions; `InvalidSymbols::Skip` to ignore
  foreign characters. Decoding takes arbitrary bytes; malformed UTF-8 is
  reported with its byte offset.
- Integer APIs without allocation: `encode_u64` / `encode_u128` returning
  `EncodedInt`, `decode_u64` / `decode_u128`.
- Buffer variants `encode_into`, `encode_to_slice`, `encode_to_fmt`,
  `decode_into`, `decode_to_slice`; `Display` adapter; `max_encoded_len`
  and `max_decoded_len`.
- Text limit `Options::max_input_len` (default 64 KiB): decoders refuse
  longer input (`InputTooLong`); `encode_to_slice` and the I/O encoders
  refuse to produce longer text (`OutputTooLong`) before writing anything.
- `std::io` helpers `encode_from_reader`, `encode_to_writer`,
  `decode_from_reader`, `decode_to_writer`; `From<Error> for io::Error`.
- `serde` helper modules: `serde`, `serde::option`, `serde::u64`,
  `serde::u128`, `serialize_with` / `deserialize_with`.
- `Error` with `kind()` (`ErrorKind`) and `position()`; `Result` alias.
- Features `std` (default), `alloc`, `serde`; `no_std` without `alloc` for
  the integer APIs.
