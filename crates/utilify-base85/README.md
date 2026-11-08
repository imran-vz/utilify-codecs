# utilify-base85

Base-85 encoding and decoding: Adobe Ascii85, the btoa `y` shorthand,
ZeroMQ Z85, RFC 1924 and custom 85-symbol alphabets. Strict by default,
with options for the common lenient variations. `no_std`, streaming
(`std::io`, tokio, futures-io) and serde helpers. Built for Utilify.

- Never panics on input, no `unsafe`, no required dependencies.
- Decoding errors carry the byte offset (bad character, overflowing group,
  misplaced `z`, truncated final group, bad delimiters). Decoding is a
  single pass and reports the first problem in input order, the same way
  from every entry point (slices, streams, async, serde). Unicode-alphabet
  errors also carry the character index.
- Linear time, no recursion; streams run in constant memory.

## Specifications

| Format | Document | Preset |
|---|---|---|
| Ascii85 filter | PostScript Language Reference, 3rd ed. (PLRM) §3.13.3 "ASCII85Encode / ASCII85Decode"; ISO 32000-1 §7.4.3 (PDF `ASCII85Decode`) | `Options::ASCII85`: `~>` EOD marker, lines ≤ 80 |
| `<~ ~>` strings | PLRM 3rd ed. §3.2.2 "ASCII Base-85 Strings" | `Options::ADOBE`: `<~` … `~>`, lines ≤ 80 |
| bare Ascii85 groups | PLRM §3.13.3 groups without EOD marker or line breaks (as embedded in other formats) | `Options::ASCII85_BARE` |
| btoa `y` | btoa 4.2: `y` for four spaces | `Options::BTOA` |
| Z85 | ZeroMQ RFC 32/Z85 | `Options::Z85` |
| Z85, any length | RFC 32 alphabet with Ascii85-style partial groups (extension) | `Options::Z85_PADDED` |
| RFC 1924 | RFC 1924 §4–6 (128-bit addresses) | `rfc1924::{encode, decode}` |
| RFC 1924 alphabet for data | grouped like Ascii85 (extension) | `Options::RFC1924` |

Ascii85 rules implemented: 4 bytes → 5 symbols `!`..`u`, big-endian; `z`
for an all-zero full group (never for a partial group); a final group of n
bytes (1..=3) becomes n + 1 symbols; decoding ignores PostScript white space
(NUL, TAB, LF, FF, CR, SP), rejects `z` inside a group, a final group of a
single symbol, groups above 2^32 − 1, any other byte, a `~` not followed by
`>` and data after `~>`. The filter preset ends with the `~>` EOD marker and
breaks lines "at least once every 80 characters" (§3.13.3); `<~` is only
written for PostScript strings (§3.2.2), never in the filter / PDF form.

Z85 strict rules: data length a multiple of 4, text length a multiple of 5,
no white space, no shorthand, groups above 2^32 − 1 rejected.

Out of scope: the btoa file framing (`xbtoa Begin` / `xbtoa End` lines and
their checksums), which has no published specification, and pre-4.0 btoa.

## Quick start

```rust
# #[cfg(feature = "alloc")] {
use utilify_base85::{Alphabet, ErrorKind, Options};

// The PLRM filter form (also PDF's ASCII85Decode): `~>` EOD, lines <= 80.
assert_eq!(utilify_base85::encode(b"Hello World!"), "87cURD]i,\"Ebo80~>");
assert_eq!(utilify_base85::decode("87cURD]i,\n\"Ebo80~>")?, b"Hello World!");
// PostScript strings and bare groups.
assert_eq!(Options::ADOBE.encode(b"Hello World!")?, "<~87cURD]i,\"Ebo80~>");
assert_eq!(Options::ASCII85_BARE.encode(b"Hello World!")?, "87cURD]i,\"Ebo80");

let frame = [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B];
assert_eq!(Options::Z85.encode(frame)?, "HelloWorld");
assert!(Options::Z85.encode(b"abc").is_err()); // not a multiple of 4
assert_eq!(Options::Z85_PADDED.encode(b"abc")?, "vpAZ");

// Errors carry a kind and the byte offset.
let err = Options::ASCII85.decode("87cU~x").unwrap_err();
assert_eq!(err.kind(), ErrorKind::InvalidEndDelimiter);
assert_eq!(err.position(), Some(4));

// A custom alphabet with `#` as the all-zero shorthand.
let symbols: Vec<u8> = (b'('..=b'|').collect();
let opts = Options::ASCII85_BARE.alphabet(Alphabet::new(&symbols)?).zero_group(Some(b'#'));
assert_eq!(opts.encode([0, 0, 0, 0, 1])?, "#(C");
# }
# Ok::<(), utilify_base85::Error>(())
```

Without allocation (`no_std`, no features):

```rust
use utilify_base85::Options;

let mut text = [0u8; 16];
let n = Options::Z85.encode_to_slice([0x86, 0x4F, 0xD2, 0x6F], &mut text)?;
assert_eq!(&text[..n], b"Hello");

let mut data = [0u8; 4];
let n = Options::Z85.decode_to_slice(&text[..n], &mut data)?;
assert_eq!(data[..n], [0x86, 0x4F, 0xD2, 0x6F]);

// Or format straight into any `fmt::Write`.
assert_eq!(format!("{}", Options::ADOBE.display(b"Hi")?), "<~88/~>");
# Ok::<(), utilify_base85::Error>(())
```

## API overview

| Want | Use |
|---|---|
| `String` / `Vec<u8>` | `Options::encode`, `Options::decode` (`alloc`) |
| append to your buffer | `Options::encode_into`, `Options::decode_into` (`alloc`) |
| fixed buffers | `Options::encode_to_slice`, `Options::decode_to_slice` |
| `Display` / `fmt::Write` | `Options::display` → `Base85Display` |
| sizes | `encoded_len` (exact), `max_encoded_len`, `decoded_len` (exact), `max_decoded_len` |
| `std::io` streams | `EncoderWriter`, `DecoderReader` (`std`) |
| async streams | `tokio::{EncoderWriter, DecoderReader}`, `futures::{…}` |
| serde fields | `serde::{ascii85, ascii85_bare, adobe, btoa, z85, z85_padded, rfc1924}` (+ `::option`) |
| IPv6 addresses | `rfc1924::{encode, encode_to_array, decode}` |
| non-ASCII alphabets | `UnicodeAlphabet`, `UnicodeOptions` (`&str` ↔ bytes) |

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `EncoderWriter` / `DecoderReader`, `From<Error> for std::io::Error` |
| `alloc` | via `std` | the `String` / `Vec` APIs |
| `serde` | no | `serde` helper modules for `#[serde(with = "…")]` |
| `tokio` | no | `tokio::{EncoderWriter, DecoderReader}` over `tokio::io` |
| `futures-io` | no | `futures::{EncoderWriter, DecoderReader}` over `futures_io` |

With `default-features = false` the slice, `Display`, length and RFC 1924
functions work on `core` alone.

### Streaming (`std`)

```rust
# #[cfg(feature = "std")] {
use std::io::{Read, Write};
use utilify_base85::{DecoderReader, EncoderWriter, Options};

let mut w = EncoderWriter::new(Vec::new(), Options::ADOBE)?;
w.write_all(b"Hello World!")?;
let text = w.finish()?;
assert_eq!(text, b"<~87cURD]i,\"Ebo80~>");

let mut r = DecoderReader::new(&text[..], Options::ADOBE)?;
let mut data = Vec::new();
r.read_to_end(&mut data)?;
assert_eq!(data, b"Hello World!");
# }
# Ok::<(), Box<dyn std::error::Error>>(())
```

Stream errors are `std::io::Error`s carrying the codec `Error`
(`ErrorKind::InvalidData`, or `InvalidInput` for option / Z85 length
errors); `utilify_base85::Error::try_from(io_error)` recovers it.

### Async (`tokio`, `futures-io`)

```rust,ignore
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base85::{Options, tokio::{DecoderReader, EncoderWriter}};

let mut w = EncoderWriter::new(socket_tx, Options::Z85_PADDED)?;
w.write_all(&payload).await?;
w.shutdown().await?; // writes the final group

let mut r = DecoderReader::new(socket_rx, Options::Z85_PADDED)?;
let mut data = Vec::new();
r.read_to_end(&mut data).await?;
```

The async adapters mirror the sync ones (same options, buffering and
errors), need `Unpin` streams, and never spawn tasks. `futures::…` is the
same over `futures_io::{AsyncRead, AsyncWrite}` (`close` instead of
`shutdown`). See `examples/tokio.rs`.

### serde

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Keys {
    #[serde(with = "utilify_base85::serde::z85")]
    public: [u8; 32],
    #[serde(with = "utilify_base85::serde::ascii85_bare::option", default)]
    note: Option<Vec<u8>>,
}
# }
```

Any `T: AsRef<[u8]>` serializes, any `T: TryFrom<Vec<u8>>` (`Vec<u8>`,
`[u8; N]`, `Box<[u8]>`) deserializes. Other options:
`serde::serialize_with(&options, …)` / `deserialize_with`.

## Options

Start from a preset and adjust it with the `const fn` builder methods.
`Options::validate` (called by every encoder and decoder) rejects
combinations that would make the text ambiguous.

| Option | What it does | Relation to the specs |
|---|---|---|
| `alphabet(Alphabet)` | the 85 symbols, digit 0 first; `Alphabet::new` takes any 85 distinct ASCII bytes (see `UnicodeAlphabet` for others) | presets: PLRM `!`..`u`, RFC 32 Z85, RFC 1924 §4.2 |
| `zero_group(Option<u8>)` | one character for an all-zero full group | PLRM `z`; must not be a symbol, ignored white space, `<` / `~` with delimiters, or the space shorthand |
| `space_group(Option<u8>)` | one character for a group of four spaces | btoa 4.2 `y`; same restrictions |
| `partial(bool)` | allow a final group of n bytes ↔ n + 1 symbols | PLRM: yes; RFC 32: no (strict multiple-of-4/5 lengths) |
| `delimiters(Delimiters)` | `None`: `~` is an ordinary byte; `End`: encoder ends with `~>`, decoder requires it, no `<~`; `Optional`: decoder accepts `<~` and `~>`, encoder writes none; `Required`: encoder wraps, decoder requires both | `End`: the §3.13.3 / ISO 32000-1 §7.4.3 filter EOD marker; `Required`: PLRM §3.2.2 strings |
| `ignore_whitespace(bool)` | decoder skips NUL, TAB, LF, FF, CR, SP | PLRM: ignored; RFC 32: not allowed |
| `skip_invalid(bool)` | decoder drops every byte that is not a symbol, shorthand or delimiter | lenient extension, off in every preset |
| `line_width(usize)` | encoder breaks lines with `\n` at this width (0: never); `<~` / `~>` are not split | PLRM §3.13.3 filter: a newline "at least once every 80 characters"; 80 in `ASCII85` / `ADOBE`, 0 elsewhere |

Shorthands are written only for full groups and accepted only between
groups; a final group of one symbol and a group above 2^32 − 1 are always
errors.

## Unicode alphabets

`Alphabet` and `Options` work on ASCII bytes (every specified variant, and
the fast path). For alphabets of any 85 distinct Unicode scalar values
(non-Latin letters, symbols, emoji), use `UnicodeAlphabet` with
`UnicodeOptions`: it encodes to `String` (or any `fmt::Write` through
`display`) and decodes from `&str`, with the same group arithmetic (PLRM
§3.13.3) and an optional all-zero-group shorthand that may be any character
outside the alphabet.

```rust
# #[cfg(feature = "alloc")] {
use utilify_base85::{ErrorKind, UnicodeAlphabet, UnicodeOptions};

let emoji: UnicodeAlphabet = ('\u{1F600}'..='\u{1F654}').collect::<String>().parse()?;
let opts = UnicodeOptions::new(emoji).zero_group(Some('∅'));
let text = opts.encode([0, 0, 0, 0, 0xFF])?;
assert_eq!(text, "∅\u{1F651}\u{1F651}");
assert_eq!(opts.decode(&text)?, [0, 0, 0, 0, 0xFF]);

// Errors give the byte offset in the `&str` and the character index.
let err = opts.decode("\u{1F600}x").unwrap_err();
assert_eq!(err.kind(), ErrorKind::InvalidChar { ch: 'x' });
assert_eq!((err.position(), err.char_index()), (Some(4), Some(1)));

// Validation: 85 distinct symbols, shorthand outside the alphabet.
assert_eq!("abc".parse::<UnicodeAlphabet>().unwrap_err().kind(), ErrorKind::AlphabetLength { len: 3 });
let bad = UnicodeOptions::new(emoji).zero_group(Some('\u{1F600}'));
assert_eq!(bad.validate().unwrap_err().kind(), ErrorKind::ShorthandCharInAlphabet { ch: '\u{1F600}' });
# }
# Ok::<(), utilify_base85::Error>(())
```

| `UnicodeOptions` | Default | What it does |
|---|---|---|
| `zero_group(Option<char>)` | `None` | one character for an all-zero full group (like `z`) |
| `partial(bool)` | `true` | final group of n bytes ↔ n + 1 symbols; `false`: RFC 32 strict lengths |
| `ignore_whitespace(bool)` | `false` | decoder skips PostScript white space (NUL, TAB, LF, FF, CR, SP) |
| `skip_invalid(bool)` | `false` | decoder drops every other character |

Each symbol is one `char`: a glyph made of several scalar values (an emoji
with a variation selector, a letter plus a combining mark) cannot be a
symbol. `UnicodeAlphabet::new` / `FromStr` reject a wrong count
(`AlphabetLength`, in characters) and repeats (`DuplicateChar`);
`UnicodeOptions::validate` (run by every encoder and decoder) rejects a
shorthand in the alphabet (`ShorthandCharInAlphabet`) and white space that
the decoder would ignore. Not offered for Unicode alphabets: delimiters,
the space shorthand, line breaking, streams and serde helpers; an
all-ASCII `UnicodeAlphabet` converts back with `to_ascii()` for those.
Decoding is linear (ASCII symbols by table, others by binary search) and
`decode_into` stages output like the ASCII codec.

## Limits

Base-85 needs no configurable limits: decoding is linear with no
recursion; owned decoding produces at most 4 bytes per input byte (the `z`
shorthand; 4/5 without shorthands), the owned decoders stage output locally and append only validated
chunks; encoding at most 5/4 of the input plus
delimiters and line breaks; the stream adapters use fixed buffers (4 KiB in,
about 3 KiB out) whatever the stream length.

## MSRV

Rust 1.85, for every feature combination.

## License

MIT OR Apache-2.0, at your option.
