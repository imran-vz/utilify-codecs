# utilify-rfc2047

MIME header encoded-words, `=?charset?encoding?encoded-text?=`, for Rust:
decoding and encoding as defined by
[RFC 2047](https://www.rfc-editor.org/rfc/rfc2047) (with its errata), with
the language tags of
[RFC 2231 §5](https://www.rfc-editor.org/rfc/rfc2231#section-5)
(`=?US-ASCII*EN?Q?…?=`), in the header contexts of
[RFC 5322](https://www.rfc-editor.org/rfc/rfc5322).

- Decoding to `Cow<str>` (no allocation when there is nothing to decode),
  into a `String` or any `fmt::Write`, strict (positioned errors) or
  lenient (real-world mail).
- Placement rules: unstructured text, comments, phrases, address lists,
  chosen per field name with `Context::for_field`.
- Encoding of only what needs it, with folding for a given field name
  (lines within 76 characters), in "B" or "Q", in any charset.
- A token iterator over the text, white space and encoded-words of a field
  body, for mail libraries that do their own processing.
- Pluggable charsets: the `CharsetDecoder` / `CharsetEncoder` traits;
  US-ASCII, ISO-8859-1 and UTF-8 built in; the 112 IANA charsets of
  [`utilify-codepages`](https://docs.rs/utilify-codepages) behind the
  default `codepages` feature; or bring encoding_rs, ICU or your own.
- `no_std` + `alloc`.

```rust
use utilify_rfc2047::{decode, decode_with, encode, Context, DecodeOptions, Encoder, BasicCharset};

// RFC 2047 §8.
let subject = "=?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?=\r\n \
               =?ISO-8859-2?B?dSB1bmRlcnN0YW5kIHRoZSBleGFtcGxlLg==?=";
assert_eq!(decode(subject)?, "If you can read this you understand the example.");

// Address lists: display names (phrases) and comments are decoded, the
// addresses never are (RFC 2047 §5).
let from = "=?ISO-8859-1?Q?Andr=E9?= Pirard <PIRARD@vm1.ulg.ac.be> (=?UTF-8?Q?Li=C3=A8ge?=)";
let opts = DecodeOptions::STRICT.with_context(Context::for_field("From"));
assert_eq!(decode_with(from, &opts)?, "André Pirard <PIRARD@vm1.ulg.ac.be> (Liège)");

// In unstructured text a word must stand between white space (§6.1, §8).
assert_eq!(decode("(=?ISO-8859-1?Q?a?=)")?, "(=?ISO-8859-1?Q?a?=)");

// Strict mode reports malformed words with their position; lenient mode
// leaves them as they are.
let bad = "Re: =?UTF-8?X?abc?= ok";
assert_eq!(decode(bad).unwrap_err().offset(), 4);
assert_eq!(decode_with(bad, &DecodeOptions::LENIENT)?, "Re: =?UTF-8?X?abc?= ok");

// Encoding: only what needs it, folded for the field name.
assert_eq!(encode("Re: Grüße"), "Re: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?=");
let field = Encoder::new(BasicCharset::Utf8).encode_field("Subject", "Grüße")?;
assert_eq!(field, "Subject: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?=");
# Ok::<(), utilify_rfc2047::Error>(())
```

## Features

| Feature | Default | What it adds |
|---|---|---|
| `std` | yes | `alloc`, and `From<Error> for std::io::Error`. |
| `alloc` | via `std` | The whole API in `no_std` + `alloc` builds, with US-ASCII, ISO-8859-1 and UTF-8 (`BasicCharsets`). Without it the crate is empty. |
| `codepages` | yes | `Charset` and `CodePages`: the IANA-registered charsets of `utilify-codepages` (requires `std`). The free `decode*` functions use them. |

`serde`, async (`tokio`, `futures-io`), `tokio-util`, `bytes` and
`std::io` streaming are deliberately not offered: a field body is short,
already in memory, and decoded as a whole (see `DESIGN.md`). Output goes to
`String` or any `fmt::Write`.

## Decoding

`decode` / `decode_with` (default charsets) and `Decoder::new(charsets,
options)` with `decode` (`Cow<str>`), `decode_into` (appends to a
`String`) and `decode_to_fmt` (any `fmt::Write`). `DecodeOptions`:

| Option | `STRICT` | `LENIENT` | Meaning |
|---|---|---|---|
| `strictness` | `Strict` | `Lenient` | See the table below. |
| `context` | `Unstructured` | `Unstructured` | Where words may stand (below). |
| `unfold` | on | on | RFC 5322 §2.2.3: remove CRLF before SPACE/TAB (leniently also a bare LF). |
| `max_word_length` | `Some(75)` | `None` | RFC 2047 §2 limit. |
| `join_adjacent` | off | on | Recover characters split across adjacent words (which §5 forbids): a word that is invalid on its own is joined with the following adjacent words in the same charset and language (up to four), in charsets whose octets concatenate (not UTF-16/UTF-32 with byte order marks, not ISO-2022, HZ or UTF-7). Words that decode on their own are always decoded on their own. |

What the decoder implements:

- §2 syntax: `charset` and `encoding` are tokens (`especials` include `\`,
  verified erratum 506), `encoded-text` is printable ASCII without `?` or
  SPACE. Encoding names and charset names are case-insensitive (§2, §4).
- §2 length: an encoded-word is at most 75 characters (configurable).
- §4.1 "B" (base64, RFC 2045 §6.8) and §4.2 "Q".
- §3: a word in a code-switching charset (ISO-2022-JP/KR, HZ-GB-2312, UTF-7)
  must select ASCII again at its end.
- §5 and §6.1 placement, chosen with `Context` (`Context::for_field(name)`
  picks it from the field name):
  - `Unstructured` (Subject, Comments, `X-` and other optional fields): a
    word is recognised only as a whole run between linear white space, so
    `(=?…?=)` and `a=?…?=` are ordinary text (§8).
  - `Structured` (Content-Type, Message-ID, Date, …): words only inside
    comments (nested, with quoted-pairs, RFC 5322 §3.2.2), where they may
    touch the parentheses; MIME parameters, quoted strings and domain
    literals are never decoded. "Q" text there may not contain `(`, `)`
    or `\` (§5 (2), verified erratum 504).
  - `AddressList` (From, To, Cc, …): a small RFC 5322 §3.4 recogniser: the
    display names of `name <addr>` and group names (`name:`) are phrases,
    comments as above; `addr-spec`s, angle addresses and quoted strings
    are never decoded.
  - `Phrase` (a display name split off by the caller, Keywords): words of
    a phrase must be separated from neighbouring words and specials by
    white space (§5 (3); strict: `NotDelimited`), and their "Q" text may
    only use letters, digits and `! * + - / = _` (with `=` followed by two
    hex digits, erratum 5469).
  - `Literal` (Received, §5): nothing is decoded.
- §6.2: linear white space (SPACE, TAB, CRLF + SPACE/TAB) between adjacent
  encoded-words is dropped. White space between a word and ordinary text
  is kept. In strict mode other line breaks are not white space.
- §6.3: words in unknown charsets are errors (strict) or kept as they are
  (lenient).
- RFC 2231 §5: `charset*language`; the language tag must be `1*8ALPHA
  *("-" 1*8(ALPHA / DIGIT))`.
- Header text outside encoded-words must be UTF-8 (RFC 6532); ASCII is the
  usual case.

| Input | `Strictness::Strict` (default) | `Strictness::Lenient` |
|---|---|---|
| `=?` not followed by the `=?a?b?c?=` shape | ordinary text | ordinary text |
| word-shaped text in a place the context does not allow (address, quoted string, parameter) | ordinary text | ordinary text |
| word not a whole run between white space (`a=?…?=`, `=?…?==?…?=`, `(=?…?=)` unstructured, words separated by a bare LF) | ordinary text (§6.1) | decoded |
| word in a phrase touching a special (`=?…?=<a@b>`) | `NotDelimited` | decoded |
| charset not a token, `encoding` not B/Q, `?` in the text | `InvalidCharsetName`, `UnknownEncoding`, `InvalidEncodedText` | kept as is |
| non-printable or non-ASCII encoded-text | `InvalidEncodedText` | decoded as far as possible |
| "Q" characters not allowed in a comment / phrase (§5) | `InvalidEncodedText` | decoded |
| bad language tag | `InvalidLanguage` | accepted if non-empty |
| empty encoded-text | `EmptyEncodedText` | decodes to nothing |
| unknown charset | `UnknownCharset` | kept as is |
| invalid base64 (bad character, `=` inside) | `InvalidEncodedText` | kept as is |
| base64 without padding, non-zero unused bits | `InvalidEncodedText` | decoded |
| "Q": lowercase hex | decoded | decoded |
| "Q": `=` not followed by two hex digits, controls, 8-bit octets | `InvalidEncodedText` | kept literally (as `decode_q` lenient) |
| octets invalid in the charset (e.g. half a UTF-8 sequence) | `Undecodable` | U+FFFD |
| Windows-only sequences under GB2312, EUC-KR, KS_C_5601-1987, Big5, Shift_JIS, EUC-JP, ISO-2022-JP | `Undecodable` | decoded with the Windows page |
| JIS X 0208 cells Windows maps differently (0x8160 in Shift_JIS) | JIS mapping (U+301C) | Windows mapping (U+FF5E) |
| ISO-2022/HZ/UTF-7 word not back in ASCII at its end | `NotEndingInAscii` | decoded |
| word over 75 characters | `WordTooLong` | decoded (no limit) |
| invalid UTF-8 in the header text | `InvalidUtf8` | U+FFFD |
| bare LF before SPACE/TAB | kept | unfolded |

Errors (`Error`) carry an `ErrorKind`, the byte offset of the encoded-word
(or of the offending character), its line and column, the charset name for
charset errors, and the backend's `CharsetError` as `source()`. Decoding
never panics, is linear in the input length, and handles nested comments
iteratively (no recursion).

### Tokens

`tokens(text, &options)` (or `Decoder::tokens`) yields `Token`s that cover
the text exactly: `TokenKind::Text` (ordinary text, still folded),
`TokenKind::Space` (white space between two encoded-words, dropped on
display) and `TokenKind::Word { word, placement }` with the parsed
`EncodedWord` (charset name, language, encoding, encoded-text; decode it
with `decode_octets*` or `decode_into` and any charset backend).

```rust
use utilify_rfc2047::{tokens, DecodeOptions, TokenKind};

let words: Vec<_> = tokens("Re: =?UTF-8*de?Q?Gr=C3=BC=C3=9Fe?= x", &DecodeOptions::STRICT)
    .filter_map(|t| t.ok()?.word())
    .map(|w| (w.charset_name(), w.language()))
    .collect();
assert_eq!(words, [("UTF-8", Some("de"))]);
```

## Encoding

`encode(text)` (UTF-8, "Q") and `encode_with(text, &options)` (UTF-8);
`Encoder::new(charset).with_options(options)` with `encode`,
`encode_into`, `encode_to_fmt`, `encode_field(name, text)` and
`encode_field_into`. `EncodeOptions` (defaults in parentheses):

- `mode` (`AsNeeded`): encode only the runs of text (between SPACE/TAB)
  that cannot stand as they are, or contain `=?` (§5: "Use of
  encoded-words to represent strings of purely ASCII characters is
  allowed, but discouraged"); consecutive such runs become one encoded
  sequence, spaces included (§6.2). `Always` encodes the whole text.
- `placement` (`Text`): what may stay literal: printable ASCII (`Text`),
  without `(`, `)`, `\` (`Comment`), RFC 5322 `atext` (`Phrase`). The "Q"
  text written uses only letters, digits and `! * + - /` literally, so it
  is valid in every placement.
- `encoding` (`Q`), `language` (none) (RFC 2231 §5).
- `fold` (on), `line_length` (76), `first_line_offset` (0): lines are kept
  within the length (RFC 2047 §2) by inserting CRLF before existing white
  space (RFC 5322 §3.2.2; unfolding gives the text back exactly) and CRLF
  SPACE between the words of one encoded run. Only a literal run longer
  than the line length can exceed it, and never RFC 5322 §2.1.1's 998
  characters: a literal run that would not fit in 998 characters with the
  white space before it (or the field name, on the first line) is
  encoded, and so is a white-space run of more than 8 characters (all but
  one SPACE/TAB next to literal text), since a run may hold only one fold
  (RFC 5322 §3.2.2 `FWS`). `encode_field` sets the offset from the field
  name; offsets above 998 are reduced to it. Folds only use white space
  the text has (an added SPACE would survive unfolding and change the
  value): when nothing fits after the offset and the text does not start
  with white space, encoding fails with `NoRoom`, while `encode_field`
  folds in place of the space after the colon. `encode` (no offset) never
  fails and never drops input.
- `max_word_length` (75, at most `MAX_WORD_LENGTH` = 997).

Each word holds whole characters (§5) and is self-contained: stateful
charsets such as ISO-2022-JP return to ASCII in each word (§3).

## Charset backends

```rust
use utilify_rfc2047::{BasicCharsets, CharsetDecoder, CharsetError, Decoder, DecodeOptions, Strictness};

/// Adds one private charset in front of the built-in ones.
struct Custom;

impl CharsetDecoder for Custom {
    fn decode(&self, name: &str, octets: &[u8], _: Strictness, out: &mut String)
        -> Result<(), CharsetError>
    {
        if !name.eq_ignore_ascii_case("x-upper") {
            return Err(CharsetError::UnknownCharset);
        }
        out.extend(octets.iter().map(|b| char::from(b.to_ascii_uppercase())));
        Ok(())
    }
}

let decoder = Decoder::new((Custom, BasicCharsets), DecodeOptions::STRICT);
assert_eq!(decoder.decode("=?x-upper?Q?abc?= =?UTF-8?Q?_=C3=A9?=")?, "ABC é");
# Ok::<(), utilify_rfc2047::Error>(())
```

`examples/encoding_rs.rs` adapts [encoding_rs](https://docs.rs/encoding_rs)
(WHATWG labels: browser-compatible, lenient decoding).

## Charsets (feature `codepages`)

`Charset::from_name` knows every name and alias of the 112 IANA-registered
charsets that have a code page in `utilify-codepages` (433 names; ASCII
case-insensitive, RFC 2978 §2.3). The table is generated by
`tools/rfc2047/generate-charsets.mjs` from the registry's CSV (CC0, see
`NOTICE`); the charset-to-code-page assignment is written in that script.
Choices:

- US-ASCII, ISO-8859-1…16, windows-874/1250…1258, KOI8-R/U, IBM/EBCDIC pages,
  macintosh, UTF-7/8/16/32 map to the matching Windows code page.
- "UTF-16" and "UTF-32" honour a byte order mark and are big-endian without
  one (RFC 2781 §4.3); encoding writes big-endian without a mark.
- **Strict and lenient CJK charsets.** Strict decoding (`Charset::decode`,
  strict word decoding) and all encoding use the registered charset as its
  standard defines it; lenient decoding (`Charset::decode_lenient`, lenient
  word decoding) uses the Windows code page for the charset (named in the
  last column), as `utilify-codepages` implements it, including its
  handling of invalid sequences. This is close to, but not the same as,
  the WHATWG Encoding Standard's decoders: Microsoft's 932, 936 and 950
  differ from WHATWG's Shift_JIS, GBK and Big5 decoders on some
  sequences (WHATWG's Big5 is Big5-HKSCS, for one); 949 agrees with
  WHATWG's EUC-KR:

  | Charset | Strict: repertoire | Strict: mapping | Lenient |
  |---|---|---|---|
  | GB2312 | GB 2312 in EUC-CN form (RFC 1922 §2): A1-FE A1-FE cells assigned in code page 20936, 7445 | code page 936 (GB 18030's mapping of these cells) | Windows code page 936 (GBK) |
  | EUC-KR, KS_C_5601-1987 | KS X 1001 in EUC form (RFC 1557 §1): cells assigned in 20949, 8226 | 949, identical to unicode.org KSX1001.TXT on all 8224 of its cells | Windows code page 949 (UHC) |
  | Big5 | Big5-1984 (CNS 11643 site, "BIG-5 Code"): A140-A3BF symbols, A440-C67E and C940-F9D5 hanzi, 13461; no ETEN or Microsoft extensions (C6A1-C8FE, F9D6-F9FE, A3E1 euro) | 950 (Big5 defines no Unicode mapping; 950 differs from unicode.org BIG5.TXT on 18 cells, 7 of which BIG5.TXT leaves unmapped) | Windows code page 950 |
  | Shift_JIS | JIS X 0201 (Roman 0x00-0x7F, katakana A1-DF), JIS X 0208 (6879) | unicode.org SHIFTJIS.TXT and JIS0208.TXT: 0x5C is U+00A5 YEN SIGN, 0x7E U+203E OVERLINE, `\` is written as 0x815F (1-32), `~` cannot be written; 1-33 is U+301C WAVE DASH | Windows code page 932 (Windows-31J) |
  | EUC-JP | ASCII, JIS X 0208, JIS X 0201 katakana after SS2, JIS X 0212 after SS3 (6067) | JIS0208.TXT, JIS0212.TXT | Windows code page 51932, which has no JIS X 0212 (SS3 sequences become U+FFFD) |
  | ISO-2022-JP | RFC 1468: `ESC ( B` ASCII, `ESC ( J` JIS X 0201 Roman (0x5C ¥, 0x7E ‾), `ESC $ @` / `ESC $ B` JIS X 0208; no halfwidth katakana; its formal syntax exactly: every escape sequence is followed by at least one character except a final `ESC ( B`, no SO/SI/8-bit bytes, only 0x21-0x7E pairs after `ESC $` | JIS0208.TXT | Windows code page 50220 |

  The JIS and Windows mappings differ on seven JIS X 0208 cells (strict /
  lenient): 1-32 U+005C / U+FF3C, 1-33 U+301C / U+FF5E, 1-34 U+2016 /
  U+2225, 1-61 U+2212 / U+FF0D, 1-81 U+00A2 / U+FFE0, 1-82 U+00A3 /
  U+FFE1, 2-44 U+00AC / U+FFE2; in Shift_JIS also 0x5C U+00A5 / U+005C
  and 0x7E U+203E / U+007E. Code page 51932 lacks JIS X 0212, so lenient
  EUC-JP decoding replaces an SS3 sequence: `8F A2 B7` is "~" strictly
  but U+FFFD U+FFFD leniently (`8F` rejected, `A2 B7` unmapped), and
  `8F B0 A1` is "丂" strictly but U+FFFD "亜" leniently (`B0 A1` read as
  JIS X 0208).
  EUC-JP's and ISO-2022-JP's (after `ESC ( B`) bytes 0x00-0x7F are ASCII,
  as their registrations say.
  The Windows labels (Windows-31J, CP51932, CP50220, GBK) are the Windows
  pages in both modes; use them to send Windows-only characters. The JIS
  tables are generated by `tools/rfc2047/generate-jis.mjs` from
  unicode.org's JIS0208.TXT and JIS0212.TXT (Unicode License v3, see
  `NOTICE`).
- ISO-10646-UCS-2 is big-endian UCS-2: no surrogates when decoding strictly,
  nothing above U+FFFF when encoding (lenient decoding reads UTF-16BE).
- Code-switching charsets (ISO-2022-JP/KR, HZ-GB-2312, UTF-7) must be
  back in ASCII at the end of each word in strict decoding, and at the end
  of the octets in strict `Charset::decode` (a UTF-7 shift
  closed by `-` or another non-base64 character); the encoder always does
  this.
- ISO-8859-8-I → 38598 (logical order), TIS-620/ISO-8859-11 → 28601.
- Not supported (no code page): CESU-8, SCSU, BOCU-1, ISO-2022-JP-2,
  Big5-HKSCS, the national ISO 646 variants without a Windows
  page, and others.
- Not supported: ISO-2022-CN and ISO-2022-CN-EXT. RFC 1922 §1.2 requires
  the CNS 11643 planes 1 and 2 (and, for -EXT, more planes), which no code
  page here provides; words in them are treated like any unknown charset
  (`Error::UnknownCharset` strictly, kept as they are leniently). CNS 11643
  support may come in a later version.

## Testing

RFC 2047 §8 (every example) and RFC 2231 §5 vectors, the §2/§3/§4/§5/§6
rules (with errata 504, 506 and 5469) and every error, the placement
contexts, the charset table (every code page present, aliases, byte order
marks, CJK samples), 4818 reference cases cross-checked against mimelib
0.3.1 `parseMimeWords` (an independent implementation, with iconv-lite
charsets; `tools/reference/rfc2047/`; cases using characters only the
Windows supersets define are checked against lenient decoding), lenient
decoding against encoding_rs on the charsets whose WHATWG and MIME
definitions agree, property tests (round trips in every charset, mode and
placement, line lengths, tokens covering the input, never panics), a
512 KiB-stack test with 200 000 nested comments, and cargo-fuzz targets
(`decode`, `tokens`, `round_trip`).

MSRV: Rust 1.85 (every feature combination). No `unsafe`. Dependencies:
`utilify-quoted-printable` ("Q" codec, `no_std`) and `utilify-codepages`
(optional, default).

License: MIT OR Apache-2.0. The charset names are from the IANA registry
(public domain, CC0 1.0), the JIS tables from unicode.org (Unicode License
v3); see `NOTICE`.
