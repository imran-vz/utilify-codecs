# utilify-yaml-emit: design

## Scope

A **YAML 1.2.2 emitter** (<https://yaml.org/spec/1.2.2/>). It writes YAML
text; it does not parse YAML. Parsing is a separate, much larger problem
(and well served by other crates); the emitter is verified against
independent parsers instead.

Covered (presentation, chapters 5 to 9; schemas, chapter 10):

| Area | Sections | Notes |
|---|---|---|
| Character set, escapes | §5.1, §5.7 | non-printable and invisible characters escaped in double quotes |
| Scalar styles | §7.3.1–§7.3.3, §8.1 | plain, single, double, literal, folded; indentation and chomping indicators; line folding (§6.5) |
| Collections | §7.4, §8.2 | block and flow sequences and mappings, compact nested collections, explicit `? ` keys, complex (collection) keys |
| Node properties | §6.8.1 (tags), §6.9 (anchors), §7.1 (aliases) | local `!x`, `!!x` (yaml.org) and verbatim `!<uri>` tags, percent-encoded as §6.8.1 requires |
| Documents and streams | §9.1, §9.2, §6.8.1 `%YAML` | implicit / explicit `---`, `...`, `%YAML 1.2` directive, multi-document streams |
| Schemas | §10.1–§10.3, yaml.org YAML 1.1 types | quoting so that plain scalars never resolve to another type: core schema by default, YAML 1.1-safe profile as an option |

Out of scope, and why:

- **Parsing.** See above.
- **Comments** (§6.6). Neither serde nor the event model of other YAML
  libraries carries them, and placing them safely (never inside a
  multi-line scalar, never breaking an implicit key) would be a layout
  engine of its own. Not planned.
- **`%TAG` directives and named tag handles** (`!e!foo`, §6.8.2). Every tag
  can already be written in shorthand (`!x`, `!!x`) or verbatim
  (`!<uri>`) form, which needs no directive.
- **Multi-line flow scalars and multi-line plain scalars.** The emitter
  chooses a single-line form or a block scalar; that is a presentation
  choice, not a gap in what can be represented.

## Round-trip guarantee

For every event stream (and so every serde value) whose strings are valid
Unicode, a YAML 1.2 parser using the core schema reads the output back as
the same representation graph: the same scalars (strings stay strings,
`null`/booleans/integers/floats stay those types, floats keep `-0.0`,
NaN and infinities), the same collections and key order, the same tags and
anchors. With `Schema::Yaml11Safe` this also holds for YAML 1.1 parsers.
Lone surrogates (UTF-16 input) are escaped (`\uD800`) by default or
rejected.

Checked black-box against saphyr 0.2 (Rust, in `cargo test`, the fuzz
targets and property tests), js-yaml 5.4.1, PyYAML 6.0.3 and ruamel.yaml
0.19.1 (scripts under `tools/`).

## Public API

```text
utilify_yaml_emit
├── Emitter<W: fmt::Write>        event API (the core everything else uses)
│     new, with_options, emit(Event), finish, get_ref, get_mut, into_inner
├── Event<'a>                     DocumentStart, DocumentEnd, SequenceStart(Collection),
│                                 SequenceEnd, MappingStart(Collection), MappingEnd,
│                                 Scalar(Scalar), Alias(&str)
├── Scalar<'a>, ScalarValue<'a>   null, bool, int (i128/u128), float (f64, f32), number (JSON), str, UTF-16;
│                                 style, style_mode (StyleMode), chomping (Chomping)
├── Collection<'a>                anchor, tag, CollectionStyle
├── Tag<'a>                       local, yaml, verbatim, non-specific
├── ScalarStyle, CollectionStyle  style requests (honoured only when lossless)
├── StyleMode, Chomping           Prefer (fall back) / Require / Trusted (exact or error); block chomping
├── Options (+ presets)           YAML_1_2, YAML_1_1_SAFE; const setters and getters
├── Schema, QuoteStyle, LoneSurrogates, BytesFormat, EnumFormat
├── Error, ErrorKind, Result, StyleRefusal
├── IoWriter<W: io::Write>        [std] fmt::Write adapter keeping the io::Error
├── Serializer<W>, Compound, to_string(_with), to_string_into,     [serde]
│   to_fmt(_with), to_vec(_with); to_writer(_with) [serde + std]
├── to_yaml, to_yaml_with, to_yaml_into, KeyOrder, Value   [utilify-js-json]
├── tokio::Emitter                                        [tokio]
└── futures_io::Emitter                                   [futures-io]
```

Event rules: a node event outside a document starts one; a node event after
a complete root starts the next document; `DocumentStart` / `DocumentEnd`
are only needed to force explicit markers or empty documents. Mapping
children alternate key, value. Any other order is `ErrorKind::UnexpectedEvent`.
After an error the emitter is poisoned and repeats that error.

Styles: `ScalarStyle::Any` (the default) lets the emitter choose. A
requested style is used only when it reads back as the same scalar in that
position (plain `true` would not, a literal scalar inside a flow
collection cannot exist); otherwise the automatic choice is used. Same for
`CollectionStyle::Block` inside a flow collection. So the round-trip
guarantee never depends on the caller.

Exact styles (for callers reproducing a given layout): `StyleMode::Require`
turns the fallback into `ErrorKind::StyleNotAllowed { requested, reason }`
(the same accepted set, one code path: `scalar::request_style` returns the
refusal and `resolve_style` falls back on it, so `Prefer` output is
unchanged and the whole-string oracle test still pins it). Tagged plain
scalars (any tag but `!`) skip the schema check under `Require`: the tag,
not resolution, decides their type (§3.3.2). `StyleMode::Trusted` also
skips it for untagged plain text, for callers who intend a resolved type
(`1.e+21`); grammar (§7.3.3), document markers (§9.1.2) and the flow
portability rules still apply, so output always parses and reads back as
the same text. Duplicate-key detection classifies trusted plain keys by
their core-schema type (`canon_float` added as the last typed class, then
`str`); trusted keys over 16 Ki characters that may be numbers fail with
`KeyTooLarge`, like typed keys. `Chomping` adds `|+` for text with one
trailing break (the only case where two indicators fit the same text); the
other combinations are refused, or fall back under `Prefer`.

Root indentation indicators are refused (`RootIndentationIndicator`), not
offered as an option: by §9.1.3 (rule 207, parent indentation -1) and
§8.1.1.1, `--- |1` puts content at column 0; libyaml-based parsers and
saphyr (checked black-box: `--- |1\n  x\n` gives `" x\n"`) count from
column 0, i.e. content at column 1. Every text then reads back with one
space more or less depending on the parser, and the yaml-test-suite
(2022-01-17) has no root case with content to settle it. Writing either
form would break the crate's guarantee for one group of parsers.

### serde data model mapping

| serde | YAML |
|---|---|
| bool, integers (incl. i128/u128) | plain `true`, `-3`, `18446744073709551616` |
| f32, f64 | shortest round-trip digits, always with a `.` or as `.nan`/`.inf`/`-.inf`, so they read back as floats under both schemas (`1.0`, `1.0e+21`, `-0.0`) |
| char, str | string scalar, style chosen automatically |
| bytes | `BytesFormat::Sequence` (default): sequence of integers (portable, what serde deserializers expect); `BytesFormat::Binary`: `!!binary` base64 |
| unit, unit struct, None | `null` |
| Some(x), newtype struct | `x` |
| seq, tuple, tuple struct | sequence |
| map, struct | mapping; keys are full nodes: strings, numbers, booleans, null as scalars (`1: a`, `null: b`), sequences and mappings as explicit complex keys (`? [1, 2]\n: v`) |
| enum variant | `EnumFormat::Map` (default, the serde convention): unit variant `Name`; others `{Name: value}`. `EnumFormat::Tag`: `!Name value` (unit variant: plain `Name`, as with `EnumFormat::Map`) |

Each `serialize` call on one `Serializer` writes one document, so a
serializer writes a multi-document stream.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `std::io` (`IoWriter`, `to_writer`, `to_vec`), `std::error::Error` via `core::error::Error`, `io::Error` sources |
| `alloc` | (implied) | `no_std` + `alloc` build: `Emitter`, options, serde `to_string` / `to_fmt` |
| `serde` | yes | the serde `Serializer` and `to_*` functions |
| `utilify-js-json` | no | `to_yaml*` for `utilify_js_json::Value` (implies `std`) |
| `tokio` | no | async `Emitter` over `tokio::io::AsyncWrite` (implies `std`: errors carry `std::io::Error`) |
| `futures-io` | no | the same over `futures_io::AsyncWrite` (implies `std`) |

`serde` is on by default (deviation from "std only"): writing Rust values
as YAML is the main use of a YAML emitter, and `serde` is a light,
universal dependency. `default-features = false` drops it.

Omitted standard integrations:

- `serde_json`: the crate has no value type of its own to convert;
  `serde_json::Value` (and any other value type) is written through the
  serde `Serializer` (tested).
- `tokio-util`: a codec needs a decoder to be useful for framed streams,
  and this crate has no parser. Writing a document per item is
  `Serializer` over any writer.
- `bytes`: output is text; `BufMut::writer()` with `to_writer` already
  works without copies beyond the emitter's own.

Async (LIBRARY_STANDARD §3 "cooperative async", "cancellation", "async
writers stream"): the async `Emitter` mirrors the sync one event for
event. Each event is rendered synchronously into a byte buffer; output is
written in pieces of at most 8 KiB while 8 KiB or more waits, and the
count of accepted bytes is a field of the emitter, so every method is
cancel-safe and I/O errors are retryable (`flush` / `finish` take
`&mut self` and return `Ok` only when everything is written). Memory is
8 KiB plus the largest single event; buffers shrink back afterwards. There
is no async serde `to_writer`: `Serialize` cannot yield, so it would have
to buffer the whole document, which the standard forbids without a finite
limit. Each poll does a bounded amount of work (one event, or one write).
No tasks are spawned and the core does not depend on a runtime.

I/O contract (sync): `IoWriter` takes every byte it is given; bytes the
inner writer has not accepted when a write fails are kept and written
first by the next write or `write_pending`, so an `Emitter::from_io`
emitter is not stopped by an I/O error and `flush` retries, as with
`std::io::BufWriter`. Plain `fmt::Write` sinks cannot report partial
writes, so their failure stops the emitter.

`no_std`: the core needs `alloc` (scalar analysis buffers, the explicit
stack); `core::fmt::Write` is the sink.

Dependencies: `sha2` 0.10.9 (RustCrypto, the standard SHA-2
implementation, widely used and maintained; crate-local,
`default-features = false`), `serde` (workspace), `tokio` (workspace, `io-util`),
`futures-io` + `futures-util` (workspace, `io`), `utilify-js-json` (path,
optional). Number formatting uses `core::fmt` (no `ryu`).

Dev-dependencies (test oracles, never shipped): `saphyr` 0.2 and
`saphyr-parser` 0.2 (an independent YAML 1.2 parser; the event-level
parser lets tests compare anchors, aliases and tags), `serde_yaml` 0.9.34
(deprecated upstream but still the most downloaded YAML crate; it parses
with libyaml, a second independent parser, and is the reference for
`EnumFormat::Tag`), `serde_json`, `serde` derive, `proptest`, `tokio`
(rt, macros), `tokio-test`, `futures-util`.

## Resource limits

- `recursion_limit` (default 128, `DEFAULT_RECURSION_LIMIT`) bounds the
  serde `Serializer`'s recursion: every nested `serialize` call counts,
  including `Some` and newtypes. Measured on a 512 KiB thread: about
  1.5 KiB of stack per level unoptimised (330 nested `serde_json::Value`
  arrays fit), about 0.2 KiB optimised (2,700 fit); 128 levels stay under
  200 KiB in both. Tested with unchanged defaults in both build modes.
  (Round 1 review: the earlier design relied on `max_depth` = 1024, which
  overflowed debug builds.) The `Serializer` only borrows values, so it
  never drops a foreign tree; tests dismantle deep `serde_json::Value`s
  iteratively.
- `unique_keys` (default on) keeps the canonical form of every scalar key
  of each open mapping, for `DuplicateKey`; anchors of the current
  document are kept for `UndefinedAlias`. Both grow with the input that
  is being emitted; `unique_keys(false)` restores bounded memory for
  streaming wide mappings. The `utilify_js_json::Value` path turns it off
  (object keys are unique already).
- `max_event_len` (default 8 MiB of text per event: scalar, anchor, tag;
  UTF-16 counted as its UTF-8 length) is checked before anything is
  allocated for the event. A string scalar's style depends on all of it,
  so it is read in full before it is written, but both the reading pass
  and the writing pass run in 16 Ki-character steps (the async emitters
  yield between them). The limit makes the per-event memory finite: one
  exact reservation of 4 bytes per character for the code points, plus at
  most one step's rendered output buffered.
- `max_rendered_len` (default 32 MiB) bounds the written form of one
  scalar node (properties, indicators, text; fixed tokens, strings,
  keys and values alike). Rendering goes through a budgeted writer that
  checks every append before making it and never grows its buffer past
  the budget; properties are measured (`props_len`) before they are
  rendered. Lines are traversed lazily. Collection properties use the
  same limit.
- Integer keys canonicalise to sign + hex magnitude of any size: hex and
  octal convert linearly; decimal converts by schoolbook multiplication,
  capped at 10,000 digits (`KeyTooLarge` beyond, under `unique_keys`).
  Keys are tracked after they have been rendered within budget.
- Pending output: the sync `IoWriter` and the async emitter write earlier
  output before taking a new event (async: until less than 8 KiB waits),
  so at most one event's output is ever kept. A refused event fails with
  `OutputPending` (not taken); `Io` means taken; `events()` counts taken
  events.
- serde: `BytesFormat::Binary` checks the encoded length against
  `max_event_len` before encoding; `collect_str` formats into a buffer
  that stops at `max_event_len`.
- `max_tracked` (default 8 MiB) bounds the duplicate-key sets of open
  mappings and the anchor set of the document (text + 32 bytes per
  entry); `TrackingLimitExceeded` when exceeded. Released when a mapping
  or document ends.
- Async fairness: one budget per poll (32 units; a sink call costs 1, a
  work step 8), then wake + `Pending`; the counter is an emitter field
  shared by every loop of a call.
- Piece-wise strings (audit, §3 (d)): a string scalar goes through
  `StringPrep` (count characters and, for UTF-16, the UTF-8 length; then
  convert to code points, profile, and digest keys, 16 Ki units per step;
  nothing is changed in the emitter, so a dropped future has not taken the
  event), then `commit_string` (place, style from the `Profile`, prefix,
  properties; the event is taken), then a `RenderJob` written 16 Ki units
  per step. The job lives in the emitter, so a cancelled future's job is
  finished by the next call. The sync emitter runs the same steps without
  pausing, so outputs are identical; the redesigned path was compared byte
  for byte with the original output over 367,320 outputs, and property
  tests check the profile and the job against the whole-string
  implementation (kept as a test oracle) with random piece sizes.
- Released tracking sets (keys at mapping end, anchors at document end)
  go to a queue in async emitters and are freed 256 entries per work
  step, also on `flush` / `finish`.
- Names (anchors, aliases, tags) are at most `max_name_len` (64 KiB):
  they are checked, escaped and compared whole, within one step.
- Long keys: string keys over 16 Ki characters compare by SHA-256 of
  their text (the `sha2` crate, RustCrypto, 0.10.9, `default-features =
  false`, `no_std`, MSRV below 1.85; a FIPS 180-4 vector test stays as a
  sanity check); typed keys that long fail with `KeyTooLarge` with
  `KeyMeasure::Characters` (decimal integers over 10,000 digits:
  `KeyMeasure::DecimalDigits`).
- Indentation: a block scalar's per-line indentation is written by its
  `RenderJob` a space at a time against the step budget. Structural
  indentation (before a key or `- `) is written whole, once or twice per
  event, at most `max_depth` × `indent` columns (2 KiB with the defaults,
  64 KiB with indent 64), and its output is charged to the sink budget
  when written.
- UTF-16 input: the first, stepped pass counts the UTF-8 length and the
  exact code points and finds the first unpaired surrogate (pairing state
  carried across steps); `EventTooLarge` and, with
  `LoneSurrogates::Reject`, `LoneSurrogate` are reported before anything
  is allocated; then the code points are reserved exactly. Long plain-string candidates (over 64 Ki
  characters) are only tested for being number-like (characters numbers
  use plus a digit, `_` or `.`), and quoted if so.
- `max_depth` (default 1024) bounds open collections in **every** entry
  point: it is enforced by the `Emitter` on `SequenceStart` /
  `MappingStart`, which the serde and `utilify-js-json` layers go through.
  Empty collections count.
- The emitter is iterative (an explicit heap stack); the `utilify-js-json`
  walker is iterative too. The serde layer recurses; `recursion_limit`
  bounds it (above).
- `indent` is checked to `1..=64`.
- Memory: the emitter keeps the current scalar (to choose its style) and
  one stack entry per open collection; output is written as it is
  produced. Anchor and tag text is validated in linear time.
- Work is linear in the output size (folding, quoting and key-length
  checks are single passes); covered by multi-megabyte tests.

## Number formatting

`ScalarValue::Number` (JSON numbers) uses the ECMA-262
`Number::toString` layout; digits come from `core::fmt`'s shortest
round-trip `{:e}`, corrected to the closest candidate with ties to even
(ECMA-262 §6.1.6.1.20 step 5), which `{:e}` alone does not guarantee. A
property test checks equality with `utilify_js_json::number_to_string` (the
previous implementation) over random bit patterns, and the redesigned
`utilify-js-json` path was compared byte for byte with the old crate over
367,320 outputs. `Float`/`Float32` (serde) use the same digits and always
contain a `.`.

## Errors

`Error` (struct, `#[non_exhaustive]` `ErrorKind` from `kind()`):
`DepthLimitExceeded { limit }`, `InvalidIndent { indent }`,
`LoneSurrogate { unit }`, `InvalidAnchor`, `InvalidTag`, `UndefinedAlias`,
`DuplicateKey`, `RecursionLimitExceeded { limit }`, `EventTooLarge { limit }`,
`TrackingLimitExceeded { limit }`, `RenderedTooLarge { limit }`,
`KeyTooLarge { limit, measure }`, `StyleNotAllowed { requested, reason:
StyleRefusal }`,
`OutputPending` (std), `UnexpectedEvent`,
`Write` (a `fmt::Write` sink failed), `Io` (with the `io::Error` as
`source()`), `Custom` (serde). `Display`, `core::error::Error`, `Clone`,
`PartialEq`, `Send + Sync + 'static`; `From<Error> for io::Error`;
`serde::ser::Error`. There is no input text, so there is no line/column;
errors that concern a node carry the offending value instead.

## Migration

| Before | After |
|---|---|
| `to_yaml`, `to_yaml_with`, `to_yaml_into` (always) | same names behind the `utilify-js-json` feature, byte-identical output |
| `pub use utilify_js_json::Value` | only with `utilify-js-json` |
| `Options::key_order`, `KeyOrder` | only with `utilify-js-json` (it is a `Value` concept) |
| `enum Error { DepthLimitExceeded{..}, InvalidIndent{..}, LoneSurrogate{..} }` | `struct Error` + `ErrorKind` with the same variants (`err.kind()`) |
| — | `Emitter`, events, serde, async, documents, tags, anchors |

## Test plan

- Spec vectors (`tests/spec_vectors.rs`, existing; new `tests/events.rs`
  for chapter 6–9 constructs: tags, anchors, aliases, complex keys,
  documents, directives, style requests).
- Golden check: the `utilify-js-json` path produces the same bytes as before
  the redesign over the corpus and a 27-option matrix (done once during
  the migration; the existing exact-output tests keep it pinned).
- yaml-test-suite values and the 15,000-value corpus through saphyr
  (existing), plus serde round trips (`tests/serde.rs`): derived structs,
  enums in both formats, maps with non-string keys, bytes, floats,
  `serde_json::Value`, multi-document streams, read back with saphyr.
- Property tests: event streams with random styles/props round-trip
  through saphyr; never panics; JSON-number formatting equals
  `utilify_js_json::number_to_string`.
- Async tests (tokio, futures-io) compare with the sync output.
- Deep nesting on a 512 KiB stack for events, serde and `Value`.
- Feature combinations: `--no-default-features`, `alloc`, each feature
  alone, `--all-features`; MSRV 1.85 for the library.
- Fuzz targets: `emit` and `roundtrip` (`utilify-js-json` path, existing),
  `events` (arbitrary event sequences: never panics, valid streams load
  with saphyr) and `serde` (serde path over `serde_json::Value`).
- Interop scripts: `examples/emit_corpus.rs` (the `utilify-js-json` and
  serde paths) → `tools/reference/yaml-emit/verify.mjs` (js-yaml),
  `tools/yaml-emit/verify_python.py` (PyYAML, ruamel.yaml);
  `examples/emit_events.rs` → `tools/yaml-emit/verify_events.py` (PyYAML
  and ruamel.yaml event parsers: anchors, aliases, tags, complex keys).

## Portability rules found by the interop checks

- `Schema::Yaml11Safe` restricts anchor names to `[A-Za-z0-9_-]`
  (libyaml/PyYAML); `Core` accepts every `ns-anchor-char`.
- `#` in tags is percent-encoded (PyYAML and ruamel.yaml reject it).
- Empty strings and strings of only line breaks are never block scalars
  (clip chomping drops a lone break; saphyr reads column-0 lines after an
  empty root block scalar as its content).
