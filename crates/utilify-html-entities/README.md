# utilify-html-entities

HTML character references (`&amp;`, `&#233;`, `&#x1F600;`) as defined by the
WHATWG HTML Living Standard: a decoder that follows the tokenizer's
character reference states exactly, reports every parse error with its
position, and works on whole strings or on chunked streams; and a
configurable encoder. `no_std`, no dependencies by default.

```rust
use utilify_html_entities::{decode, decode_with, encode, encode_with, DecodeOptions,
                            EncodeOptions};

// Strict by default: any parse error is an error.
assert_eq!(decode("Tom &amp; Jerry&#x2019;s").unwrap(), "Tom & Jerry’s");
assert!(decode("&copy 2024").is_err());

// The tokenizer's recovery: what a browser displays.
assert_eq!(decode_with("&copy 2024 &#150; &notit;", &DecodeOptions::RECOVER).unwrap(),
           "© 2024 – ¬it;");

// Encoding.
assert_eq!(encode("<p class=\"x\">"), "&lt;p class=&quot;x&quot;&gt;");
assert_eq!(encode_with("naïve ☕", &EncodeOptions::ASCII_ONLY), "na&#xef;ve &#x2615;");
assert_eq!(encode_with("naïve ☕", &EncodeOptions::NAMED), "na&iuml;ve &#9749;");
```

Decoding and encoding return `Cow<str>`, borrowing the input when nothing
changes.

## Specification

[HTML Living Standard](https://html.spec.whatwg.org/), as of October 2026:

- 13.2.5.77 Character reference state, 13.2.5.78 Named character reference
  state (longest match, legacy names without `;`, the attribute-value rule),
  13.2.5.79 Ambiguous ampersand state, 13.2.5.80 to 13.2.5.83 numeric
  (decimal and hexadecimal) states, 13.2.5.84 Numeric character reference end
  state (U+0000, surrogates and values above U+10FFFF become U+FFFD; C1
  controls are remapped through the Windows-1252 table).
- 13.2.2 Parse errors: the eight character reference error codes
  ([`ParseErrorKind::code`]).
- 13.3 Serializing HTML fragments, "escaping a string"
  ([`EscapeSet::SERIALIZE_TEXT`], [`EscapeSet::SERIALIZE_ATTRIBUTE`]).
- 13.1.2.3 Attributes, the unquoted attribute value syntax
  ([`EscapeSet::UNQUOTED_ATTRIBUTE`]).
- 13.5 Named character references: all 2,231 entries of `entities.json`.

Out of scope: tokenizing markup (the decoder works on a string the caller
knows is text content or an attribute value), the input stream preprocessing
of 13.2.3.5 (newline normalisation is a document-level step, not part of
character references), and non-UTF-8 input (transcode first). See
`DESIGN.md`.

## Decoding

| Option | Values |
|---|---|
| `context` | `Context::Text` (default), `Context::Attribute`: `&not=` and `&notx` stay as written inside attribute values |
| `errors` | `ErrorMode::Strict` (default): the first parse error is an [`Error`] with its position; `ErrorMode::Recover`: the tokenizer's recovery |

`DecodeOptions::STRICT` (the default) and `DecodeOptions::RECOVER` are the
two text-context presets; `.attribute()` switches either to attribute values.

| Function | Output |
|---|---|
| [`decode`], [`decode_with`], [`decode_bytes`] | `Result<Cow<str>>` |
| [`decode_into`] | appends to a `String` (unchanged on error) |
| [`decode_to`] | any `core::fmt::Write`, no allocation |
| [`decode_report`], [`decode_report_to`] | recovers and returns / calls back with every [`ParseError`] |
| [`StreamDecoder`] | chunked `&str` or `&[u8]` input; references and UTF-8 sequences may span chunks |
| [`io::DecoderReader`], [`io::DecoderWriter`] | `std::io` |
| [`tokio::DecoderReader`], [`futures_io::DecoderReader`], and writers | async |

Errors carry a [`Position`]: byte offset, line and column (1-based; lines end
at LF, CR or CR LF; columns count scalar values) of the reference's `&`.

Numeric references are decoded one at a time, as the tokenizer does: a UTF-16
surrogate pair written as two references (`&#xD83D;&#xDE00;`) gives two
U+FFFD characters and two `surrogate-character-reference` errors, not U+1F600.

## Encoding

[`EncodeOptions`] chooses which characters to escape ([`EscapeSet`]), when to
use names ([`Names`]: `None`, `Basic` for `&amp; &lt; &gt; &quot; &apos;
&nbsp;`, or `All`), the numeric form for the rest ([`Numeric`]), hex case and
zero-padding (`hex_min_digits`, at most 8).

| Preset | Escapes | Writes |
|---|---|---|
| `MINIMAL` (default) | `& < > " '` | names |
| `SERIALIZE_TEXT` | `& U+00A0 < >` (13.3) | names |
| `SERIALIZE_ATTRIBUTE` | `& U+00A0 " < >` (13.3) | names |
| `UNQUOTED_ATTRIBUTE` | the above plus `' = `` ` `` and ASCII whitespace: safe in any attribute value | basic names, decimal |
| `ASCII_ONLY` | minimal plus all non-ASCII | basic names, hex |
| `NAMED` | minimal plus all non-ASCII | a name where one exists, decimal |

`EscapeSet` can also be built by hand (`EscapeSet::NONE.with_ascii(b'=')`,
`.with_nbsp(true)`, `.with_non_ascii(true)`).

The spec doesn't rank the names of a character, so [`name_of`] uses a fixed
preference: HTML 4.01 names first, then the shortest, then names without
capitals, then byte order (`&amp;`, `&nbsp;`, `&uml;`, `&hellip;`).

Every reference ends with `;` and is valid, so output always decodes without
parse errors. `&` is always escaped. Characters with no valid reference
(U+0000, U+000D, non-whitespace controls, noncharacters) are written as they
are ([`Unrepresentable::Literal`], the default, lossless) or as U+FFFD
([`Unrepresentable::Replace`], used by `UNQUOTED_ATTRIBUTE`, `ASCII_ONLY`
and `NAMED` so their guarantees hold).

| Function | Output |
|---|---|
| [`encode`], [`encode_with`] | `Cow<str>` |
| [`encode_into`] | appends to a `String` |
| [`encode_to`], [`encode_display`] | any `core::fmt::Write`; a `Display` value for `format!` |
| [`StreamEncoder`] | chunked `&[u8]` input (UTF-8 split anywhere) |
| [`io::EncoderReader`], [`io::EncoderWriter`], async equivalents | `std::io`, tokio, futures-io |

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | [`io`] adapters, `From<Error> for std::io::Error`; implies `alloc` |
| `alloc` | via `std` | the `Cow` / `String` / `Vec` functions |
| `tokio` | no | [`tokio`] module: adapters over `tokio::io::AsyncRead` / `AsyncWrite` |
| `futures-io` | no | [`futures_io`] module: adapters over `futures_io::AsyncRead` / `AsyncWrite` |

With no features the crate is `no_std` without `alloc`: `decode_to`,
`decode_report_to`, `encode_to`, `encode_display`, the stream types, `lookup`,
`name_of` and `named_references` remain. There is no `serde` feature: the
crate has no data model to serialise (see `DESIGN.md`).

### Streaming

```rust
use utilify_html_entities::{DecodeOptions, StreamDecoder};

let mut d = StreamDecoder::new(DecodeOptions::STRICT);
let mut out = String::new();
for chunk in [&b"caf&eac"[..], b"ute; \xE2\x98", b"\x95 &#x1F6", b"00;"] {
    d.push_bytes(chunk, &mut out).unwrap();
}
d.finish(&mut out).unwrap();
assert_eq!(out, "café ☕ 😀");
```

### `std::io`

```rust
use std::io::Read;
use utilify_html_entities::{io::DecoderReader, DecodeOptions};

let mut text = String::new();
DecoderReader::new(&b"Fish &amp; Chips"[..], DecodeOptions::STRICT)
    .read_to_string(&mut text)
    .unwrap();
assert_eq!(text, "Fish & Chips");
```

A `write` that fails has accepted none of its bytes. If `finish` fails
because of the data (a parse error, truncated UTF-8) it keeps failing with
that error; if it fails because the wrapped writer did, calling it again
writes all pending output, flushes again, and returns `Ok` only once
everything was written (like `std::io::BufWriter`). The same holds for
`shutdown` / `close` in async. Parse and UTF-8 errors surface as `io::ErrorKind::InvalidData` with this
crate's [`Error`] inside (`get_ref()` / `downcast_ref`).

### Async

```rust
# #[cfg(feature = "tokio")]
# tokio_test::block_on(async {
use tokio::io::AsyncWriteExt;
use utilify_html_entities::{tokio::EncoderWriter, EncodeOptions};

let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::SERIALIZE_TEXT);
w.write_all("1 < 2 & 3".as_bytes()).await.unwrap();
w.shutdown().await.unwrap(); // `close()` for futures-io
assert_eq!(w.into_inner(), b"1 &lt; 2 &amp; 3");
# });
```

The async adapters mirror the `io` ones name for name and need `Unpin`
streams. Readers yield (`Pending` after waking the task) after 16 inner
reads that produce no output. See `examples/` for runnable versions.

## Limits

Nothing to configure: every entry point runs in linear time with no
recursion. `StreamDecoder` and `StreamEncoder` use a fixed amount of memory
(a 32-byte name buffer, the longest name in the table); the I/O adapters
hold a 4 KiB input buffer and the output of one 4 KiB chunk (at most 12
output bytes per input byte when encoding).

## Tests

Spec vectors by section (`tests/spec.rs`), the html5lib-tests tokenizer
cases for character references through the slice decoder and through the
stream decoder split at every offset (`tests/html5lib.rs`), a differential
test against parse5 (`tests/differential.rs`), property tests, I/O and async
tests, and `cargo-fuzz` targets in `fuzz/`.

## Data

`src/table.rs` is generated by `tools/html-entities/generate.mjs` from
WHATWG's `entities.json` (CC BY 4.0, see `NOTICE`), with the HTML 4.01
entity sets used only to choose preferred names.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0. The named reference data is CC BY 4.0 (WHATWG); see
`NOTICE`.
