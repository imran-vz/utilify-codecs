# utilify-html-entities: design

## Scope

The crate implements HTML character references as defined by the
[WHATWG HTML Living Standard](https://html.spec.whatwg.org/) (as of October
2026):

| Section | Covered by |
|---|---|
| 13.2.5.77 Character reference state | decoder (slice and streaming) |
| 13.2.5.78 Named character reference state (longest match, legacy names without `;`, the attribute-value rule) | decoder |
| 13.2.5.79 Ambiguous ampersand state | decoder |
| 13.2.5.80 to 13.2.5.83 Numeric, hexadecimal start, hexadecimal and decimal character reference states | decoder |
| 13.2.5.84 Numeric character reference end state (U+FFFD for U+0000, surrogates and values above U+10FFFF; the C1 replacement table) | decoder |
| 13.2.2 Parse errors: the eight character reference codes | `ParseErrorKind::code` |
| 13.3 Serializing HTML fragments, "escaping a string" | `EscapeSet::SERIALIZE_TEXT`, `EscapeSet::SERIALIZE_ATTRIBUTE` |
| 13.1.2.3 Attributes (unquoted attribute value syntax) | `EscapeSet::UNQUOTED_ATTRIBUTE` |
| 13.1.4 Character references (what a valid reference looks like) | encoder output |
| 13.5 Named character references (all 2,231 entries of `entities.json`) | `table.rs`, `lookup`, `named_references` |

Section numbers were checked against the multipage edition in October 2026.

Out of scope, with reasons:

- Tokenizing markup (tags, comments, the data/RCDATA/attribute *states*
  themselves). The crate decodes a string that the caller already knows is
  text content or an attribute value. A full tokenizer is a different crate.
- Input stream preprocessing (13.2.3.5, newline normalisation, and the
  "control/noncharacter in input stream" errors). These are properties of the
  document, not of character references, and changing newlines inside a
  decoder would surprise every caller that is not an HTML parser.
- XML character references / the XML predefined entities only (`&apos;` is
  in the HTML table anyway). The crate is about HTML.
- Encodings other than UTF-8 on the byte APIs: the spec decodes bytes to
  scalar values before tokenizing; a caller with legacy bytes transcodes first.

## Public API

```text
utilify_html_entities
├── decode(&str)                         -> Result<Cow<str>>          strict, text context
├── decode_with(&str, &DecodeOptions)    -> Result<Cow<str>>
├── decode_bytes(&[u8], &DecodeOptions)  -> Result<Cow<str>>          UTF-8 input
├── decode_into(&str, &mut String, &DecodeOptions) -> Result<()>      appends; buffer unchanged on error
├── decode_to(&str, &mut impl fmt::Write, &DecodeOptions) -> Result<()>   core only (no alloc)
├── decode_report(&str, Context)         -> (Cow<str>, Vec<ParseError>)
├── decode_report_to(&str, Context, &mut impl fmt::Write, impl FnMut(ParseError)) -> Result<()>   core only
├── lookup(&str) -> Option<&'static str>,  named_references() -> impl ExactSizeIterator
├── encode(&str)                         -> Cow<str>                  minimal set, named
├── encode_with(&str, &EncodeOptions)    -> Cow<str>
├── encode_into(&str, &mut String, &EncodeOptions)
├── encode_to(&str, &mut impl fmt::Write, &EncodeOptions) -> fmt::Result   core only
├── encode_display(&str, &EncodeOptions) -> Encoded<'_>               impl Display, no allocation
├── name_of(char) -> Option<&'static str>
├── StreamDecoder                        sans-I/O, chunked &str or &[u8] input, core only
│     new(DecodeOptions), push, push_bytes, finish,
│     push_reporting, push_bytes_reporting, finish_reporting, position
├── StreamEncoder                        sans-I/O, chunked &str or &[u8] input, core only
│     new(EncodeOptions), push, push_bytes, finish
├── DecodeOptions { context, errors }    presets STRICT, RECOVER; .attribute(), .context(), .errors()
├── Context { Text, Attribute },  ErrorMode { Strict, Recover }
├── EncodeOptions { escape, names, numeric, hex_uppercase, hex_min_digits }
│     presets DEFAULT/MINIMAL, SERIALIZE_TEXT, SERIALIZE_ATTRIBUTE,
│     UNQUOTED_ATTRIBUTE, ASCII_ONLY, NAMED
├── EscapeSet (ASCII bitmask + U+00A0 + all non-ASCII)
│     NONE, MINIMAL, SERIALIZE_TEXT, SERIALIZE_ATTRIBUTE, UNQUOTED_ATTRIBUTE,
│     ASCII_ONLY, ALL; with_ascii, without_ascii, with_nbsp, with_non_ascii, contains
├── Names { None, Basic, All },  Numeric { Decimal, Hex }
├── Error (kind(), position(), parse_error()), ErrorKind { Parse(_), InvalidUtf8, Fmt }
├── ParseError (kind(), position()), ParseErrorKind (code()), Position { offset, line, column }
├── Result<T, E = Error>
├── io (feature std)        DecoderReader, DecoderWriter, EncoderReader, EncoderWriter
├── tokio (feature tokio)   the same four over tokio::io::AsyncRead / AsyncWrite
└── futures_io (feature futures-io)  the same four over futures_io::AsyncRead / AsyncWrite
```

### Decoding

There are two implementations of the tokenizer states, deliberately:

1. **Slice decoder** (`decode*`): scans a complete `&str`, copies the text
   between references directly from the input, and produces `Cow::Borrowed`
   when no reference was replaced (text containing a literal `&` that the
   tokenizer leaves alone, such as `a & b`, is still borrowed). The scanner is
   generic over a private sink (lazy `String` for `Cow`, `String` for
   `_into`, `fmt::Write` for `_to`).
2. **Stream decoder** (`StreamDecoder`): a state machine with one state per
   tokenizer state, fed chunk by chunk. A reference may be split anywhere,
   including inside a name, between `&#` and `x`, or between digits. Its
   memory is fixed: a 32-byte name buffer (the longest name in the table is
   32 bytes with its `;`; buffering stops as soon as the buffered text is not
   a prefix of any name), a saturating `u32` for numeric references, and up
   to 3 bytes of an incomplete UTF-8 sequence for `push_bytes`.

Each is tested against the html5lib cases, and the two are tested against
each other (property tests and a fuzz target with arbitrary chunking).

Strict mode (the default, `ErrorMode::Strict`) fails on the first parse error;
`ErrorMode::Recover` applies the tokenizer's recovery; the `*_report*`
functions recover and hand every parse error, in input order, to the caller.

Positions: every `ParseError` and every positioned `Error` carries a
`Position` with the byte offset (`u64`, so streams over 4 GiB on 32-bit
targets are fine), 1-based line and 1-based column (in Unicode scalar values).
Lines end at LF, CR or CR LF, matching what 13.2.3.5 normalises. The slice
decoder computes line/column lazily with a forward-only cursor, so reporting
stays linear.

### Encoding

`EscapeSet` is a value (bitmask over ASCII, plus U+00A0, plus "every
non-ASCII character"), with named presets for the spec's sets and builder
methods for custom sets (the extension point for "which characters").
`Names` chooses when to use a name: `None` (always numeric), `Basic` (only
`&amp; &lt; &gt; &quot; &apos; &nbsp;`), `All` (the preferred name of any
character that has one, see `name_of`). `Numeric` picks decimal or hex for the
rest; `hex_uppercase` and `hex_min_digits` (clamped to 8) shape hex output.

Presets: `MINIMAL` (= `DEFAULT`, `& < > " '` with names), `SERIALIZE_TEXT` and
`SERIALIZE_ATTRIBUTE` (13.3), `UNQUOTED_ATTRIBUTE` (attribute-safe: valid in
double-quoted, single-quoted and unquoted attribute values, 13.1.2.3),
`ASCII_ONLY` (ASCII output, basic names, hex for the rest) and `NAMED`
(ASCII output, named-preferred, decimal fallback).

Encoding is stateless per scalar value, so `encode_to` on successive `&str`
chunks is already streaming; `StreamEncoder` exists for byte chunks (UTF-8
sequences split across chunks).

### I/O adapters

`DecoderReader<R>` / `EncoderReader<R>` wrap a reader of input bytes and read
out the transformed bytes; `DecoderWriter<W>` / `EncoderWriter<W>` accept input
bytes and write transformed bytes to `W` (call `finish`, or `poll_shutdown` /
`poll_close` in async, to flush a reference still pending at the end). All
share one private `Pipe` (the sans-I/O transform plus an output buffer).
A reader that hits an error first hands on the output produced before
it, then returns the error on every later call; a writer's `finish` (or
`poll_shutdown` / `poll_close`) result is likewise sticky. They return
`std::io::Error`; parse and UTF-8 errors are
`io::ErrorKind::InvalidData` with this crate's `Error` as the inner error
(`get_ref()` / `into_inner()` and `downcast`). `From<Error> for io::Error`
is public.

The async adapters mirror the sync ones name for name, use the same options,
never spawn, require `Unpin` inner streams (wrap in `Box::pin` otherwise; this
avoids `unsafe` pin projection and a pin-project dependency), and depend only
on the trait crates.

### Errors

`Error` is an opaque struct (private representation), `Copy + Eq + Hash +
Send + Sync + 'static`, with `kind()` (a `#[non_exhaustive]` `ErrorKind`),
`position()`, `parse_error()`, and `core::error::Error` (`source()` is the
`ParseError` for parse errors). `ParseErrorKind` has `code()`,
`from_code()` and `FromStr` (error `UnknownErrorCode`). No
variant wraps `io::Error`: the only I/O entry points are `Read`/`Write`/async
trait impls, which must return `io::Error` and wrap this `Error` in it, so
`Error` keeps `Copy`/`Eq`.

### I/O contracts (LIBRARY_STANDARD §3)

- Writers are transactional per call: each bounded feed (≤ 4 KiB) snapshots
  the transform (fixed-size, `Clone`) and the output length, and restores
  both on error, so a `write` / `poll_write` that returns `Err` has accepted
  none of its bytes.
- Every public async `poll_*` call has one budget of 16 inner calls
  (`budget.rs`), shared by every loop in it (a writer's drain, then its inner
  flush or shutdown / close) and charged for each inner call: successful
  short reads and writes, `Interrupted` (retried by writers) and the final
  flush, shutdown or close. Spent, the call wakes the task and returns
  `Pending`, keeping the state (readers: `&#` followed by endless digits;
  writers: a sink taking one byte at a time). A writer's `poll_write` feeds
  at most 4 KiB per call, so its transform work is bounded too.
- Finalisation errors from the *data* are sticky: a codec error (strict
  parse error at the end, input ending inside a UTF-8 sequence) from
  `StreamDecoder::finish` / `StreamEncoder::finish`, writer `finish`,
  `poll_shutdown` or `poll_close` keeps coming back on every retry;
  `reset()` starts a new stream (sans-I/O types only). Errors from the
  *wrapped* writer (`io::Error`) can be retried like `std::io::BufWriter`:
  only the codec result is cached, and each retry drains all pending output
  again (bytes count as written only once the sink accepts them) and calls
  the inner `flush` / `poll_shutdown` / `poll_close` again, returning `Ok`
  only when all of that succeeded. A sink failure inside `write` itself
  (after the input was accepted) leaves that output pending for the next
  call. Tests use one-shot-failing sinks in all three integrations.
- First reservations are capped at 64 KiB and grow with output.
- The encoder never writes a reference its decoder rejects: characters
  without a valid reference (U+0000, U+000D, non-whitespace controls,
  noncharacters) follow `Unrepresentable::{Literal, Replace}` (literal by
  default; `UNQUOTED_ATTRIBUTE`, `ASCII_ONLY` and `NAMED` replace with
  U+FFFD to keep their guarantee), and `&` is in every `EscapeSet`.

## Feature flags

| Feature | Default | Effect |
|---|---|---|
| `std` | yes | `io` adapters, `From<Error> for std::io::Error`. Implies `alloc`. |
| `alloc` | via `std` | `Cow`/`String`/`Vec` APIs (`decode`, `encode`, `_into`, `decode_report`). |
| `tokio` | no | `tokio` module: async adapters over `tokio::io`. Implies `std`. |
| `futures-io` | no | `futures_io` module: async adapters over `futures_io`. Implies `std`. |

Without `alloc` (core only) the crate still offers `decode_to`,
`decode_report_to`, `encode_to`, `encode_display`, `StreamDecoder`,
`StreamEncoder`, `lookup`, `name_of`, `named_references`, and all option and
error types.

Standard integrations left out:

- `serde`: this is not a data format and has no value type. A
  `#[serde(with = "…")]` helper that HTML-escapes a string field would be a
  policy (which context, which set) bolted onto serialisation, and
  deserialising "HTML-escaped strings" is better done explicitly where the
  context is known. Callers can write the two-line helper with `encode_with`
  / `decode_with` if they want it.
- `serde_json`: no JSON mapping exists.
- `tokio-util`: `Encoder`/`Decoder` are for framing messages; character
  reference decoding is a byte-stream transform with no frames. The `tokio`
  `AsyncRead`/`AsyncWrite` adapters compose with `FramedRead` if needed.
- `bytes`: the transforms copy anyway (output differs from input); `Buf`
  support would remove no copies.

Dependencies: `tokio` (no default features; only the `AsyncRead`/`AsyncWrite`
traits and `ReadBuf`, which need no tokio feature) and `futures-io` (`std`),
both from the workspace table, both optional. No other dependency.

## Resource limits

There is nothing to configure, because every path is bounded by construction:

- Time: every entry point is linear in the input. Names are bounded (32
  bytes); runs of digits and of alphanumerics are scanned once; positions are
  computed by a forward-only cursor.
- Stack: no recursion; tested on a 512 KiB thread with megabyte-long names
  and digit runs.
- Memory, slice APIs: output is at most `input.len() * 6 / 5 + 3` bytes for
  decoding (`&nGt;` is 5 bytes and decodes to 6) and at most 12 bytes per
  input byte for encoding (`&#x` + 8 digits + `;` for a 1-byte character;
  this is why `hex_min_digits` is clamped to 8). `decode_report` holds at most
  one `ParseError` per `&` (two for a numeric reference: missing semicolon and
  end state).
- Memory, streaming: `StreamDecoder` and `StreamEncoder` are fixed-size (no
  heap at all). The I/O adapters hold a 4 KiB input buffer and an output
  buffer bounded by the transform of one 4 KiB chunk (≤ 48 KiB for encoding).

## Migration from the 0.1 draft API

| Before | After |
|---|---|
| `decode(&str) -> Result<String, Error>` | `-> Result<Cow<str>>` (`.into_owned()` for a `String`) |
| `decode_with`, `decode_bytes` → `String` | → `Cow<str>` |
| `decode_report(..) -> (String, Vec<ParseError>)` | `(Cow<str>, Vec<ParseError>)` |
| `ParseError { kind, position: usize }` (pub fields) | `kind()`, `position() -> Position { offset: u64, line, column }`, `offset()` |
| `Error::Parse(e)`, `Error::InvalidUtf8 { position }` (enum) | struct `Error` with `kind()` → `ErrorKind::{Parse(k), InvalidUtf8, Fmt}`, `position()`, `parse_error()` |
| `EncodeOptions { escape, form, fallback, .. }` | `{ escape, names, numeric, .. }`: `Form::Named` + `fallback: f` → `names: Names::All, numeric: f`; `Form::Decimal` → `Names::None, Numeric::Decimal`; `Form::Hex` → `Names::None, Numeric::Hex` |
| `EscapeSet::Minimal / NonAscii / All / SerializeText / SerializeAttribute` (enum) | `EscapeSet::MINIMAL / ASCII_ONLY / ALL / SERIALIZE_TEXT / SERIALIZE_ATTRIBUTE` (consts), plus `UNQUOTED_ATTRIBUTE` and builders |
| `encode`, `encode_with` → `String` | → `Cow<str>` |
| `hex_min_digits` unbounded | clamped to 8 |
| option structs exhaustive | `#[non_exhaustive]` (fields still public; use presets and setters) |

No other workspace crate uses this crate, so nothing needs deprecation shims.

## Test plan

- `tests/spec.rs`: every example and rule of the cited sections (the note in
  13.2.5.78, the attribute rule, the C1 table, each error code, positions with
  line/column), the table against `entities.json`, encoding presets, Cow
  borrowing, `_into` / `_to` behaviour, 512 KiB-stack linearity test (now also
  through `StreamDecoder` and the I/O adapters).
- `tests/html5lib.rs`: html5lib-tests tokenizer character reference cases
  (namedEntities, numericEntities, entities): output and error codes, through
  the slice decoder and through `StreamDecoder` split at every byte offset
  (`push_bytes`) and every character boundary (`push`).
- `tests/differential.rs`: 4,000 fixtures generated by
  `tools/reference/html-entities/generate.mjs` with parse5 8.0.1 (a
  WHATWG-conformant HTML tokenizer, used black-box; its own `package.json`
  in that folder) over a seeded corpus, text and attribute contexts: decoded
  text and error codes in order. One expected difference, explained by the
  spec: in attribute values parse5 does not report
  `unknown-named-character-reference` for `&name;` with an unknown name,
  while 13.2.5.79 reports it whatever the return state. (parse5 does not
  expose error offsets at the `&`, so positions are covered by the spec
  tests instead.)
- `tests/properties.rs` (proptest): round trips for every preset and option
  combination, stream == slice under random chunking (str and bytes), Cow is
  borrowed exactly when nothing changed, `_to`/`_into`/`Display` agree with
  the `Cow` APIs, strict == first error of the report, never panics.
- `tests/io.rs`: sync adapters with 1-byte reads/writes, error propagation
  as `InvalidData` with the inner `Error`.
- `tests/async_io.rs`: tokio and futures-io adapters (reader and writer,
  shutdown flushes a pending reference), with tokio-test.
- Feature combinations: `cargo check` for `--no-default-features`,
  `--no-default-features --features alloc`, each feature alone,
  `--all-features`; `cargo +1.85 check --lib` for all-features and
  no-default-features.
- Fuzz targets (`fuzz/`): `decode` (all slice decoders agree), `round_trip`
  (every preset/option), `stream_decode` (arbitrary chunking of bytes vs the
  slice decoder, including reports), `io_adapters` (readers and writers vs the
  slice APIs). Each run ≥ 120 s.
