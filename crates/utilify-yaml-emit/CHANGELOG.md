# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## Unreleased

### Added

- Exact scalar styles: `Scalar::style_mode(StyleMode)` with
  `StyleMode::Prefer` (default, unchanged behaviour), `Require` (the
  requested style is written exactly or the event fails with
  `ErrorKind::StyleNotAllowed { requested, reason: StyleRefusal }`) and
  `Trusted` (also writes plain text the schema would resolve to another
  type, such as `1.e+21`; grammar and document-marker rules still apply).
  Under `Require`, plain scalars with a tag other than `!` are not checked
  against the schema.
- `Scalar::chomping(Chomping)`: `Auto`, `Strip`, `Clip`, `Keep` for literal
  and folded scalars (YAML 1.2.2 §8.1.1.2), e.g. `|+` for text ending in a
  single line break; combinations that would change the text fall back
  (`Prefer`) or fail with `StyleRefusal::Chomping`.
- `StyleRefusal` (`NeedsEscape`, `LineBreak`, `PlainSyntax`, `Resolves`,
  `BlockContext`, `Empty`, `RootIndentationIndicator`,
  `IndentationIndicatorRange`, `Chomping`, `NotAString`).
- Duplicate-key detection compares trusted plain keys by their core-schema
  value (`1` equals `Int(1)`).
- Tests: `tests/exact_styles.rs` (YAML 1.2.2 Examples 2.19, 2.20, 8.1, 8.2,
  8.4; every refusal; a property test re-parsing every accepted request);
  the `events` fuzz target covers style modes and chomping.

### Fixed

- `cargo test --no-default-features --features alloc` (and `serde`
  without `std`) builds and passes again: unit tests import `vec!` and
  `format!` from `alloc`, the `std::io` sink tests and the `events` example
  require `std`, and the README doctests run only with every feature they
  use (`serde`, `utilify-js-json`, `tokio`). No library changes.

## 0.1.0 (unreleased)

### Added

- YAML 1.2.2 emitter (no parser): block and flow styles, plain /
  single-quoted / double-quoted / literal / folded scalars chosen to read
  back as the same value, line folding, explicit keys, indentation and
  chomping indicators, escapes for non-printable characters.
- Event API: `Emitter` over any `core::fmt::Write` (`Emitter::from_io` for
  `std::io::Write`), `Event`, `Scalar` / `ScalarValue` (null, bool,
  `i128`/`u128`, typed floats, JSON numbers, `str`, UTF-16), `Collection`,
  anchors, aliases, tags (`Tag::Local`, `Yaml`, `Verbatim`,
  `NonSpecific`, percent-encoded), complex keys, multi-document streams,
  `ScalarStyle` / `CollectionStyle` requests honoured only when lossless,
  event-order checking (`ErrorKind::UnexpectedEvent`).
- serde: `Serializer`, `to_string`, `to_string_with`, `to_string_into`,
  `to_fmt`, `to_vec`, `to_writer`; documented data-model mapping,
  `BytesFormat` (`Sequence`, `Binary`) and `EnumFormat` (`Map`, `Tag`).
- Document options: `explicit_start`, `explicit_end`, `version_directive`.
- Async `Emitter` and `to_writer` for tokio and futures-io, streaming in
  8 KiB chunks.
- `no_std` + `alloc` support.
- Quoting under the YAML 1.2 core schema or, with `Schema::Yaml11Safe`,
  also under YAML 1.1 rules; numbers with a misplaced sign (`++3`, `0x-3`)
  are quoted for portability. `Yaml11Safe` also quotes every number-like
  string (digits, `_`, `.`, signs, `e`/`E`) and `0o`/`0x`/`0b` forms with
  separators, even underscore-only ones (`1_e3`, `._`, `0o_`), which
  YAML 1.1 loaders such as ruamel.yaml read as numbers or reject.
- In flow collections, plain scalars that start with `:` or contain `?`
  are quoted (PyYAML and ruamel.yaml misread `[?a]` and reject `[:a]`), and
  keys longer than 1024 characters as written are explicit (`{? key: v}`).
- `utilify_js_json::Value` input (`to_yaml`, `to_yaml_with`, `to_yaml_into`,
  `KeyOrder`) behind the optional `utilify-js-json` feature.
- Presets `Options::YAML_1_2` (default) and `YAML_1_1_SAFE`; options for
  indentation (`1..=MAX_INDENT`, checked), line width, flow level, quote
  style, block scalars, depth limit and lone surrogates.
- Iterative emitter with a configurable depth limit (default 1024) that
  counts empty collections and applies to every entry point.

- Safety and correctness checks: `ErrorKind::UndefinedAlias` (aliases are
  document-local, §7.1), `ErrorKind::DuplicateKey` with
  `Options::unique_keys` (§3.2.1.1), verbatim tag validation (§6.8.1,
  Example 6.25), and a serde recursion limit (`Options::recursion_limit`,
  `DEFAULT_RECURSION_LIMIT` = 128, `ErrorKind::RecursionLimitExceeded`)
  that is safe on a 512 KiB stack in unoptimised builds.
- `Emitter::flush`; I/O errors of `Emitter::from_io` sinks are retryable
  (`IoWriter` keeps unaccepted bytes, like `std::io::BufWriter`).
- Async emitters are cancel-safe (progress kept in the emitter), write in
  pieces of at most 8 KiB, shrink their buffer after large events, and
  have retryable `flush` / `finish(&mut self)`. The async serde
  `to_writer` helpers were removed: they had to buffer whole documents.

- Finite limits `Options::max_event_len` (8 MiB per event, checked
  before allocating, every entry point including `to_yaml`) and
  `Options::max_tracked` (8 MiB for duplicate-key and anchor tracking);
  duplicate keys compare the written value and the expanded tag;
  verbatim tags are checked against RFC 3986 `URI`; async emitters yield
  after 32 sink calls per poll.

- `Options::max_rendered_len` (32 MiB, `RenderedTooLarge`); emitters
  write earlier output before taking a new event (`OutputPending` when
  they cannot, `events()` to tell taken from refused events); serde checks
  binary and `collect_str` sizes before allocating; anchors are released
  when their document ends; duplicate-key comparison canonicalises core
  schema tags from the text.

- One rendering budget for every scalar node (properties, indicators,
  text; keys and values alike), checked before each append; integer keys
  compared at any size across radices (`KeyTooLarge` for decimal keys over
  10,000 digits).

- NaN keys are one key; implicit alias keys count their `:` separator
  space toward the 1,024-character limit; folding is lazy; empty
  collections check their properties before building output; async
  `flush` repeats an earlier event error.

- Async emitters read, profile and write string scalars in 16 Ki
  character steps within a per-poll budget (identical output), and free
  released tracking sets incrementally; `Options::max_name_len` (64 KiB,
  `NameTooLong`); string keys over 16 Ki characters compare by SHA-256.

- Block scalar indentation is written in budgeted pieces; UTF-16 input is
  validated and counted before its code points are reserved (exactly);
  `ErrorKind::KeyTooLarge` carries a `KeyMeasure`; long-key digests use the
  `sha2` crate.

### Changed (from the pre-release API)

- `Error` is a struct with `kind()` (`ErrorKind`), `message()`, an
  `std::io::Error` source and `From<Error> for std::io::Error`.
- `to_yaml*`, `Value`, `KeyOrder` and `Options::key_order` require the
  `utilify-js-json` feature; their output is unchanged.
