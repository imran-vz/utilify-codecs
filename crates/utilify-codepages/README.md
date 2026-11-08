# utilify-codepages

Legacy code pages by Windows code page number: 151 Windows, OEM/DOS,
ISO 8859, EBCDIC, Mac, CJK, ISO-2022, HZ, ISCII and Unicode encodings, each
converted with its published mapping (Microsoft's, unicode.org's, ICU's
dumps of the Windows converters, the RFCs, IS 13194). One-shot conversion
with `Cow` results, incremental `Decoder` / `Encoder`, `std::io` and async
(tokio, futures-io) adapters, serde support, `no_std` + `alloc`.

**For web content use [`encoding_rs`](https://crates.io/crates/encoding_rs)
instead.** It implements the WHATWG Encoding Standard (the labels and
decoders browsers use, where for example `iso-8859-1` means windows-1252).
This crate is for code page *numbers* and the tables those numbers stand for:
data from Windows APIs, databases, mainframes (EBCDIC), DOS and Mac files,
email (UTF-7, ISO-2022, HZ), Indian scripts (ISCII). A number always means
its own table: 28591 is ISO 8859-1, 20936 is Windows' GB 2312 table, 20932
is Windows' JIS X 0208/0212 table. (Number-to-encoding_rs mappings such as
the `codepage` crate's fold 28591, 28599 and 28601 into windows-125x and
20932, 20936, 20949, 51936 and 51949 into WHATWG encodings, which decode
differently.) Built for Utilify, usable on its own.

```rust
use utilify_codepages::{CodePage, OnError, Options, decode, encode};

// Strict (the default): published mappings, errors for anything unmapped.
assert_eq!(encode(1252, "naïve €", &Options::STRICT)?, b"na\xefve \x80");
assert_eq!(decode(932, b"\x83\x65\x83\x58\x83\x67", &Options::STRICT)?, "テスト");
assert!(decode(1252, b"\x81", &Options::STRICT).is_err());

// Replacement instead of errors.
assert_eq!(decode(1252, b"\x81A", &Options::REPLACE)?, "\u{FFFD}A");
assert_eq!(encode(37, "Ж", &Options::REPLACE)?, b"\x6f"); // '?' in EBCDIC
let refs = Options::new().with_on_error(OnError::CharRef);
assert_eq!(encode(28591, "5€", &refs)?, b"5&#8364;");

// Lookup by number or name (Windows names, IANA names and aliases, cpN).
let cp: CodePage = "KOI8-R".parse()?;
assert_eq!((cp.number(), cp.name()), (20866, "KOI8-R Russian Cyrillic"));
assert_eq!(CodePage::from_name("latin1").map(|c| c.number()), Some(28591));

// Cow results: borrowed when the text is unchanged.
let text = cp.decode(b"plain ASCII", &Options::STRICT)?;
assert!(matches!(text, std::borrow::Cow::Borrowed(_)));
# Ok::<(), utilify_codepages::Error>(())
```

Streaming, with chunks split anywhere (inside multi-byte and escape
sequences); results, errors and error positions equal the one-shot ones:

```rust
use std::io::{Read, Write};
use utilify_codepages::{CodePage, DecodeReader, EncodeWriter, Options};

let jis = CodePage::new(50220).unwrap();
let mut decoder = jis.decoder(Options::STRICT);
let mut text = String::new();
decoder.decode_to_string(b"\x1b$B$\"", &mut text, false)?;
decoder.decode_to_string(b"$$\x1b(B!", &mut text, true)?;
assert_eq!(text, "あい!");

// std::io adapters: DecodeReader (Read + BufRead), EncodeWriter (Write + fmt::Write).
let mut text = String::new();
DecodeReader::new(&b"\x1b$B$\"\x1b(B"[..], jis.decoder(Options::STRICT)).read_to_string(&mut text)?;
let mut w = EncodeWriter::new(Vec::new(), CodePage::new(1201).unwrap().encoder(Options::STRICT));
w.write_all(text.as_bytes())?;
assert_eq!(w.finish()?, b"\x30\x42");
# Ok::<(), Box<dyn std::error::Error>>(())
```

The async adapters (`utilify_codepages::tokio`, `utilify_codepages::futures_io`)
mirror `DecodeReader` / `EncodeWriter` name for name; see `examples/`.

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`; `DecodeReader`, `EncodeWriter`, `From<Error> for std::io::Error` |
| `alloc` | via `std` | every encoder and decoder in `no_std` builds (needs `once_cell`, `race` feature, for the table cache) |
| `windows`, `oem`, `iso8859`, `ebcdic`, `mac`, `cjk`, `iscii`, `misc` | yes | the code page families below |
| `serde` | no | `Serialize`/`Deserialize` for `CodePage` (as its number; from a number or name), `Options`, `OnError`, `BomHandling`; `serde::Encoded::<N>` for `#[serde(with = "…")]` text fields stored as code-page bytes |
| `tokio` | no | `tokio::{DecodeReader, EncodeWriter}` over `AsyncRead` / `AsyncWrite` |
| `futures-io` | no | `futures_io::{DecodeReader, EncodeWriter}` over `AsyncRead` / `AsyncWrite` |

Without `alloc` only lookup is available (`CodePage`, names, families,
options and errors). `serde_json`, `tokio-util` and `bytes` integrations are
not offered: there is no value type, text encodings do not frame messages,
and the APIs take `&[u8]`, which `Bytes` derefs to.

| Family (cargo feature) | Code pages |
|---|---|
| Unicode (always on) | 65001 UTF-8, 65000 UTF-7, 1200/1201 UTF-16LE/BE, 12000/12001 UTF-32LE/BE, 20127 US-ASCII |
| `windows` | 874, 1250-1258 |
| `oem` | 437, 720, 737, 775, 808, 850, 852, 855, 857, 858, 860-866, 869, 872 |
| `iso8859` | 28591-28601, 28603-28606 (ISO 8859-1 ... 8859-16), 38598 |
| `ebcdic` | 37, 500, 870, 875, 1010, 1026, 1047, 1132, 1140-1149, 20273-20297, 20290, 20420-20424, 20833, 20838, 20871, 20880, 20905, 20924, 21025 |
| `mac` | 10000, 10004-10007, 10010, 10017, 10021, 10029, 10079, 10081, 10082 |
| `cjk` | 932, 936, 949, 950, 1361 (Johab), 10001-10003, 10008, 20000-20005 (Taiwan), 20932, 20936, 20949, 51932, 51936, 51949, 54936 (GB18030), 50220-50222 (ISO-2022-JP), 50225 (ISO-2022-KR), 50227 (ISO-2022-CN), 52936 (HZ) |
| `iscii` | 57002-57011 (IS 13194:1991) |
| `misc` | 708, 895 (IBM Japanese 7-bit Latin), 1133 (IBM Lao), 20105-20108 (IA5), 20261 (T.61), 20269 (ISO 6937), 20866 (KOI8-R), 21027, 21866 (KOI8-U), 47451 |

The tables are compact binary data (about 335 KB in total, of which `cjk`
is 256 KB), built once per page on first use; disable the families you do
not need with `default-features = false, features = ["std", ...]`.

## Names

`CodePage::from_name` (and `FromStr`) accept, ASCII case-insensitively: the
page's Windows (.NET) name from Microsoft's "Code Page Identifiers"
(`windows-1252`, `IBM437`, `shift_jis`, `x-mac-ce`, `x-iscii-de`, ...); the
names and aliases of the IANA Character Sets registry entries that denote
the page (`ISO-8859-1`, `latin1`, `cp037`, `csIBM500`, `Windows-31J`, ...),
where IANA names a charset Windows implements with a page (`Shift_JIS`,
`GB2312`, `KS_C_5601-1987`, `Big5`, `UTF-16`, `UTF-32`) the page Windows
uses for that name; and `cpN`, `windows-N`, `x-cpN`, plus `ibmN` / `ibm-N`
for OEM and EBCDIC pages and the IBM pages 895 and 1133. Windows names win over colliding IANA aliases
(`ASMO-708` is 708, `csISO2022JP` is 50221). `FromStr` also takes a number.

## Mappings

Each page's table is generated by `tools/codepages/` from published mapping
data; every generated file records its source URL, SHA-256, version and
license, and the crate ships a `NOTICE`.

| Pages | Source |
|---|---|
| 874, 932, 936, 949, 950, 1250-1258 | unicode.org `VENDORS/MICSFT/WINDOWS` (for duplicates in 932-950, Windows' preferred encoding, from ICU's dump of the Windows converter) |
| 437, 737, 775, 850-869 (OEM) | unicode.org `VENDORS/MICSFT/PC` |
| 37, 500, 875, 1026 | unicode.org `VENDORS/MICSFT/EBCDIC` |
| ISO 8859 pages, 38598 | unicode.org `ISO8859` |
| 10000, 10006, 10007, 10010, 10029, 10079, 10081, 10082 | unicode.org `VENDORS/APPLE` (controls 0x00-0x1F, 0x7F as stated in the files) |
| 20866, 21866, 47451 | unicode.org `VENDORS/MISC` (KOI8-R, KOI8-U = RFC 2319, Atari ST) |
| other Windows-numbered pages (EBCDIC 20xxx/114x/1047/870, 708, 720, 858, 1361, Mac 10001-10005/10008/10017/10021, 20000-20005, 20105-20108, 20261, 20269, 20932, 20936, 20949, 21027, 51932, 51936, 51949) | ICU icu-data `windows-*-2000.ucm`: Windows' own conversion tables. Round-trip (`\|0`) and decode-only (`\|3`) entries; best-fit (`\|1`) entries are not used |
| 808, 872, 895, 1010, 1132, 1133 | ICU icu-data `ibm-*.ucm` (IBM CCSID tables); for 808/872, 0x1A/0x1C/0x7F map to themselves as on every Microsoft OEM page, not IBM's control rotation. 1132 is IBM's EBCDIC Lao page, 1133 its ASCII-based Lao page (with IBM's one decode-only entry, 0xDF to U+006B). 895 is the number IBM registers for Japanese 7-bit Latin (JIS X 0201 Roman, ISO 646-JP: `¥` at 0x5C, `‾` at 0x7E, nothing above 0x7F); DOS software also called the Czech/Slovak Kamenický set "code page 895", but no registry assigns it that number and there is no authoritative table for it, so Kamenický is not provided |
| 51932 EUC-JP | ICU `windows-51932-2006.ucm`: JIS X 0208 and SS2 katakana only. As the IANA CP51932 registration states, there is no JIS X 0212 (`0x8F` is rejected). The Windows converter's 4766 decode-only fallbacks outside the EUC-JP code structure (Shift_JIS-range trail bytes such as `D4 53`, and `8E FD`/`8E FE`) are not used: EUC-JP has only 0xA1-0xFE after a JIS X 0208 lead and 0xA1-0xDF after SS2. 20932 has JIS X 0212 in Windows' own two-byte layout (trail byte 0x21-0x7E) from its `.ucm` |
| 54936 GB18030 | WHATWG Encoding Standard §10.2 (index gb18030, index gb18030 ranges, encoder side table) |
| 50220, 50221, 50222 | WHATWG Encoding Standard §12.2 (ISO-2022-JP, RFC 1468, index jis0208). 50221 writes halfwidth katakana with `ESC ( I`, 50222 with SO/SI (which its decoder also accepts); 50220 converts them to fullwidth. Unlike the Standard's encoder, U+2212 MINUS SIGN is unencodable (the table has no code for it; the Standard writes U+FF0D, which decodes as U+FF0D). Strict decoding requires the text to end in ASCII (RFC 1468); `Options::accept_unterminated` relaxes that |
| 50225 | RFC 1557 (ISO-2022-KR, KS X 1001 from CP949); `ESC $ ) C` once at the start when any KS X 1001 character (including a replacement) is written |
| 50227 | RFC 1922 (ISO-2022-CN), GB 2312 only (from 20936): CNS 11643 designations are recognised but their characters rejected |
| 52936 | RFC 1843 (HZ, GB 2312 from 20936) |
| 57002-57011 | IS 13194:1991 code structure (nukta/halant sequences §6.3, §6.5; ATR script switching Annex E, reset at end of row); ISCII-to-Unicode correspondence from Apple's `DEVANAGA.TXT` ("based on IS 13194:1991"), applied at the same offset in each script's Unicode block where the code point is assigned (UCD 16.0.0); this reproduces Apple's `GUJARATI.TXT` exactly. INV is U+200E as in Apple's tables; EXT (Vedic) sequences have no mapping. The two-byte codes (OM `0xA1 0xE9`, explicit halant `0xE8 0xE8`, ...) are special codes, so the encoder never lets two characters join into one: it writes `U+0901 U+093C` as `0xA1`, ATR + current script (`0xEF 0x40`), `0xE9` |
| UTF-8, UTF-16, UTF-32 | RFC 3629, RFC 2781, Unicode §3.9 (ill-formed UTF-8 rejected per maximal subpart; no BOM is added or removed) |
| UTF-7 | RFC 2152: Set D, Set O and SP/TAB/CR/LF written directly (Rules 1-3), `-` omitted only before Set D punctuation, as in the RFC's examples; the decoder rejects other direct bytes (`\`, `~`, NUL and the other controls, bytes ≥ 0x80), shifted sequences with non-zero or excess padding bits, and unpaired surrogates. The text is the sequence of 16-bit units of all shifted sequences (Rule 2: each half of a surrogate pair is "a separate 16 bit quantity"), so a pair split between two sequences with nothing in between (`+2D0-+3gA-`, U+1F600) is decoded as the pair; the encoder keeps a pair in one sequence |
| US-ASCII | 0x00-0x7F |

## Rejected input

Decoders reject what the page's published mapping does not map, one
sequence at a time, and the same way on every page of a kind:

- Single-byte pages: an unmapped byte (1 byte). The tables are the
  published ones: where unicode.org lists a byte as UNDEFINED (0x81, 0x8D,
  0x8F, 0x90, 0x9D in windows-1252, for example), it is rejected, whereas
  Windows' `MultiByteToWideChar` and the WHATWG decoders map such bytes to
  C1 controls.
- Double-byte table pages (932, 936, 949, 950, EUC, Johab, Taiwan, Mac
  CJK): the lead bytes are those the page's table marks as lead bytes. A
  lead byte followed by a byte that does not complete a mapped pair is
  rejected alone when that byte is ASCII (which is then decoded on its
  own), and together with it otherwise; a lead byte at the end is rejected
  alone. This is the WHATWG decoders' rule; where a WHATWG decoder treats a
  byte as a lead byte that the page's table does not (for example 0x85 in
  Shift_JIS), the number of bytes rejected can differ.
- GB18030 four-byte codes and ISO-2022-JP: as the WHATWG decoders
  (§10.2.1, §12.2.1). ISO-2022-JP text that does not end in ASCII
  (RFC 1468) is, with `OnError::Fail`, one error from the last switch away
  from ASCII to the end; the replacement policies leave it as decoded.
- UTF-8: per maximal subpart (Unicode §3.9). UTF-16: an unpaired surrogate
  code unit (2 bytes; the next unit is decoded on its own) and a final odd
  byte (1 byte, so a final unpaired surrogate plus odd byte are two errors,
  where WHATWG reports one). UTF-32: each invalid 4-byte unit, and an
  incomplete final unit.
- UTF-7: an unpaired surrogate is rejected as the base64 characters that
  carry its 16 bits (2-4 bytes; the next code unit is decoded on its own).
  A high surrogate ending a shifted sequence closed by `-` pairs with a low
  surrogate starting the sequence right after it; any other character in
  between, the end of the text, or bad padding in its own sequence leaves
  it unpaired. Padding that is not zero or is 6 bits or more is rejected
  as the base64 characters carrying those bits; a `+` with no base64
  character after it (other than `+-`) is rejected alone. Direct bytes RFC
  2152 does not allow (`\`, `~`, NUL and the other controls, bytes 0x80 and
  above) are rejected one at a time.
- ISO-2022-KR/CN, HZ: an escape, shift or pair that is not valid in the
  current state (1 byte, or the pair when both bytes are in range).
- ISCII: an unmapped byte or an invalid ATR/EXT sequence.

With `OnError::Fail` the first rejected sequence is an `Error::Undecodable`
with its byte position and length, and the caller's buffer (`decode_into`,
`encode_into`, `Decoder::decode_to_string`, `Encoder::encode_to_vec`) gets
its length and contents back; its capacity may have grown, but only for
output validated before the error (conversion goes in 16 KiB steps through
a local buffer, so at most the output of the input processed up to the
error); `OnError::Replace` writes
one U+FFFD per rejected sequence, `ReplaceWith(c)` writes `c`. Encoders reject characters
the page has no code for: `Fail` gives `Error::Unencodable` with the byte
offset of the character, `Replace` writes the page's `?`, `ReplaceWith(c)`
the encoding of `c`, `CharRef` the encoding of `&#N;`. Replacements go
through the same state machine as the text: on the stateful pages
(ISO-2022, HZ, ISCII) they get the escape, shift or script switch they need,
and a replacement newline ends the line (ISCII script reset, ISO-2022-CN
designation reset). On ISO-2022-JP, SO, SI and ESC are never encodable
(WHATWG §12.2.2 steps 2 and 5), in any state.

`EncodeWriter` follows the `io::Write` contract: a `write` that fails has
accepted none of its bytes (good text before an unencodable character or
invalid UTF-8 is accepted first, and the next call fails); `flush` also
writes what the encoder holds back (`Encoder::flush`: UTF-7 closes its
base64 run, ISCII writes its held character, ISO-2022-KR its held line);
finishing (`try_finish`, `finish`, `shutdown`, `close`) rejects writes from
its first call on; a data error there (text ending inside a UTF-8
character, unencodable held-back text) is returned by every retry, while an
error of the wrapped writer can be retried and the retry writes all
outstanding bytes (`try_finish` keeps the adapter for that; `finish`
consumes it). The async adapters are cancel-safe; each poll makes at most 64
steps (inner reads or conversions of at most 64 KiB) that produce no text,
or 64 calls to the wrapped writer and encoding steps, before waking the task
and returning `Pending`. Readers decode no more input per step than the
caller's buffer has room for (at least 16 bytes), whatever their capacity.

`BomHandling` (`Options::bom`, decoding only): `Keep` (default) decodes a
BOM as U+FEFF; `Remove` drops the decoder's own BOM on the UTF-8, UTF-16
and UTF-32 pages; `Sniff` lets a UTF-8, UTF-16LE or UTF-16BE BOM select
code page 65001, 1200 or 1201 whatever the decoder's page.

Code pages 620 (Mazovia), 895 (Kamenický) and 29001 (Europa 3) are not
included: no authoritative mapping table is published for them. CNS 11643
characters in ISO-2022-CN are rejected (their designations are recognised);
ISO-2022-CN-EXT, ISO-2022-JP-2 and ISCII EXT (Vedic) sequences are not
supported.

## Limits

Every conversion is linear in its input and uses no recursion. One-shot
output is bounded by a constant factor of the input. A `Decoder` keeps at
most 4 bytes of input between chunks plus fixed state; an `Encoder` keeps at
most one character (UTF-7 and ISCII look one character ahead) and, for
ISO-2022-KR before its designator, the current line up to 1024 bytes (the
designator is written at the start of the line that first needs it, as
RFC 1557 asks, or once that line reaches 1024 bytes). The adapters read and
encode 8 KiB at a time (`with_capacity` to change it); whatever the
capacity, they convert at most 64 KiB of input per step. There are no
input-size limits to configure: memory never grows with the stream.

## Testing

Conformance with every unicode.org mapping file used and SHA-256 digests
over the ICU `.ucm` sources and WHATWG indexes, RFC/WHATWG/IS 13194
examples, exhaustive per-page round trips, the code structure of every
double-byte page, chunked-versus-one-shot equality for every page and split
point, the adapters with short reads and writes, property tests and
cargo-fuzz targets (including chunked and serde paths).

MSRV: Rust 1.85 (the library, with every feature combination). No `unsafe`.

License: MIT OR Apache-2.0. The generated tables are derived from
third-party data under the Unicode License v3 and, for the tables taken
from the WHATWG Encoding Standard indexes, the BSD 3-Clause License (the
license the Standard grants for portions incorporated into source code);
the IANA charset names are CC0. See `NOTICE`.
