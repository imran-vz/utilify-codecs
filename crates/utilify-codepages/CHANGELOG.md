# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0] - Unreleased

### Added

- Encoders and decoders for 151 code pages, looked up by Windows code page
  number: Windows, OEM/DOS, ISO 8859, EBCDIC, Mac, CJK double-byte, Johab,
  the Taiwan pages, GB18030, ISO-2022-JP/KR/CN, HZ, ISCII, KOI8, IA5,
  T.61, ISO 6937, UTF-7/8/16/32 and US-ASCII, with published mappings only
  (unicode.org, ICU's dumps of the Windows converters, WHATWG indexes,
  RFC 1468/1557/1843/1922/2152, IS 13194:1991).
- Lookup by name: `CodePage::from_name` and `FromStr` (Windows names, IANA
  Character Sets registry names and aliases, `cpN` / `windows-N` / `x-cpN`
  / `ibmN`), `CodePage::preferred_name`, `CodePage::aliases`,
  `CodePage::is_stateful`, `TryFrom<u32>`, `Ord`.
- One-shot `CodePage::decode` / `encode` returning `Cow` (borrowed when the
  input is unchanged), `decode_into` / `encode_into`, and the by-number
  `decode` / `encode` shortcuts with owned results.
- Incremental `Decoder` / `Encoder` (`CodePage::decoder` / `encoder`):
  chunks may split any sequence; results, errors and error positions equal
  the one-shot ones. At most 4 bytes of input are held between chunks.
- `std::io` adapters `DecodeReader` (`Read` + `BufRead`) and `EncodeWriter`
  (`Write` + `fmt::Write`, `finish`), and their async counterparts in
  `tokio` and `futures_io` (features of the same names).
- `serde` feature: `Serialize` / `Deserialize` for `CodePage`, `Options`,
  `OnError`, `BomHandling`, and `serde::Encoded::<N>` for text fields
  stored as code-page bytes.
- `OnError::{Fail, Replace, ReplaceWith, CharRef}` (`CharRef` writes
  `&#N;`); `Options::bom` with `BomHandling::{Keep, Remove, Sniff}` and the
  `Bom` a decoder found.
- `Error` (positioned, `#[non_exhaustive]`) with `kind()` / `ErrorKind`,
  `position()`, `code_page()`, `UnknownName`, `core::error::Error`, `Hash`,
  and `From<Error> for std::io::Error`; `Result` alias.
- Code pages 1133 (IBM Lao, ASCII-based) and 895 (IBM Japanese 7-bit
  Latin, JIS X 0201 Roman; named by the IANA `JIS_C6220-1969-ro` entry and
  its aliases, such as `ISO646-JP`), from ICU's IBM tables; `ibmN` /
  `ibm-N` names them too. The Czech/Slovak Kamenický set, which DOS
  software also called 895, has no authoritative table and is not provided.
- UTF-7 decoding of a surrogate pair split between two shifted sequences
  with nothing in between (`+2D0-+3gA-` is U+1F600): RFC 2152 Rule 2 treats
  each half as a separate 16-bit quantity, so the pair is decoded in every
  error mode. A shifted sequence with non-zero padding bits (`+2D3-`) is
  still ill-formed and does not pair.
- `no_std` + `alloc` builds (`--no-default-features --features alloc`);
  without `alloc`, lookup only.

### Behaviour

- Replacement characters are encoded through each stateful encoder's state
  machine (ISO-2022 designation and shifts, ISCII script reset at the end
  of a row); ISO-2022-JP never writes SO, SI or ESC as text; the strict
  UTF-7 decoder rejects characters RFC 2152 does not allow in direct form.
- ISO-2022-KR writes its designator at the beginning of the line that
  first needs it (RFC 1557), holding back at most 1024 bytes of that line.
- The ISCII encoder keeps characters whose codes would form one of the
  two-byte codes (OM, explicit / soft halant, the nukta letters of
  DEVANAGA.TXT) apart by reselecting the current script (ATR) between them.
- 51932 (EUC-JP as Windows implements it) has no JIS X 0212, as the IANA
  CP51932 registration states, and does not use the Windows converter's
  4766 decode-only fallbacks outside the EUC-JP code structure
  (Shift_JIS-range trail bytes such as `D4 53`, `8E FD`, `8E FE`).
- ISO-2022-JP (50220-50222): U+2212 is unencodable (no code in the table);
  strict decoding rejects text that does not end in ASCII (RFC 1468),
  unless `Options::accept_unterminated` is set.
- UTF-7: each unpaired surrogate and each bad padding is its own bounded
  rejection unit (one replacement each).
- Failing conversions leave the caller's buffer unchanged; `Encoder::flush`
  writes held-back characters; `EncodeWriter` follows the `io::Write`
  contract; `EncodeWriter::try_finish` (retryable) next to `finish`;
  finishing rejects writes from its first call, keeps data errors sticky and
  lets errors of the wrapped writer be retried; async adapters use one
  budget per poll for reads and inner writes and are cancel-safe; caller
  buffers grow only with validated output; `CodePage` deserializes from
  compact serde formats.
- Adapters convert at most 64 KiB of input per step whatever their
  capacity (readers no more than the caller's buffer has room for); async
  readers charge conversions and reads to one budget of 64 steps per poll,
  async writers charge each encoding step to their 64-call budget.
- The WHATWG-derived tables (gb18030, jis0208, ISO-2022-JP
  katakana) are used under the BSD 3-Clause License that the WHATWG license
  grants for portions incorporated into source code; `NOTICE` carries its
  text and the table headers say so.
