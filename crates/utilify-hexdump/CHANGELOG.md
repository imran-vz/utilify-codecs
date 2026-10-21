# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - unreleased

### Added

- `Layout::validate` and `ErrorKind::InvalidLayout`: a layout whose dumps
  its parser could not read back is refused before anything is written.
  `Layout::{format, format_at, format_into, display}`,
  `Hexdump::with_layout`, `Dumper::new` and the `DumpWriter::new`s return
  `Result`. `Layout::od(None)` is `od -A n -v` (squeezing without offsets
  loses the repeat count).
- Size limits on layouts, so a line is a bounded unit of work:
  `Layout::MAX_OFFSET_WIDTH` (64), `Layout::MAX_LINE_LEN` (64 KiB, the
  longest line a layout can produce) and `Layout::MAX_BYTES_PER_LINE`
  (now 4,096, still clamped). `validate` and therefore every formatter
  checks them; `DumpParser::new` and every `DumpReader::new` (sync,
  tokio, futures-io) now return `Result` and refuse an oversized layout
  with `ErrorKind::InvalidLayout`, as do `Layout::parse*`.
- A writer's `write` takes at most 8 KiB, whatever the line width.
- `tokio` readers initialise at most 8 KiB of an uninitialised `ReadBuf`
  per read (charged to the budget) instead of the whole buffer.
- Async adapters do bounded work per `poll_*` call (64 KiB, each inner call
  counting at least 256 bytes, shared by drain, flush and shutdown) and are
  documented as cancel-safe; a write returns once its chunk is accepted.
  The budget covers rendering, `*` expansion, line parsing (at the end of
  the input too) and the inner flush and shutdown; no inner write is
  offered more than the budget has left.
- The readers scan a line as it arrives and keep only its first bytes, so
  memory follows the layout's line length, not `max_line_len`.
- `Dumper` output errors are sticky.
- Outputs grow with validated output instead of the input's length.

- `Layout`: configurable hex dump layouts (offset base/width/case/suffix,
  bytes per line, grouping, gaps, byte prefix, case, padding, character
  column with charset and replacement, repeat squeezing, final length line,
  line endings) with `const` presets `hexdump_canonical` (`hexdump -C`),
  `xxd` / `xxd_with` (`-c`, `-g`, `-u`) and `od` (BSD
  `od -A x|o|d|n -t x1`); formatting from any start offset, wrapping at
  `u64::MAX`. `Layout::MAX_BYTES_PER_LINE` (4,096) caps the line width.
- Formatting: `Layout::{format, format_at, format_into, display}`, the lazy
  `Hexdump` `Display` wrapper (`write_to` any `fmt::Write`, `write_io` any
  `io::Write`), and the sans-IO streaming `Dumper` (offsets continue
  across calls).
- Strict parsing of any layout (`Layout::{parse, parse_with, parse_into}`)
  with `*` expansion and `ParseOptions` for case, trailing whitespace, the
  character column, the final length line, the start offset, the decoded
  length (`max_len`, default 16 MiB) and the streamed line length
  (`max_line_len`, default 64 KiB, terminator excluded; enforced by
  `DumpParser` and the readers before a line is buffered); presets `ParseOptions::strict` and
  `ParseOptions::lenient`. The whole text is validated before repeats are
  expanded; allocation failure is an error. The sans-IO `DumpParser`
  parses line by line and yields repeats without expanding them.
- `detect`, `parse_auto`, `decode_any` and their `*_with` variants.
  Detection ignores readings that yield no bytes, compares readings by
  bytes and start offset without expanding repeats (the output limit never
  resolves an ambiguity), reads `xxd` lines with offsets of any width and
  decimal offsets, reads dumps starting with a `\r\n` line as CRLF, works
  out a lone short `xxd` line's columns and group size from its separators
  and padded width (at most three layouts per offset radix), and takes the
  letter case from the hex area only. `decode_any` reports a text that is
  both a dump and plain hex with different bytes as ambiguous.
- `hex`: plain hex strings with eleven delimiter styles and line wrapping;
  strict decoding with delimiter detection; allocation-free `display`,
  `encode_to` and `decode_to_slice`; `encode_into` / `decode_into`;
  `encoded_len`; `Delimiter: FromStr + Display`.
- `std`: `DumpWriter` and `DumpReader` (lazy `*` expansion, memory bounded
  by one line), `hex::EncoderWriter` and `hex::DecoderReader`;
  `std::io::Error` conversions both ways.
- `tokio` and `futures-io`: the same four adapters in
  `utilify_hexdump::tokio` and `utilify_hexdump::futures_io`.
- `serde`: `utilify_hexdump::serde::{hex, colon}` helpers for byte fields.
- `no_std` support: `alloc` for layouts, formatting, parsing and detection;
  without it, `Error` and the plain-hex core.
- `Error` with `kind()` (`ErrorKind`) and `position()` (`Position`: line,
  column in characters, byte offset); `source()` for I/O errors.
