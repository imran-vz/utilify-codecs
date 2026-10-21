# utilify-codepages: design

## Scope

The code-page-by-number library: text conversion between Unicode and the
legacy encodings Windows identifies by code page number, each with its
published mapping (README, "Mappings"): Windows ANSI, OEM/DOS, ISO/IEC 8859,
EBCDIC, Mac OS, CJK double-byte (932, 936, 949, 950, Johab 1361, the Taiwan
pages 20000-20005, EUC), GB18030, ISO-2022-JP (50220/50221/50222), ISO-2022-KR,
ISO-2022-CN, HZ, ISCII (IS 13194:1991), KOI8, IA5, T.61, ISO 6937, UTF-7
(RFC 2152), UTF-8 (RFC 3629), UTF-16 (RFC 2781), UTF-32 and US-ASCII. Where
the WHATWG Encoding Standard is the published definition of a page's
encoding (54936 GB18030, §10.2; 50220 ISO-2022-JP, §12.2), the page follows it,
except where the page's own table decides (ISO-2022-JP does not write U+2212
as U+FF0D). 51932 is EUC-JP as Windows implements it: no JIS X 0212 (IANA
CP51932 registration).

A number always means that page's published table, never a web encoding of
a similar name: 28591 is ISO 8859-1 (not windows-1252), 20936 is Windows'
GB 2312 table (not GBK), 20932 is Windows' JIS X 0208/0212 table (not
WHATWG EUC-JP), and so on. (The `codepage` crate's number mapping folds
28591/28599/28601 into windows-125x and 20932/20936/20949/51936/51949 into
WHATWG encodings; for those numbers this crate gives the page itself.)

Web behaviour is out of scope: for the WHATWG Encoding Standard (labels,
browser-compatible decoders and encoders) use `encoding_rs`. The README says
so first. This crate does not depend on it (its MSRV, 1.88, is above ours).

Name lookup: `CodePage::from_name` accepts the Windows (.NET) name of a page
(Microsoft "Code Page Identifiers"), the names and aliases of the IANA
Character Sets registry entries that denote the page, and the forms `cpN`,
`windows-N`, `x-cpN` and, for OEM and EBCDIC pages, `ibmN` / `ibm-N`; ASCII
case-insensitive, surrounding ASCII whitespace ignored. Windows names win
over IANA aliases where they collide (`csISO2022JP` is 50221's Windows
name).

Out of scope, stated in the README:

- Code pages without an authoritative published mapping (620 Mazovia,
  895 Kamenický, 29001 Europa 3).
- CNS 11643 in ISO-2022-CN (designations are recognised, characters
  rejected; planes 1-2 are candidate future work), ISO-2022-CN-EXT,
  ISO-2022-JP-2.
- ISCII EXT (Vedic) sequences: no published Unicode mapping.
- Microsoft "best fit" fallbacks (`|1` mappings): not part of the strict
  mapping; `OnError` covers lossy conversion instead.
- Charset detection beyond BOM sniffing.

## Public API

```text
CodePage (Copy, Eq, Hash, Ord, Debug, Display, FromStr)
  new(u32) -> Option<CodePage>                 from_name(&str) -> Option<CodePage>
  all() -> impl ExactSizeIterator<Item = CodePage>
  number() -> u16  name() -> &str  preferred_name() -> Option<&str>  aliases() -> &[&str]
  family() -> Family  is_stateful() -> bool         TryFrom<u32>, From<CodePage> for u16
  decode(&[u8], &Options) -> Result<Cow<str>>       decode_into(&[u8], &mut String, &Options)
  encode(&str, &Options) -> Result<Cow<[u8]>>       encode_into(&str, &mut Vec<u8>, &Options)
  decoder(Options) -> Decoder                        encoder(Options) -> Encoder
decode(u32, &[u8], &Options) -> Result<String>   encode(u32, &str, &Options) -> Result<Vec<u8>>
  (by-number shortcuts with owned results; utilify-rfc2047 uses them)

Decoder  (push-based, no I/O, Clone + Send + Sync)
  decode_to_string(&[u8], &mut String, last: bool) -> Result<()>
  code_page()  position() -> usize  bom() -> Option<Bom>  reset()
Encoder  (push-based)
  encode_to_vec(&str, &mut Vec<u8>, last: bool) -> Result<()>   code_page()  position()  reset()

DecodeReader<R: io::Read>   (std)  io::Read + io::BufRead; get_ref/get_mut/into_inner
EncodeWriter<W: io::Write>  (std)  io::Write (UTF-8 bytes) + fmt::Write; finish() -> io::Result<W>
tokio::{DecodeReader, EncodeWriter}        (tokio)       AsyncRead + AsyncBufRead / AsyncWrite
futures_io::{DecodeReader, EncodeWriter}   (futures-io)  AsyncRead + AsyncBufRead / AsyncWrite
serde: Serialize/Deserialize for CodePage (number), Options, OnError, BomHandling;
       serde::{serialize, deserialize}::<CP> helpers storing a text field as code-page bytes

Options { on_error: OnError, bom: BomHandling }    presets STRICT, REPLACE
OnError { Fail, Replace, ReplaceWith(char), CharRef }
BomHandling { Keep, Remove, Sniff }     Bom { Utf8, Utf16Le, Utf16Be, Utf32Le, Utf32Be }
Family { Unicode, Windows, Oem, Iso8859, Ebcdic, Mac, Cjk, Iscii, Misc }
Error (enum, positioned) + ErrorKind + kind()/position()/code_page()      Result<T, E = Error>
```

`OnError::CharRef` writes an unencodable character as a decimal numeric
character reference `&#N;` encoded with the page, for HTML and XML output
(the same convention as HTML form submission); decoding treats it as
`Replace`. `BomHandling::Remove` strips the decoder's own BOM (UTF-8, UTF-16,
UTF-32 pages), `Sniff` lets a UTF-8 / UTF-16LE / UTF-16BE BOM select code page
65001 / 1200 / 1201 whatever the decoder's page (as HTML's "BOM sniff" does);
`Keep` (default, the current behaviour) decodes it as U+FEFF.

`Decoder` and `Encoder` are the single implementation of every conversion:
the slice functions run them over the whole input with `last = true`, the
adapters over chunks, so streaming and one-shot results (output, errors, error
positions) are identical by construction; tests and fuzzers check that for
arbitrary chunkings.

Streaming model. Each decoder either decides with the bytes it has or (when
more input may follow) stops before a sequence whose decision needs bytes it
has not seen. No decision needs more than 4 bytes from the start of a
sequence (UTF-8, UTF-32, GB18030 four-byte codes, ISO-2022 designations), so
`Decoder` keeps at most 4 unconsumed bytes between calls and joins them with
the next chunk in a 16-byte window. Everything else (ISO-2022 shift and
designation state, the ISO-2022-JP escape state machine, UTF-7 base64 bits,
HZ mode, ISCII script) is explicit decoder state; error positions are
absolute stream offsets. Encoders get whole characters; those that look ahead
(UTF-7 closes a base64 run with `-` depending on the next character; ISCII
two-character codes) keep one pending character. ISO-2022-KR writes its
designator at the beginning of the line that first needs it (RFC 1557: "once
in the beginning of a line before any appearance of SO"); until then the
encoder holds back at most the current line, capped at 1024 bytes, at which
point it writes the designator at the start of that line.

With `OnError::Fail` an error ends the conversion: the call returns it (the
output holds everything before it) and the decoder/encoder returns it again
until `reset()`. After a call with `last = true` succeeds, the decoder or
encoder is reset for a new stream.

`Cow` results: `decode` borrows when the input decodes to itself (ASCII input
on a page whose ASCII bytes decode to themselves in the initial state, or
valid UTF-8 on 65001, after an optional BOM); `encode` borrows when the text
encodes to its own bytes (65001; ASCII text on ASCII-transparent pages).

Extension points: none in the specifications (fixed published tables); the
error policy and BOM handling are the variation they allow.

### Errors

`Error` stays the positioned `#[non_exhaustive]` enum utilify-rfc2047
constructs and matches (`UnknownCodePage(u32)`, `Unencodable {code_page,
character, position}`, `UnencodableReplacement {code_page, character}`,
`Undecodable {code_page, position, length}`), plus `UnknownName` (from
`FromStr`). It gains `kind() -> ErrorKind` (`#[non_exhaustive]`), `position()`
and `code_page()`. Positions are byte offsets into the input or stream;
line/column is not tracked (the encodings define no line structure, and the
variants rfc2047 uses stay unchanged). `Error` is `Clone + Eq + Hash + Send +
Sync + 'static`, implements `core::error::Error`, and `From<Error> for
std::io::Error` (`InvalidData`, the error kept as the inner error, recoverable
with `downcast_ref`). The adapters report I/O failures as the inner
`io::Error` unchanged.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`; `DecodeReader`/`EncodeWriter`, `From<Error> for io::Error`, `std::sync::OnceLock` table cache |
| `alloc` | via `std` | every encoder and decoder (`no_std` + `alloc`) |
| `windows`, `oem`, `iso8859`, `ebcdic`, `mac`, `cjk`, `iscii`, `misc` | yes | code page families (tables) |
| `serde` | no | serde impls and helpers (needs `alloc`) |
| `tokio` | no | `tokio::{DecodeReader, EncodeWriter}` (needs `std`) |
| `futures-io` | no | `futures_io::{DecodeReader, EncodeWriter}` (needs `std`) |

Without `alloc` the crate offers lookup only (`CodePage`, names, families,
options, errors): every conversion produces output whose size depends on the
input.

Omitted standard features: `serde_json` (no value type, no JSON mapping),
`tokio-util` (text encodings do not frame messages; `DecodeReader` with
`tokio_util::codec::FramedRead` + `LinesCodec` covers line framing), `bytes`
(decoders take `&[u8]`, which `Bytes` derefs to; no copy to save).

Dependencies: workspace `serde` (`alloc`, `derive`), `tokio` (no features),
`futures-io` (`std`); `once_cell` (`race` + `alloc`, no default features) for
the lazily built tables in `no_std` builds, where `std::sync::OnceLock` is
unavailable: the standard crate for this (hundreds of millions of downloads,
maintained, MSRV far below 1.85), so the crate stays free of `unsafe`. Dev:
`proptest`, `serde` (derive), `serde_json`, `tokio` (`rt`, `macros`,
`io-util`), `futures-util` (`io`).

## Resource limits

- Time: every entry point is linear in its input; tables are built once per
  page on first use (linear in the table size).
- Memory, slice APIs: output is bounded by a constant factor of the input
  (decoding at most 4 UTF-8 bytes per input byte; encoding at most 4 bytes
  per character plus bounded escape/shift sequences, `CharRef` at most 10
  characters per character).
- Memory, streaming: `Decoder` keeps at most 4 bytes plus fixed state;
  `Encoder` keeps one character, the UTF-7 bit buffer, and for ISO-2022-KR
  before its designator at most 1024 bytes. The adapters use 8 KiB buffers
  (`with_capacity`, minimum 16); whatever the capacity they convert at most
  64 KiB of input per step (readers: no more than the caller's buffer has
  room for, minimum 16), so output buffered per step is bounded by the
  factors above.
- Stack: no recursion.
- serde: the helpers convert what the (de)serializer hands them, under the
  same bounds.

### Review round 1 (adopted)

- Caller buffers are unchanged when a call fails; output reservations are
  capped at 16 KiB ahead of validated output.
- `Encoder::flush` writes held-back characters keeping the shift state; the
  writers' `flush` / `poll_flush` call it.
- `EncodeWriter` write contract (accepted prefix, then the error); no
  writes after finishing has begun (recorded before the first drain).
- Review round 2: finishing keeps only data errors sticky; errors of the
  wrapped writer are retried with all outstanding bytes kept
  (`EncodeWriter::try_finish(&mut self)` for sync, `finish(self)` on top).
  One budget per public `poll_*` call, shared by its drains and charged for
  every inner call (32 reads without text, 64 inner writes). Validated
  output is staged in a local buffer in 16 KiB input steps before the
  caller's buffer is extended: on error its length and contents are
  restored, and its capacity has grown only for output validated before
  the error (bounded by the input processed). Round 3: the final inner
  flush / shutdown / close is charged to the same per-poll budget. Cancel-safety documented per method.
- Audit (per-poll work): conversion is decoupled from buffer capacity.
  Readers convert read input in steps of at most 64 KiB, and `poll_read` /
  `read` no more than the caller's buffer has room for (minimum 16); one
  budget of 64 steps (inner reads and conversions) per poll. Writers encode
  at most `min(capacity, 64 KiB)` per write, charged as one step of the
  writer's 64-call budget. Measured (release, 8 MiB capacity): a 1-byte
  read went from converting 8 MiB (10.7 ms) to 16 bytes; an 8 MiB
  `poll_write` from accepting 8 MiB (10.4 ms) to 64 KiB.
- UTF-7 rejection units are bounded (the characters carrying a code unit or
  the leftover padding bits), one replacement each.
- ISO-2022-JP: RFC 1468 end-in-ASCII check for strict decoding
  (`Options::accept_unterminated` to relax); with replacement policies the
  text is left as decoded, which keeps utilify-rfc2047's lenient decoding
  (code page 50220 with `Replace`, which does its own end check) unchanged.
- `CodePage` deserializes with `deserialize_u16` in compact formats.

## Migration

- `CodePage::decode` / `CodePage::encode` return `Cow` (were `String` /
  `Vec<u8>`); `CodePage` is now `Ord`.
- Unchanged signatures and behaviour (what utilify-rfc2047 uses, pinned by
  `tests/dependents.rs`): the free `decode` / `encode`, `Options::{STRICT,
  REPLACE, new, with_on_error}`, `OnError::{Fail, Replace, ReplaceWith}`,
  `CodePage::new`, every `Error` variant.
- `Options` gains `bom` (default `Keep`: no change) and
  `accept_unterminated`; `OnError` gains `CharRef`; `Error` gains
  `UnknownName`.
- 51932 no longer decodes JIS X 0212 (`0x8F` sequences): utilify-rfc2047's
  lenient EUC-JP decoding (51932 with `Replace`) now gives U+FFFD for them;
  its strict decoding uses its own tables and is unchanged.
- ISO-2022-JP no longer encodes U+2212 (as U+FF0D); strict decoding rejects
  text that does not end in ASCII.
- ISO-2022-KR: designator at the beginning of the line that first needs it
  instead of the beginning of the text (identical for single-line text).
- `std` is a default feature; `--no-default-features --features alloc` is the
  `no_std` build.

## Test plan

- Existing: unicode.org mapping files, ICU `.ucm` digests, WHATWG index
  checks, RFC/WHATWG/IS 13194 examples, exhaustive per-page round trips,
  property tests, large inputs on a 512 KiB stack.
- Names: every Windows and IANA name resolves to its page, patterns, no
  collisions; the pages `codepage` folds (28591, 28599, 28601, 20932, 20936,
  20949, 51936, 51949) decode with their own tables.
- Code structure: every two-byte code a double-byte page decodes lies in
  its scheme's published lead/trail ranges (Shift_JIS, EUC, GBK, UHC, Big5,
  Johab). This found 4766 decode-only fallbacks in Windows' 51932 table
  outside EUC-JP (`D4 53`, `8E FD`, ...); the generator now drops them.
- Streaming: every split point and byte-at-a-time chunking equals the one-shot
  result, success and error (same error, same position), for every page
  (proptest + exhaustive splits); reader/writer with short reads and writes
  and `Interrupted`.
- BOM handling and `CharRef`.
- Async: tokio and futures-io adapters on in-memory streams.
- serde: round trips through `serde_json`.
- `tests/dependents.rs`: the items utilify-rfc2047 uses.
- Features: `cargo check` for no-default, `alloc`, each feature alone, all;
  MSRV 1.85 for all and no-default.
- Fuzz: `decode`, `encode`, `round_trip` (existing), `streaming` (random
  chunking vs one-shot, both directions, through `Decoder`/`Encoder` and
  the std adapters), `serde` (`CodePage` from strings, `Encoded` from
  bytes); 120 s each.
