# utilify-hexdump: library design

## Scope

There is no formal standard for hex dumps. The crate implements the output
formats of three tools as their manual pages describe them, checked byte for
byte against the binaries (reference fixtures under `tests/fixtures/`):

| Format | Specification |
| --- | --- |
| `hexdump -C` (`-v`, `-s`) | macOS `hexdump(1)` (June 29, 2020): `-C`, `-v`, `-s`, `%_p`, EXAMPLES |
| `xxd` (`-c`, `-g`, `-u`, `-a`, `-d`, `-o`/`-s`) | macOS `xxd(1)` (xxd 2025-08-24): OPTIONS, EXAMPLES |
| `od -A x\|o\|d\|n -t x1` (`-v`) | macOS `od(1)` (December 22, 2011): `-A`, `-t`, `-v` |
| `text2pcap` input | `text2pcap(1)` DESCRIPTION and its example; Wireshark User's Guide D.10 |
| Wireshark "Copy Bytes as Hex + ASCII Dump" / "…as Hex Dump" | Wireshark User's Guide §6.2 (tables 6.2–6.4) and "The Packet Bytes Pane"; spacing not specified, so detected, not preset |
| 010 Editor hex text with addresses | 010 Editor manual, Hex Editor Options; the rest assumed, documented on `Layout::editor_010` |
| `Charset::Windows1252` | Unicode Consortium, `VENDORS/MICSFT/WINDOWS/CP1252.TXT` (table version 2.01), generated into `src/cp1252.rs` by `tools/hexdump/generate-cp1252.mjs` (SHA-256 pinned; notice in `NOTICE`) |
| plain hex strings | the eleven delimiter styles of `hex::Delimiter`; `%XX` is RFC 3986 §2.1 |

Covered, both directions: every layout above, plus any layout described by
`Layout` (offset base, width, case and suffix; bytes per line; grouping; gaps;
byte prefix; case; padding; character column with charset and replacement;
repeat squeezing; final length line; line endings). Format detection
(`detect`, `parse_auto`, `decode_any`) keeps all guarantees established in six
review rounds (see README, "Detection"); `tests/detection_grid.rs` is kept
unchanged in substance.

Out of scope, with reasons:

- Other `od`/`hexdump` type specifiers (`-t o2`, `-t d4`, `-e` format
  strings, `-b`, `-c`): these are numeric dumps of multi-byte words, not hex
  dumps; `hexdump -e` is a small formatting language of its own.
- `xxd -b` (bits), `-i` (C include), `-e` (little-endian groups), `-p`
  beyond what `hex` covers (`xxd -p` is `hex` with `Delimiter::Bare` and
  `bytes_per_line(30)`): different output models.
- GNU `od` (its spacing differs from BSD `od`; removed in an earlier round to
  avoid an unverified preset).
- A Wireshark formatting preset: neither the User's Guide nor any
  available binary fixes the spacing of its copies (an extra space after
  the eighth byte appears in the packet bytes pane and, depending on the
  version, in copies; two or three spaces after the offset), so a preset
  would be unverified. Detection infers the spacing instead.
- `text2pcap` beyond one packet of hex offsets and single-spaced bytes
  (preamble lines, `#` comments, text before the offset, `0x`, `-o oct|dec`
  offsets except through `with_offset`, several packets, 2- to 4-byte
  groups): a different input model (a sequence of packets) from a dump of
  one byte string.
- Streaming *detection*: detection compares complete readings of the whole
  text (an `od` dump is octal or hex only once a later offset says so), so it
  needs the text in memory. Streams can be detected on a bounded prefix by the
  caller and then parsed with `DumpReader`.

## Public API (after)

```text
utilify_hexdump
├── Layout, OffsetFormat, CharColumn, Radix, Charset, Squeeze, LineEnding   (alloc)
│     Layout::{hexdump_canonical, xxd, xxd_with, od, text2pcap, editor_010}  const presets
│     Layout::{with_trailing_text, trailing_text}  text after the bytes ignored (text2pcap)
│     Layout::validate() -> Result<()>
│     Layout::{format, format_at, format_into, display} -> Result<_>   (validate first)
│     Layout::{parse, parse_with, parse_into}
├── Hexdump<'a>        lazy Display: format!("{}", Hexdump::new(&bytes))      (alloc)
│     with_layout -> Result<Self>, with_start, write_to(fmt::Write), write_io(io::Write)
├── Dumper             sans-IO streaming formatter: new -> Result, write(&[u8], &mut impl fmt::Write), finish   (alloc)
├── DumpParser         sans-IO streaming parser: new -> Result, parse_line(&str) -> Line<'_>, finish (alloc)
├── DumpWriter<W>      io::Write (new -> Result): bytes in, dump lines out, offsets continue      (std)
├── DumpReader<R>      io::Read over io::BufRead (new -> Result): dump text in, bytes out, `*` lazy (std)
├── ParseOptions, Parsed                                                                          (alloc)
├── detect, detect_with, parse_auto, parse_auto_with, decode_any, decode_any_with                 (alloc)
├── Error, ErrorKind, Position, Result                                                            (core)
├── hex                Delimiter, EncodeOptions, detect_delimiter,
│                      display (lazy Display), encode_to (fmt::Write), decode_to_slice            (core)
│                      encode, encode_into, decode, decode_into                                   (alloc)
│                      EncoderWriter<W>, DecoderReader<R>                                         (std)
├── tokio              DumpWriter, DumpReader; hex::{EncoderWriter, DecoderReader}               (tokio)
├── futures_io         the same over futures_io::{AsyncWrite, AsyncBufRead}                       (futures-io)
└── serde              hex, colon: #[serde(with = "...")] helpers for byte fields                 (serde)
```

- Async types mirror the sync ones name for name: `crate::X` ↔
  `crate::tokio::X`, `crate::hex::X` ↔ `crate::tokio::hex::X` (same for
  `futures_io`). They take the same `Layout` / `ParseOptions` / limits, never
  spawn, and share the sans-IO cores (`Dumper`, `DumpParser`, the hex
  decoder) with the sync types, so the three behave identically. Async
  readers take `AsyncBufRead`, writers `AsyncWrite`; both require `Unpin`
  (no `unsafe`, no pin-projection dependency; wrap `!Unpin` streams in
  `Box::pin`).
- Layouts are validated before anything is written: `Layout::validate`
  rejects (`ErrorKind::InvalidLayout`) a layout whose dumps its own parser
  could not read back (line terminators in any text; offset digits running
  into a digit of their radix; `Squeeze::Repeated` without offsets or a
  final offset line, `Squeeze::XxdNul` without offsets; no padding with a
  character column or a hex digit in the trailer; no offsets, a final
  offset line and no trailing newline). The builders stay infallible
  (`const` presets and chains); `format*`, `display`,
  `Hexdump::with_layout`, `Dumper::new` and every `DumpWriter::new` return
  `Result`, so a writer never touches its destination with an invalid
  layout. A property test over arbitrary layouts (texts drawn from hex
  digits, terminators, `*` and separators) checks that every layout that
  validates round-trips with the default and the strict options, in memory
  and streamed. `Layout::od(None)` is therefore `od -A n -v`: `-A n`
  squeezing writes `*` with no offset to give the count, which nothing can
  read back.
- `Dumper` output errors are sticky: a `fmt::Write` error can leave part of
  a line written, so every later `write` / `finish` fails too (a retry can
  never report a dump with dropped lines as complete). The writers' cores
  write into a `String` and cannot fail; their inner-writer `io::Error`s are
  retryable, the retry writing everything outstanding exactly once.
- Async cooperation: one budget per public `poll_*` call (64 KiB moved or
  examined, every inner call, `Interrupted` and short reads/writes included,
  charged at least 256 bytes), shared by every loop in the call (drain,
  finish, drain, shutdown; fill and decode). Spent, the call wakes the task
  and returns `Pending` with all state in the adapter. A `poll_write` that
  has accepted its chunk returns its length; output the inner writer did not
  take stays pending. Readers feed the decoder no more of the inner buffer
  than the budget has left, the line decoder examines no more than the line
  limit still allows (`max_line_len - read + 2`). A line is scanned
  (characters, UTF-8, offset digits, trailing whitespace) as it arrives and
  only its first bytes, what a line of the layout can have, are kept, so
  completing or ending a line parses work in proportion to the layout's
  line length (charged), and a long line costs no memory; staged output and
  `*` expansion are copied out no more than the budget has left. All adapters are cancel-safe (documented on each).
- Writers finish on `drop` (errors ignored, like `BufWriter`'s flush);
  `finish()` reports errors and returns the inner writer; async writers
  finish in `poll_shutdown`.
- Character columns: `CharColumn` has a gap (`gap_every`, `gap`) like the
  hex area's, written between characters only, so Wireshark's
  `........ ........` is a layout like any other and parsing checks it by
  re-rendering. `Charset::Windows1252` shows `0x80..=0x9f` from the
  generated table (UNDEFINED positions and the soft hyphen are the
  replacement, as in `Latin1`); its characters take up to three UTF-8
  bytes, which the line-length bound counts. Detection tries the column
  in each charset (Latin-1 and Windows-1252 only for non-ASCII text, ASCII
  first) and with and without the gap; the column only verifies, so these
  candidates never read different bytes and cannot make a text
  ambiguous. The first line's column is matched with its trailing spaces
  and tabs and without them, as default parsing ignores them.
- Detection of offset-prefixed dumps with single-spaced bytes (Wireshark,
  `text2pcap`, 010 Editor) builds candidate layouts from the text (offset
  width, case and suffix, the spaces after it, the gap after the eighth
  byte, the bytes per line from the second offset, the character column's
  separator from where the first line's characters begin, a final length
  line) and appends them after the tool presets, so a text the tools read
  keeps its layout; the ambiguity rule is unchanged (readings compared by
  bytes and start). The `text2pcap` reading (trailing text ignored) is
  limited to offsets of at most 6 digits and is not tried when the last
  data line's text starts with two hex digits, so it never reads an `od`
  or `hexdump -C` dump, or a hex-looking character column, differently;
  the property test in `tests/offset_dumps.rs` checks that dumps in these
  layouts are detected without ambiguity, and `tests/detection_grid.rs`
  that the other formats are unchanged.
- `Layout::with_trailing_text` is a layout property, not a parse option:
  it is what the format is (`text2pcap` ignores the text), so a detected
  layout parses the text it was detected from with any options. It
  excludes a character column (`validate`), formats nothing extra, and
  requires a space or tab before the text; the text is never examined
  beyond that character, so streamed and in-memory parsing agree.
- Extension points: `Layout` describes any line-oriented hex layout, and the
  sans-IO `Dumper` / `DumpParser` let other transports (channels, `no_std`
  ring buffers, other runtimes) stream without `std::io`.
- Options: `ParseOptions` and `hex::EncodeOptions` are `#[non_exhaustive]`,
  `Copy`, with `const fn` setters and presets (`ParseOptions::strict()`,
  `ParseOptions::lenient()`). `Layout`, `OffsetFormat` and `CharColumn` hold
  `Cow<'static, str>`, so the tool presets are `const fn` (and `Hexdump::new`
  uses a `static` layout); their `Copy`-field setters are `const fn`.
- Size limits make a line a bounded unit of work. Rendering a line and
  parsing a completed one are each done in units (a text of the layout and
  a few characters when writing; the whole line when parsing, which needs
  its expected rendering), charged to the poll budget. Rather than making
  every unit resumable, the layout's sizes are finite and documented,
  chosen far above any real dump format:
  `Layout::MAX_BYTES_PER_LINE` (4,096; `with_bytes_per_line` and
  `xxd_with` clamp; `xxd` allows 256), `Layout::MAX_OFFSET_WIDTH` (64
  digits; a `u64` needs at most 22, a 128-bit offset 43 in octal) and
  `Layout::MAX_LINE_LEN` (64 KiB: the longest line the layout can produce,
  terminator excluded, counted in bytes from the offset at its widest and
  every byte, separator, text and character; texts a line never holds,
  such as a group separator without grouping, are not counted;
  `hexdump -C` at 4,096 bytes a line needs about 17 KiB). `validate`
  checks them, so every formatter refuses an oversized layout; the
  parsers check them too (`DumpParser::new`, every `DumpReader::new` and
  `Layout::parse*` return `ErrorKind::InvalidLayout`), with the same bound
  setting how much of a streamed line the parser keeps and examines
  (`max_line_len` is still checked on top). One unit is therefore at
  most one line: a poll overshoots its budget by at most one line's
  parsing or one text when rendering. Measured at the limits (64-digit
  offsets, 4,096 bytes a line, 62 KiB lines, 16 MiB `max_line_len`;
  valid, wrong, and 8 MiB garbage lines): at most 0.64 MB allocated and
  under 2 ms per poll (before: 88 MiB and 700 ms for one poll).
- The bytes-per-line and line-length limits are per layout
  (`LayoutLimits`, set with `Layout::with_limits`), with the constants
  above as `LayoutLimits::DEFAULT`, so existing callers see no change
  (the builders still clamp to 4,096, and the same layouts are refused).
  Raising the default instead was rejected: it would change what
  `with_bytes_per_line` and `xxd_with` return and accept layouts that are
  refused today, and raise the documented per-poll overshoot for every
  caller. A caller opting in pays the per-line costs it chose: a writer
  keeps O(bytes per line) (the line being filled, the previous one when
  squeezing), a reader keeps at most 4 × (longest line + 2) bytes of a
  line, and that one line's parsing is what an async poll may overshoot
  (about 11 bytes allocated per line byte, measured at 65,536 bytes a
  line). The setters clamp to `LayoutLimits::MAX` (1 Mi bytes, 16 MiB a
  line): `max_line_len` already counts every byte of a line with
  saturating arithmetic, and the ceiling keeps 4 × (`max_line_len` + 2)
  far inside a 32-bit `usize`; offsets are `u64` and wrap at `u64::MAX`
  whatever the width, and `MAX_OFFSET_WIDTH` (the renderer's 64-digit
  buffer) is not configurable. `with_limits` does not re-clamp the width
  (it cannot recover a width clamped earlier, and silently narrowing would
  change the dump): set the limits first, and a layout wider than its
  limits is `InvalidLayout`. Detection keeps to the default limits.
- Writers: `Dumper`'s adapter path takes no more input per call than the
  8 KiB chunk and the work allowance have left, so a `write` returns at
  most 8 KiB whatever the line width.
- `tokio` readers do not initialise a caller's whole `ReadBuf`: a read
  fills at most its budget, using the buffer's initialised part, or else
  initialising 8 KiB of it, charged to the budget (so a 64 MiB
  uninitialised buffer at the end of the input costs 8 KiB, not 64 MiB).

## Errors

`Error` is a struct: `kind() -> ErrorKind` (`#[non_exhaustive]`, `Copy`,
payload such as the expected and found characters or offsets),
`position() -> Option<Position>` (`line`, `column` (1-based, in characters),
`offset` (byte offset in the input)), plus `line()`, `column()`, `offset()`
shortcuts. `Display`, `core::error::Error` (with `source()` for I/O errors),
`Clone`, `PartialEq`, `Eq`, `Send + Sync + 'static`. With `std`,
`ErrorKind::Io(io::ErrorKind)` wraps an `io::Error` (kept as `source()`, in an
`Arc` so the error stays `Clone`); `From<Error> for io::Error` (kind
`InvalidData`, or the original I/O error) and `From<io::Error> for Error`
(recovers a crate error wrapped by a reader). New kinds: `LineTooLong`,
`InvalidUtf8` (readers), `BufferTooSmall` (`hex::decode_to_slice`).
`type Result<T, E = Error>`.

## Feature flags

| Feature | Default | Enables |
| --- | --- | --- |
| `std` | yes | `alloc`; `DumpWriter`, `DumpReader`, `hex::{EncoderWriter, DecoderReader}`, `Hexdump::write_io`, `io::Error` conversions |
| `alloc` | (via `std`) | layouts, formatting, parsing, detection, `Vec`/`String` hex APIs |
| `tokio` | no | `std`; `crate::tokio` async adapters |
| `futures-io` | no | `std`; `crate::futures_io` async adapters |
| `serde` | no | `alloc`; `crate::serde::{hex, colon}` field helpers |

Without features the crate is `no_std` without `alloc`: `Error`, and the
plain-hex core (`hex::display`, `hex::encode_to`, `hex::decode_to_slice`,
`hex::detect_delimiter`, `Delimiter`, `EncodeOptions`).

Omitted standard integrations:

- `serde` as a data format or value type (not applicable): a hex dump is a
  text rendering of bytes, not a data model; there is nothing for a
  `Serializer` to map structs, sequences or maps onto, and no value type to
  derive for. The feature offers only `with` helpers for byte
  fields, which LIBRARY_STANDARD §2 asks of encodings (the `hex` module is
  one) (bare hex and colon-separated, the common forms in configuration
  files: digests, fingerprints, MAC addresses). Layout types are not
  `Serialize`: their representation is a builder's internals, and a
  deserialised layout would bypass nothing the builders check today but would
  freeze the field set.
- `serde_json`: no JSON mapping exists.
- `tokio-util` codecs: dumps do not frame messages; a dump is one document.
- `bytes`: no copy it would remove (output is text produced line by line).

Dependencies: none by default; `serde`, `tokio`, `futures-io` from the
workspace table, all optional.

## Resource limits

| Entry point | Limits |
| --- | --- |
| `Layout::parse*`, `parse_auto*`, `decode_any*` | `ParseOptions::max_len` (16 MiB) on decoded length; whole text validated before `*` lines expand; allocation failure is `TooLarge`; detection compares readings without expanding (unchanged) |
| `DumpParser`, `DumpReader`, async readers | `max_len` (raised as `TooLarge` at the line that crosses it, since a stream cannot be validated ahead); `ParseOptions::max_line_len` (64 KiB, terminator `\n` / `\r\n` excluded, checked before a line is buffered or copied — `DumpParser::parse_line` included; only in-memory parsing is exempt) limits the line; the readers keep only a line's first bytes (what a line of the layout can have), and `*` repeats are generated lazily, so memory is one layout line plus one repeated line whatever `max_len` and `max_line_len` are |
| `Layout` (checked by every formatter, parser and reader) | `MAX_BYTES_PER_LINE` 4,096 (clamped), `MAX_OFFSET_WIDTH` 64, `MAX_LINE_LEN` 64 KiB (`InvalidLayout`); the first and last are the default `LayoutLimits`, configurable per layout up to `LayoutLimits::MAX` (1 Mi bytes, 16 MiB a line) |
| `Dumper`, `DumpWriter`, async writers, `Hexdump` | memory O(bytes per line) (≤ the layout's `LayoutLimits::max_bytes_per_line`); writers encode at most 8 KiB of input per `write` call, so their output buffer is bounded |
| `hex::decode*`, `hex::DecoderReader` | output ≤ input / 2; the streaming decoder holds at most 8 KiB plus a 5-byte look-ahead |
| async adapters (cooperative) | every `poll_*` call stops after 64 KiB of work, each inner call counting at least 256 bytes (≤ 256 inner calls), wakes the task and returns `Pending`, keeping its state; one unit (a text, or one line's parsing, ≤ 4 × (the layout's `max_line_len` + 2) bytes examined) may overshoot; `tokio` reads initialise ≤ 8 KiB of an uninitialised buffer |
| output buffers | grow with validated output: `hex::decode`, `Layout::parse*` and detection reserve nothing from the input's length; `format`/`format_at` reserve at most 64 KiB up front; `format_into` and `decode_into` never grow a caller's buffer ahead of the output |

All work stays linear in input plus output; nothing recurses (the 512 KiB
stack test is kept).

## Migration from the current API

- `Error` enum → `Error` struct + `ErrorKind`: match on `e.kind()`;
  `line()`/`column()` unchanged; `offset()` new.
- `OffsetFormat`, `CharColumn`, `ParseOptions`, `EncodeOptions`, `Parsed` are
  `#[non_exhaustive]`: build them with constructors and setters
  (`OffsetFormat::hex(8).with_suffix(":")`, `CharColumn::hexdump()`), not
  struct literals. String fields are `Cow<'static, str>`.
- `Radix`, `Charset`, `Squeeze`, `hex::Delimiter` are `#[non_exhaustive]`.
- `Layout::with_bytes_per_line` / `xxd_with` clamp to `MAX_BYTES_PER_LINE`
  (4,096). Layouts over `MAX_OFFSET_WIDTH` (64) or `MAX_LINE_LEN` (64 KiB)
  are `ErrorKind::InvalidLayout`. `DumpParser::new` and every
  `DumpReader::new` (sync, tokio, futures-io) return `Result`.
- `Layout::parse*`, `detect*`, `hex::encode`/`decode` keep their names and
  behaviour. `Layout::format*` / `display`, `Hexdump::with_layout`,
  `Dumper::new` and `DumpWriter::new` (sync and async) now return `Result`
  (only `ErrorKind::InvalidLayout`; the presets always succeed).
  `Layout::od(None)` no longer squeezes.

## Test plan

- Kept: man-page examples, macOS reference fixtures, error positions,
  property round trips, never-panics, 512 KiB stack, linear time, and the
  detection grid (sampled by default; exhaustive and wide scans `#[ignore]`d).
- Streaming equivalence (proptest): `DumpWriter`/`Dumper`/`Hexdump` output
  equals `format_at` under random write splits; `DumpReader` over a reader
  returning random short reads equals `parse_with` (same bytes or the same
  error, except that a stream reports `TooLarge` where it crosses the limit);
  `hex::EncoderWriter`/`DecoderReader` equal `encode`/`decode`, errors
  included; the old char-based `hex::decode` is kept in the tests as an
  oracle for the new byte-driven decoder.
- Async: tokio and futures-io adapters against the sync results, with
  pending-heavy readers/writers; `tests/cooperative.rs` checks that no poll
  makes more than 256 inner calls on one-byte and `Interrupted`-heavy
  sinks, that every `Pending` wakes, that shutdown retries after an inner
  error write everything exactly once, and that readers take one budget of
  an 8 MiB buffer per poll.
- Size limits (`tests/async_budget.rs`): oversized layouts (offset width
  8 Mi and 65, a 4,096-byte line with a 16-byte prefix, a 64 KiB
  separator, four-byte replacement characters) are refused by every
  constructor, sync, tokio and futures-io; the widest layout allowed
  parses in polls of under 2 MiB and 200 ms, valid or not, under a
  16 MiB `max_line_len`; 64-digit offsets render within the budget;
  `bytes_per_line(65536)` writes take ≤ 8 KiB; a tokio read into a
  64 MiB uninitialised buffer initialises ≤ 8 KiB.
- Layout limits (`tests/limits.rs`, `raised_limits_stay_cooperative`):
  defaults and clamping unchanged; 65,536-byte lines round-trip through
  every formatter, parser and reader (sync and async, offsets wrapping);
  a layout over its limits (or lowered limits) is refused everywhere; the
  ceiling refuses a 1 Mi-byte line over 16 MiB; a proptest over widths
  4,097 to 65,536; async polls stay within the budget and line-sized
  memory. The `layout` fuzz target gives some layouts small limits and
  checks no line exceeds them.
- Allocation (counting allocator, `tests/alloc.rs`): invalid 8 MiB texts
  allocate nothing for their claimed output; a squeezed 1 MiB dump
  reserves ≤ 64 KiB; `format_into` leaves a roomy caller buffer's capacity
  alone.
- Layout validation: every rule, every formatting entry point refusing
  before writing, and the arbitrary-layout round-trip property.
- serde: round trips through `serde_json` for `Vec<u8>`, `[u8; N]`, errors.
- Feature checks: no features, `alloc`, each feature alone, all features;
  `cargo +1.85 check --lib` for no features and all features; clippy
  `--all-targets` and `rustdoc -D warnings` in every one of those
  configurations (test files are gated by the features they need;
  `tests/core.rs` runs without any; doc links to gated items fall back to
  docs.rs URLs).
- Fuzz: `parse`, `detect`, `hex_decode`, `round_trip` (kept), plus
  `stream_parse` (`DumpReader` over short reads against `parse_with`),
  `stream_format` (`Dumper`, `DumpWriter`, `Hexdump` against `format_at`
  under uneven splits and start offsets), `hex_stream`
  (`hex::EncoderWriter` / `DecoderReader` against `encode` / `decode`,
  errors included) and `serde` (the helpers against `hex::decode`, round
  trips); 150 s each.
- Examples: `dump` (`DumpWriter`), `undump` (`DumpReader`, detection),
  `tokio_dump`, `futures_hex` (all four futures-io adapters, no runtime),
  `fingerprint` (serde helpers).
