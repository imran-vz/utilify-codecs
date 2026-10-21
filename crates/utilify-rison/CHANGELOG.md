# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## 0.1.0 (unreleased)

### Added

- `Value`, `Number`, `Map`, `Array`: a crate-owned Rison value whose
  clone, equality, `Debug`, `Display` and drop never recurse. Integers that
  fit `u64` / `i64` stay exact.
- Rison, O-Rison and A-Rison decoding (`decode`, `decode_object`,
  `decode_array`, `decode_slice`, `decode_reader`) and encoding (`encode`,
  `encode_object`, `encode_array`, `encode_uri`, `encode_into`,
  `encode_to_writer`), following the specification's grammar strictly.
- Feature `serde`: a full serde data format (`to_string`, `to_vec`,
  `to_writer`, `to_fmt_writer`, `to_value`, `from_str`, `from_slice`,
  `from_reader`, `from_value`, O-/A-Rison variants, public `Serializer` and
  `Deserializer`), with borrowed strings and recursion limits.
- Feature `serde_json`: `TryFrom<Value> for serde_json::Value` (depth ≤ 128,
  no integers beyond 64 bits) and `From<serde_json::Value> for Value`.
- Feature `utilify-js-json` (not default): conversions with
  `utilify_js_json::Value`.
- `uri_encode`, `uri_encode_into`, `uri_decode`, `is_id`.
- `no_std` + `alloc` support (feature `alloc`); `std` is the default.
- `Error` with `ErrorKind`, `Position` (byte offset, line, column),
  `source()` for I/O errors, `From<Error> for std::io::Error`.
- Limits: `max_depth` (1024, decode and encode), `recursion_limit` (128,
  serde paths; byte strings count as a level),
  `max_input_len` (16 MiB, readers).

### Changed

- `Value` is no longer `utilify_js_json::Value`; the dependency on
  `utilify-js-json` is optional.
- Encoding a `Value` checks `EncodeOptions::max_depth` (default 1024,
  the decoder's default) before writing.
- Integers are exact up to 128 bits, also through the sorted serde path;
  `Number` equality is exact and transitive (`Eq`, `Hash`).
- Floats are formatted with `ryu-js`, matching JavaScript's tie-breaking.
- Float targets (`f32`, `f64`) deserialise from any number.
- Streaming serialisation uses `min(max_depth, recursion_limit)`, like
  deserialisation.
- `Error` is a struct with `kind()`, `position()` and `offset()` instead of
  an enum with positional fields.

### Removed

- `EncodeOptions::encode_to_js_string` (UTF-16 output with lone
  surrogates): `Value` strings are UTF-8.
