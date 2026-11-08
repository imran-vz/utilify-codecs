# utilify-csv

CSV as [RFC 4180] specifies it: a streaming reader and writer with
positioned errors and bounded memory, records with borrowed fields,
serde, async (tokio and futures-io), a tokio-util codec, and optional
CSV ⇄ JSON conversion.

- **Strict by default.** CRLF, comma, double quote, equal field counts,
  no control characters ([`ReadOptions::RFC4180`], [`WriteOptions::RFC4180`]).
  Every common dialect is an opt-in relaxation named for what it does.
- **Positioned errors.** Every reader error has the byte offset, line,
  column, record and field ([`Position`]).
- **Bounded.** Every entry point runs in time and memory O(input +
  configured limits); a streaming reader holds one record, at most
  [`ReadOptions::max_record_len`] bytes and [`ReadOptions::max_fields`]
  fields.
- **No `unsafe`**, `no_std` + `alloc` for the core, MSRV 1.85.

```rust
use utilify_csv::{ErrorKind, ReadOptions, StringRecord, Terminator, read};

// Strict RFC 4180.
let rows = read("name,qty\r\n\"Widget, \"\"XL\"\"\",3\r\n")?;
assert_eq!(rows, [["name", "qty"], ["Widget, \"XL\"", "3"]]);

let err = read("a,b\r\n1,2\"\r\n").unwrap_err();
assert_eq!(err.kind(), &ErrorKind::QuoteInUnquotedField);
assert_eq!(
    err.to_string(),
    "quote inside an unquoted field at line 2 column 4 (record 1, field 1, byte 8)"
);

// Streaming, with a relaxed dialect: semicolons, any line break.
# #[cfg(feature = "std")] {
let opts = ReadOptions::RFC4180.delimiter(';').terminator(Terminator::Any);
let mut reader = utilify_csv::Reader::new("id;name\n1;Ada\n".as_bytes(), &opts)?;
assert_eq!(reader.headers()?.unwrap(), &["id", "name"]);
let mut record = StringRecord::new();
while reader.read_record(&mut record)? {
    assert_eq!(record.get(1), Some("Ada"));
}
# }
# Ok::<(), utilify_csv::Error>(())
```

## Feature flags

| Feature | Default | What it adds |
|---|---|---|
| `std` | yes | [`Reader`] over `io::Read`, [`Writer`] over `io::Write`, `from_reader` / `to_writer`, `io::Error` conversions |
| `alloc` | (always) | the `no_std` build: slices, records, [`SliceReader`], [`read`], [`write`], [`Writer`] into `Vec<u8>` |
| `serde` | no | rows into structs and back: [`from_str`], [`to_string`], [`Deserializer`], [`Serializer`], `Reader::deserialize`, `Writer::serialize` |
| `tokio` | no | `tokio::{AsyncReader, AsyncWriter}` |
| `futures-io` | no | `futures::{AsyncReader, AsyncWriter}` (runtime-agnostic) |
| `tokio-util` | no | `codec::CsvCodec` (`Decoder` / `Encoder`, one record per call) and `codec::CsvFrameCodec` (raw record frames) |
| `serde_json` | no | `json::{csv_to_json, json_to_csv, flatten}` over `serde_json::Value` |
| `utilify-js-json` | no | `js::{csv_to_json, json_to_csv, flatten}` over `utilify_js_json::Value` (JavaScript semantics) |

The crate always needs an allocator; without `std` it is `no_std`.

## Reading

| API | Input | Fields |
|---|---|---|
| [`read`], [`ReadOptions::read`], [`ReadOptions::read_bytes`] | `&str`, `&[u8]` | `Vec<Vec<String>>`, every record (header included) |
| [`SliceReader`] | `&'a [u8]`, `&'a str` | records, or serde values borrowing `&'a str` / `&'a [u8]` |
| [`Reader`] | any `io::Read` | [`StringRecord`] (`&str` fields) or [`ByteRecord`] (`&[u8]` fields, any bytes) |
| `tokio::AsyncReader`, `futures::AsyncReader` | `AsyncRead` | as [`Reader`] |
| `codec::CsvCodec` | `BytesMut` frames | [`StringRecord`] |

All readers share one state machine, so they give the same records and
the same errors at the same positions, however the input is chunked.
With [`ReadOptions::has_headers`] (on by default; RFC 4180 §3
`header=present`) the streaming readers return the first record from
`headers()` rather than as a record. Data errors are sticky: every later
read returns the same error, except [`ErrorKind::FieldCount`], which
concerns one record. An I/O error loses nothing: the record being read is
kept and the next read carries on.

## Writing

[`Writer`] writes field by field or record by record to any `io::Write`
(or `Vec<u8>` without `std`), through an 8 KiB buffer; [`write`],
[`WriteOptions::write_into`] and [`WriteOptions::write_fmt`] write
records to text. Every field is checked before it is written: control
characters are refused unless allowed, and records of different lengths
are refused unless [`WriteOptions::flexible`]. [`QuoteStyle`] chooses
when to quote: `Necessary` (the default), `Always`, `NonNumeric`, or
`Never` (which refuses a field that would not read back). A field that
starts with U+FEFF is always quoted, so a BOM-stripping reader keeps it.
A record of one empty field is written as `""` unless
[`WriteOptions::quote_lone_empty_field`] is off (then as an empty line,
which reads back as one empty field but cannot be told from no record).
Writers apply the reader's default limits (`max_record_len`,
`max_fields`), so they never produce what the default reader refuses. A
data error is sticky (every later call, `flush` included, returns it); an
I/O error keeps the unsent bytes for the next call to retry.

```rust
use utilify_csv::{QuoteStyle, WriteOptions, Writer};

let opts = WriteOptions::RFC4180.quote_style(QuoteStyle::NonNumeric);
let mut w = Writer::new(Vec::new(), &opts)?;
w.write_record(["item", "price"])?;
w.write_record(["tea, green", "2.50"])?;
assert_eq!(w.into_inner()?, b"\"item\",\"price\"\r\n\"tea, green\",2.50\r\n");
# Ok::<(), utilify_csv::Error>(())
```

### Separator strings

Field delimiters and record terminators may be strings of several
characters ([`ReadOptions::delimiter_str`], [`ReadOptions::terminator_str`],
[`WriteOptions::delimiter_str`], [`WriteOptions::line_ending_str`]; not in
RFC 4180). Outside quotes the reader ends a field or record where the
first complete separator starts, and a partial match is data; the writer
quotes a field holding a separator, or ending with the start of one that
the next separator written could complete (the exact rule is under
[`QuoteStyle::Necessary`]). The reader takes strings of any length; the
writer's are at most [`WriteOptions::MAX_SEPARATOR_LEN`] (32) bytes, so
that `WriteOptions` stays `Copy`.

```rust
use utilify_csv::{ReadOptions, WriteOptions};

let w = WriteOptions::RFC4180.delimiter_str("||").line_ending_str(";;").flexible(true);
let text = w.write(&[vec!["a|", "b"], vec!["c;;d"]])?;
assert_eq!(text, "\"a|\"||b;;\"c;;d\";;");
let r = ReadOptions::RFC4180.delimiter_str("||").terminator_str(";;").flexible(true);
assert_eq!(r.read(&text)?, [vec!["a|", "b"], vec!["c;;d"]]);
# Ok::<(), utilify_csv::Error>(())
```

### Terminator sets

The reader can end records at any of several terminators
([`ReadOptions::terminators`] for characters,
[`ReadOptions::terminator_strs`] for characters and strings; not in RFC
4180). Each terminator ends one record, so two in a row give an empty
record between them (skipped with `skip_empty_lines`), except CR LF when
the set holds both CR and LF: that is one line break, as with
`Terminator::Any`. Strings follow the separator-string rules. Members may
not overlap the delimiters, the quote or the comment character, nor
contain one another.

```rust
use utilify_csv::ReadOptions;

let r = ReadOptions::RFC4180.terminators(&['\r', '\n', ';']).flexible(true);
assert_eq!(r.read("a\r\nb;c\n;d")?, [["a"], ["b"], ["c"], [""], ["d"]]);
let r = ReadOptions::RFC4180.terminator_strs(&["\n", "<eor>"]);
assert_eq!(r.read("a,b<eor>c,d\n")?, [["a", "b"], ["c", "d"]]);
# Ok::<(), utilify_csv::Error>(())
```

## Serde

Records deserialize into structs by header name (with a header) or by
position (without), into tuples and sequences by position, into maps by
header, and into a single scalar from a one-field record. Fields parse
as `bool` (`true` / `false`), integers, floats, `char`, strings (borrowed
from slice input when the field needs no unescaping), bytes, unit enum
variants by name, `Option` (an empty field is `None`) and newtypes. CSV
has no types, so `deserialize_any` gives the text (what
`#[serde(flatten)]` and untagged enums see). Serializing writes a
struct, map, tuple or sequence of scalars as one record, and the first
struct or map's field names as the header.

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct City<'a> {
    name: &'a str,
    population: u64,
    capital: Option<bool>,
}

let text = "name,population,capital\r\nOslo,709037,true\r\nBergen,291940,\r\n";
let cities: Vec<City> = utilify_csv::from_str(text)?;
assert_eq!(cities[1], City { name: "Bergen", population: 291_940, capital: None });
assert_eq!(utilify_csv::to_string(&cities)?, text);
# }
# Ok::<(), utilify_csv::Error>(())
```

A field that does not parse is an error at its record and field
([`Position`]), and the reader goes on with the next record.

## Async

`tokio::AsyncReader` / `AsyncWriter` and `futures::AsyncReader` /
`AsyncWriter` mirror [`Reader`] and [`Writer`] method for method, with
the same options, limits and errors; they spawn nothing, do a bounded
amount of work per poll (framing, text conversion and encoding are
budgeted), and document their cancel safety (reads and flushes are
cancel-safe; a write cancelled mid-record makes the writer refuse to go
on). Two steps are synchronous because serde cannot be suspended:
`AsyncReader::deserialize_next` deserializes a framed record (bounded by
`max_record_len`; `read_byte_record` is the frame-only alternative), and
`AsyncWriter::serialize` encodes one record into the buffer (await
`ready()` first).

```rust
# #[cfg(feature = "tokio")] {
use utilify_csv::tokio::AsyncReader;
use utilify_csv::StringRecord;

# tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
let mut r = AsyncReader::from_reader(&b"a,b\r\n1,2\r\n"[..]);
let mut rec = StringRecord::new();
while r.read_record(&mut rec).await? {
    assert_eq!(rec, ["1", "2"]);
}
# Ok::<(), utilify_csv::Error>(())
# })?;
# }
# Ok::<(), utilify_csv::Error>(())
```

## JSON

With `serde_json`, `json::csv_to_json` turns CSV into an array of
arrays or of objects keyed by the header, and `json::json_to_csv` writes
an array of objects (nested values flattened into dotted keys by
`json::flatten`), one object, or an array of arrays. `utilify-js-json`
offers the same over `utilify_js_json::Value` with JavaScript semantics
(`js::…`: UTF-16 strings, ECMAScript key order, `JSON.stringify` cells).

With `serde_json`, JSON → CSV column order (and `flatten`'s key order)
follows `serde_json::Map` iteration: sorted by key by default, insertion
order when serde_json's `preserve_order` feature is on. Cargo unifies
that feature across a build, so another crate in the dependency graph can
turn it on.

```rust
# #[cfg(feature = "serde_json")] {
use utilify_csv::JsonToCsvOptions;

// Keys in sorted order, so the columns are the same with or without
// serde_json's `preserve_order`.
let v = serde_json::json!([{"geo": {"lat": 51.5, "lon": -0.1}, "id": 1}, {"id": 2}]);
assert_eq!(
    utilify_csv::json::json_to_csv(&v, &JsonToCsvOptions::RFC4180)?,
    "geo.lat,geo.lon,id\r\n51.5,-0.1,1\r\n,,2\r\n"
);
# }
# Ok::<(), utilify_csv::Error>(())
```

## The specification and the options

RFC 4180, *Common Format and MIME Type for Comma-Separated Values (CSV)
Files*: §2 rules 1–7 and the ABNF for reading and writing; §3 for the
`header` and `charset` parameters and the note that other line breaks
occur.

| Option | Default | Relation to RFC 4180 |
|---|---|---|
| [`ReadOptions::delimiters`] | `,` | §2 rule 4 uses a comma; one or several others are common |
| [`ReadOptions::delimiter_str`] | none | not in RFC 4180: one delimiter of several characters, matched as a whole |
| [`ReadOptions::quote`] | `"` | §2 rules 5–7; `None` turns quoting off |
| [`ReadOptions::terminator`] | CRLF | §2 rule 1; §3 notes other line breaks (`Any` = CR, LF or CRLF; or one custom character) |
| [`ReadOptions::terminator_str`] | none | not in RFC 4180: a terminator of several characters, matched as a whole |
| [`ReadOptions::terminators`], [`ReadOptions::terminator_strs`] | none | not in RFC 4180: any of several terminators ends a record (CR LF once if CR and LF are both in the set) |
| [`ReadOptions::flexible`] | off | §2 rules 3–4 say records "should" have equal field counts |
| [`ReadOptions::lenient_quotes`] | off | relaxes rule 5 and `escaped`: stray quotes are data, text after a closing quote is appended, an unclosed quote ends at the end of input |
| [`ReadOptions::allow_control_chars`] | off | the ABNF excludes U+0000–U+001F (but CR and LF in quoted fields) and U+007F |
| [`ReadOptions::ascii_only`] | off | restricts fields to the ABNF's `TEXTDATA`; off because §3 allows other charsets |
| [`ReadOptions::strip_bom`] | on | a leading U+FEFF is an encoding signature, not data |
| [`ReadOptions::skip_empty_lines`] | off | the ABNF reads an empty line as one empty field |
| [`ReadOptions::comment`] | none | not in RFC 4180: lines starting with the character are skipped |
| [`ReadOptions::has_headers`] | on | §2 rule 3, §3 `header=present` |
| [`ReadOptions::max_record_len`] | 64 MiB | not in RFC 4180: bytes of one record |
| [`ReadOptions::max_fields`] | 2²⁰ | not in RFC 4180: fields of one record |
| `ReadOptions::max_skip_len` | 64 MiB | not in RFC 4180: comment and empty lines skipped before one record |
| [`WriteOptions::quote_style`] | when needed | rule 5 allows quoting any field; rule 6 requires it for delimiter, quote, CR, LF |
| [`WriteOptions::delimiter_str`], [`WriteOptions::line_ending_str`] | none | not in RFC 4180: separators of several characters (≤ 32 bytes) |
| [`WriteOptions::final_line_ending`] | on | §2 rule 2 allows both |
| [`WriteOptions::quote_lone_empty_field`] | on | the ABNF reads an empty line as one empty field, but it cannot be told from no record |
| [`WriteOptions::allow_control_chars`] | off | as for reading |
| [`WriteOptions::flexible`] | off | as for reading |
| [`WriteOptions::has_headers`] | on | the header written from serialized field names |

Where RFC 4180 is silent: any non-control Unicode character is field data
unless `ascii_only` is on; an empty input has no records; and the
writer also quotes a lone empty field (so the record survives; see
[`WriteOptions::quote_lone_empty_field`]) and a field starting with
U+FEFF.

Out of scope: encodings other than UTF-8 for text records (byte records
carry any ASCII-compatible encoding through untouched for the caller to
decode), escape characters such as `\"`, field trimming, and type
inference; none is in RFC 4180.

## Cost and limits

With `n` bytes of input and `d` reader delimiters (prepared once in
O(d log d)); [separator strings](#separator-strings) of `m` characters
add O(m) to the preparation and to memory, and amortised O(1) per
input character:

| Entry point | Time | Memory besides input and result |
|---|---|---|
| [`read`], [`SliceReader`] | O(n + d log d) | the record being read (≤ `L` bytes, 8 bytes per field, 16 more for spans), the header as bytes and text, the caller's reused record |
| [`Reader`], async readers | O(n + d log d) | 8 KiB input buffer + at most 4 × (`L` + 8 × `F`): the record, its text, the header as bytes and as text |
| codec | O(n + d log d), one record per call | the partial record (≤ `L` + 8 × `F`) and its text; defaults `L` = 256 KiB and 256 KiB of skipped input per call (a few ms) |
| [`write`], [`Writer`], async writers, document [`Serializer`] | O(output) | at most 8 KiB + 6 × `L` + 24 × `N`: earlier output, one accepted record, the first serialized record's header, the header names kept and gathered (8 bytes per name), a gathered document record, a formatted field |
| serde | O(record) per record | within the writer's and reader's bounds above |
| `csv_to_json` | O(n + d log d + T), `T` ≤ `max_text_len` (64 MiB) | one record |
| `json_to_csv` | O(N·(1 + min(D, H)) + output) | path trie O(min(N, H)), one slot per column, one frame per level |
| `flatten` | O(N·(1 + min(D, K)) + result) | path trie O(min(N, K)), one frame per level |

(`L` = `max_record_len`, `F` = `max_fields`, `N` the fields of a
serialized header, at most `min(F, L)`; each buffer keeps its
largest size and may hold up to twice that in capacity. `N` the JSON
text length, `D` the flattening delimiter's length, `H` the header
budget, `K` the key budget.) Each limit is checked before the
work or memory it guards: a record's length and field count as it is
read; the JSON depth before a container is entered; a path's length
before a key extends it; a new column or key before it is stored; and
each cell's exact length before it is written. Nothing recurses on the
call stack (deep JSON is walked with an explicit stack on 512 KiB
threads). The adversarial tests in `src/convert/` check these bounds
with deterministic work and memory counters.

## Testing

RFC 4180 §2 examples and the ABNF; the [csv-spectrum] conformance files
(BSD-2-Clause, under `tests/fixtures/csv-spectrum/`); a differential
fixture of random valid files parsed by Python's `csv` module
(`tools/reference/csv/`); the previous reader as an oracle for the
streaming one; every reader against every other under arbitrary
chunking; serde, async and codec round trips; property tests for every
entry point; adversarial inputs for every limit; and cargo-fuzz targets
for reading, writing, serde, streaming, separator strings and both JSON
backends.

## MSRV

Rust 1.85 for the library with every feature combination.

## License

MIT OR Apache-2.0.

[RFC 4180]: https://www.rfc-editor.org/rfc/rfc4180
[csv-spectrum]: https://github.com/max-mapper/csv-spectrum
[`read`]: https://docs.rs/utilify-csv/latest/utilify_csv/fn.read.html
[`write`]: https://docs.rs/utilify-csv/latest/utilify_csv/fn.write.html
[`from_str`]: https://docs.rs/utilify-csv/latest/utilify_csv/fn.from_str.html
[`to_string`]: https://docs.rs/utilify-csv/latest/utilify_csv/fn.to_string.html
[`Deserializer`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.Deserializer.html
[`Serializer`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.Serializer.html
[`Reader`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.Reader.html
[`Writer`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.Writer.html
[`SliceReader`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.SliceReader.html
[`StringRecord`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.StringRecord.html
[`ByteRecord`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ByteRecord.html
[`Position`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.Position.html
[`ErrorKind::FieldCount`]: https://docs.rs/utilify-csv/latest/utilify_csv/enum.ErrorKind.html#variant.FieldCount
[`QuoteStyle`]: https://docs.rs/utilify-csv/latest/utilify_csv/enum.QuoteStyle.html
[`ReadOptions::RFC4180`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#associatedconstant.RFC4180
[`WriteOptions::RFC4180`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#associatedconstant.RFC4180
[`ReadOptions::read`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.read
[`ReadOptions::read_bytes`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.read_bytes
[`ReadOptions::delimiters`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.delimiters
[`ReadOptions::quote`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.quote
[`ReadOptions::terminator`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.terminator
[`ReadOptions::flexible`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.flexible
[`ReadOptions::lenient_quotes`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.lenient_quotes
[`ReadOptions::allow_control_chars`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.allow_control_chars
[`ReadOptions::ascii_only`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.ascii_only
[`ReadOptions::strip_bom`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.strip_bom
[`ReadOptions::skip_empty_lines`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.skip_empty_lines
[`ReadOptions::comment`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.comment
[`ReadOptions::has_headers`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.has_headers
[`ReadOptions::max_record_len`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.max_record_len
[`ReadOptions::max_fields`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.max_fields
[`WriteOptions::quote_style`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.quote_style
[`WriteOptions::final_line_ending`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.final_line_ending
[`WriteOptions::allow_control_chars`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.allow_control_chars
[`WriteOptions::flexible`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.flexible
[`WriteOptions::has_headers`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.has_headers
[`ReadOptions::delimiter_str`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.delimiter_str
[`ReadOptions::terminator_str`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.terminator_str
[`ReadOptions::terminators`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.terminators
[`ReadOptions::terminator_strs`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.ReadOptions.html#method.terminator_strs
[`WriteOptions::delimiter_str`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.delimiter_str
[`WriteOptions::line_ending_str`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.line_ending_str
[`WriteOptions::quote_lone_empty_field`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.quote_lone_empty_field
[`WriteOptions::MAX_SEPARATOR_LEN`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#associatedconstant.MAX_SEPARATOR_LEN
[`QuoteStyle::Necessary`]: https://docs.rs/utilify-csv/latest/utilify_csv/enum.QuoteStyle.html#variant.Necessary
[`WriteOptions::write_into`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.write_into
[`WriteOptions::write_fmt`]: https://docs.rs/utilify-csv/latest/utilify_csv/struct.WriteOptions.html#method.write_fmt
