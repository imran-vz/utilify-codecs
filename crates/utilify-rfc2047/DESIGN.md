# utilify-rfc2047: design

## Scope

A general MIME header-word library: decode and encode the encoded-words
of header field bodies, and expose the words so mail parsers can build on
them.

Specifications (sections are cited in code and docs):

- **RFC 2047** (MIME Part Three), all of it that concerns encoded-words:
  §2 syntax and the 75 / 76 character limits, §3 code-switching charsets
  end in ASCII, §4.1 "B", §4.2 "Q", §5 the three places a word may stand
  and their "Q" restrictions, §6 display (§6.1 recognition, §6.2 dropping
  white space between adjacent words, §6.3 unknown charsets), §7
  conformance, §8 every example.
- **RFC 2047 errata**: verified 504 (comment "Q" text excludes `(`, `)`,
  `\`) and 506 (`\` is an `especial`); held 5469 (a phrase's "Q" `=` must
  be followed by two hex digits, which strict "Q" decoding enforces
  anyway). The editorial ones (2823, 4913, 5692) change nothing; 3749 was
  rejected (§6.2 already covers several words on one line).
- **RFC 2231 §5**: `charset*language` (language tag `1*8ALPHA *("-"
  1*8(ALPHA / DIGIT))`, RFC 1766 as extended by BCP 47).
- **RFC 5322**: §2.1.1 line lengths, §2.2.3 unfolding, §3.2.2 comments
  and folding white space, §3.2.3 atoms and specials, §3.4 address lists,
  §3.6 which fields are structured (used by `Context::for_field`), §3.6.8
  field names. **RFC 6532** (UTF-8 header text outside words).
- Charsets: the IANA "Character Sets" registry (RFC 2978) through
  `utilify-codepages` (feature `codepages`), with the registered CJK
  charsets as their standards define them (unchanged from 0.1.0, see the
  README tables).

Out of scope, and why:

- RFC 2231 §3/§4 parameter value continuations and `charset'lang'value`
  encoding of MIME *parameters*: a different syntax (parameters, not
  encoded-words) that belongs to a MIME parameter parser. The language-tag
  validator is shared in spirit only.
- Full header-field grammars (RFC 5322 §3.3 dates, §3.6.4 message ids, MIME
  parameter values): the decoder only needs to know *where* words may
  stand, which the `Context` gives. Address lists get a small §3.4
  recogniser (display names, group names, angle addresses, comments,
  quoted strings), as before.
- Message / header-section parsing (splitting a header into fields):
  callers pass one field body. `encode_field` writes a whole field line
  because folding depends on the field name.
- ISO-2022-CN(-EXT), CESU-8, SCSU, BOCU-1, ISO-2022-JP-2, Big5-HKSCS: no code
  page in `utilify-codepages`. A caller can supply them through the
  `CharsetDecoder` / `CharsetEncoder` traits.

## Public API

```text
// Free functions (default charsets: CodePages with `codepages`, else BasicCharsets)
decode(&I) -> Result<Cow<str>>                       I: AsRef<[u8]> + ?Sized
decode_with(&I, &DecodeOptions) -> Result<Cow<str>>
encode(&str) -> String                               UTF-8, "Q", only what needs encoding
encode_with(&str, &EncodeOptions) -> Result<String>  UTF-8
tokens(&str, &DecodeOptions) -> Tokens
unfold(&str) -> Cow<str>                             RFC 5322 §2.2.3

Decoder<C: CharsetDecoder>
  new(C, DecodeOptions), options(), charsets()
  decode(&I) -> Result<Cow<str>>          borrowed when there is nothing to decode or unfold
  decode_into(&I, &mut String) -> Result<()>      appends; unchanged on error
  decode_to_fmt(&I, &mut impl fmt::Write) -> Result<()>
  tokens(&str) -> Tokens

Encoder<C: CharsetEncoder>
  new(C), with_options(EncodeOptions), options(), charset()
  encode(&str) -> Result<String>
  encode_into(&str, &mut String) -> Result<()>    appends; unchanged on error
  encode_to_fmt(&str, &mut impl fmt::Write) -> Result<()>
  encode_field(name, &str) -> Result<String>      "Name: body", folded for the name
  encode_field_into(name, &str, &mut String) -> Result<()>

Tokens<'a>: Iterator<Item = Result<Token<'a>>> + FusedIterator
Token<'a> { kind(), as_str(), offset(), end() }
TokenKind<'a> { Text, Space, Word { word: EncodedWord<'a>, placement: Placement } }

EncodedWord<'a>: parse(&str), as_str(), charset_name(), language(), encoding(),
  encoded_text(), decode_octets(), decode_octets_into(Strictness, Placement, &mut Vec<u8>),
  decode_into(&impl CharsetDecoder, Strictness, &mut String), decode() [codepages],
  charset() [codepages]; Display

// Charset backends (the extension point)
trait CharsetDecoder { fn decode(&self, name, octets, Strictness, &mut String) -> Result<(), CharsetError> }
trait CharsetEncoder { fn name(&self) -> &str;
                       fn encode(&self, &str, &mut Vec<u8>) -> Result<(), CharsetError>;
                       fn is_stateless(&self) -> bool { false } }
impls for &T, Box<T> (T: ?Sized), and (A, B) as "A, then B for charsets A does not know"
BasicCharsets (decoder) / BasicCharset { UsAscii, Iso8859_1, Utf8 } (encoder):
  no dependencies, always available
CodePages (decoder) / Charset (encoder + lookup)          [codepages]
  Charset: from_name, FromStr, all, name, mime_name, mib_enum, code_page,
           decode, decode_replacing, decode_lenient, encode
CharsetError (non_exhaustive enum: UnknownCharset, Undecodable, NotEndingInAscii, Unencodable)

// Options
DecodeOptions { strictness, context, unfold, max_word_length, join_adjacent }
  STRICT, LENIENT, new(), const fn with_*, getters
EncodeOptions { encoding, mode, placement, language, fold, line_length,
                first_line_offset, max_word_length }
  new(), const fn with_* (but with_language), getters
Strictness { Strict, Lenient }   Context { Unstructured, Structured, AddressList, Phrase, Literal; for_field }
Placement { Text, Comment, Phrase }   Encoding { B, Q }   EncodeMode { AsNeeded, Always }
MAX_WORD_LENGTH, MAX_LINE_LENGTH

// Errors
Error (boxed, non_exhaustive): kind(), offset(), line(), column(), charset()
ErrorKind (non_exhaustive, Copy)
Result<T, E = Error>
```

### Decoding

`Tokens` is the single implementation of recognition: it walks the
field body once, finds word-shaped candidates (`=?a?b?c?=`), keeps the ones
§5/§6.1 allow in the given `Context`, validates their §2 syntax (strict) and
length, and yields maximal runs of ordinary text (`Text`), the linear white
space between two words (`Space`, which display drops, §6.2) and the words
themselves (with the `Placement` they stand in, which selects the §5 "Q"
restrictions). Concatenating `as_str()` of all tokens gives the input back.
Mail libraries that already split headers can use it to show words,
re-encode them, or decode with their own charset layer.

`Decoder` runs `Tokens` and decodes each word with its `CharsetDecoder`,
writing into a sink (`String` or `fmt::Write`). It holds back a `Space`
until it knows both neighbours decoded (in lenient mode a word that fails
stays literal, and so does the white space around it). With
`join_adjacent` (opt-in, on in `LENIENT`) the decoder recovers characters
split across words, which §5 forbids ("Each 'encoded-word' MUST represent
an integral number of characters"). Words are self-contained, so every word
that decodes strictly on its own is decoded on its own; only a word that is
invalid alone is joined with the following adjacent words (same charset and
language, at most four words, a word joined only if it is invalid alone too
or the joined octets are valid), and only where the backend's
`CharsetDecoder::can_join` allows: never for byte-order-mark charsets
(UTF-16, UTF-32: each word may start with its own mark) or code-switching
ones (ISO-2022, HZ, UTF-7: each word starts and ends in ASCII, §3).

Every `_into` / `_to_fmt` entry point decodes or encodes into a local
buffer and touches the destination only after success: on error a caller's
`String` or `Vec` is unchanged (contents and capacity), and a `fmt::Write`
sink receives nothing; only a failing sink can leave partial output.

`decode` returns `Cow::Borrowed` without allocating when the text is valid
UTF-8, contains no `=?` and has nothing to unfold.

Behaviour of the strict and lenient modes is unchanged from 0.1.0 (the
README's table), and the reviewed properties are kept: linear time (the
monotone `Finder` scans and the work-counting tests move into `tokens`),
nested comments handled iteratively, no recursion anywhere.

### Encoding

`EncodeMode::AsNeeded` (default; §5 "Use of encoded-words to represent
strings of purely ASCII characters is allowed, but discouraged") splits the
text at SPACE/TAB. A run stays literal when it is valid as is in the
placement (printable ASCII for `Text`; no `(`, `)`, `\` for `Comment`;
`atext` for `Phrase`), does not contain `=?`, and fits on a line of 998
characters (RFC 5322 §2.1.1) with what precedes it: the first-line offset
for a first run, otherwise at most 8 characters of white space; otherwise
it is encoded. White-space runs longer than 8 characters are encoded too
(keeping one SPACE/TAB next to literal text): a run may hold only one fold
(RFC 5322 §3.2.2 `FWS` forbids white-space-only lines), so the line after
a fold holds the whole run. Consecutive runs to encode are encoded together
with the white space between them (that white space would be dropped on
display, §6.2). `EncodeMode::Always` encodes the whole text (the 0.1.0
behaviour).

Words hold whole characters (§5) and are self-contained (§3); each word is
at most `max_word_length` (75) characters. Folding (default on) inserts
CRLF before existing white space between literal runs and words (RFC 5322
§3.2.2, so unfolding gives the text back exactly) and CRLF SPACE between
the words of one encoded run (dropped on display, §6.2), keeping every line
within `line_length` (76, §2) where possible; only a literal run longer than
the line can exceed it, never 998. A fold only ever uses white space of the
text's own (RFC 5322 §2.2.3 keeps the white space after a CRLF, so an added
SPACE would change the value): leading white space keeps its first
character as a fold point; when nothing fits after the first-line offset and
there is none, body-only encoding fails with `NoRoom`, while `encode_field`
folds in place of the space after the colon. Column arithmetic saturates and the
first-line offset is clamped to 998. `encode` (UTF-8, defaults) cannot fail
with these rules; should it ever, it falls back to one unfolded line of
one-character words rather than drop input. `first_line_offset` (or `encode_field`'s name)
accounts for the text before the body. "Q" writes only letters, digits and
`! * + - /` literally (§5 (3)), so words are valid in every placement.

`encode_field` validates the field name (RFC 5322 §3.6.8 `ftext`, 1-126
characters) and writes `Name: body`.

### Charset backends

`CharsetDecoder::decode(name, octets, strictness, out)` gets the charset
name as written (without the RFC 2231 language) and appends text. Strict:
report octets invalid in the charset, and for code-switching charsets octets
that do not end in ASCII (§3). Lenient: replace invalid octets with U+FFFD.
Either may answer `UnknownCharset` (§6.3: strict error, lenient leaves the
word as it is). `CharsetEncoder` encodes a word's text so that it is
self-contained; `is_stateless` lets the encoder append characters one by
one instead of re-encoding the word on every character (an optimisation;
the default `false` is always correct).

- `BasicCharsets` / `BasicCharset`: US-ASCII, ISO-8859-1 and UTF-8 with
  their IANA aliases, implemented in the crate (no tables), so the
  `no_std` build is useful.
- `CodePages` / `Charset` (`codepages`, default): the 112 registered
  charsets with a code page in `utilify-codepages`, unchanged.
- Others (encoding_rs, ICU, a test double) by implementing the traits;
  `examples/encoding_rs.rs` adapts `encoding_rs` in ~40 lines. A shipped
  `encoding_rs` feature was considered and left out: encoding_rs implements
  the WHATWG Encoding Standard, whose label table differs from MIME's
  (`iso-8859-1` is windows-1252, `utf-16` is little-endian, no §3 check),
  so it would be a lenient-only backend with surprising strict behaviour;
  a documented example makes the choice explicit.

## Feature flags

| Feature | Default | Meaning |
|---|---|---|
| `std` | yes | `alloc`; `From<Error> for std::io::Error`. |
| `alloc` | via `std` | The whole API (`no_std` + `alloc`). Without it the crate is empty. |
| `codepages` | yes | `std` + `utilify-codepages`: `Charset`, `CodePages`, the IANA table, `EncodedWord::decode`/`charset`; the free `decode*` functions use it. |

`core::error::Error` (stable since 1.81) is implemented in every build.
The core is `no_std + alloc` with `BasicCharsets`; `codepages` needs `std`
because `utilify-codepages` is std-only today (and its strict CJK reverse
tables use `std::sync::OnceLock`).

Standard integrations left out:

- `serde`: encoded-words are a header-field presentation, not a data
  format or a byte-to-text encoding one stores in documents; a `serde`
  helper would only wrap `encode`/`decode` and choose a context and
  charset for the user. Callers can do that in two lines.
- `tokio`, `futures-io`, `tokio-util`, `bytes`, and `std::io` streaming:
  the input is one header field body, already delimited and held in memory
  by the mail parser (RFC 5322 bounds lines at 998 characters; a field is a
  handful of lines). Decoding needs the whole body anyway (address-list
  phrases are only known at `<` or `:`; adjacent-word white space needs
  look-ahead). Text output goes to `String` or any `fmt::Write`, which
  covers formatters and buffers; there is nothing to frame and no I/O to
  await.
- `serde_json`: no JSON mapping.

Dependencies: `utilify-quoted-printable` (the "Q" codec of RFC 2047
§4.2: `encode_q_into` with `QPlacement::Phrase`, `decode_q_into`;
`default-features = false`, its `alloc` feature with ours, so the core
stays `no_std`), and `utilify-codepages` (optional). The §5 placement
checks on "Q" text and the per-octet "Q" length the word splitter needs
are in this crate (a unit test checks the length against the
quoted-printable encoder for all 256 octets). Dev-dependencies: `proptest` (workspace),
`encoding_rs` (for the example and a differential test; ~300 M downloads,
maintained by Mozilla/hsivonen, last release 2024).

## Resource limits

- Time: every entry point is linear in the input (decoding: each byte is
  examined a bounded number of times, checked by the work-counting tests;
  encoding: stateless charsets O(n), stateful ones O(n · word length) with
  the word length capped at `MAX_WORD_LENGTH` = 997).
- Memory: decoding output is at most a small constant times the input;
  up-front reservations are capped at 16 KiB (output, base64 octets, CJK
  decoding) and grow with validated output (checked with the workspace's
  counting allocator in `tests/alloc.rs`, which also checks that the
  borrowing paths allocate nothing);
  `Tokens` holds one `Vec` of spans (at most one per comment / phrase
  piece, so O(n)); no recursion. Joined words are bounded by the input.
- `max_word_length`: 75 in `STRICT` (§2), configurable, `None` in
  `LENIENT`; it applies to `decode*`, `Tokens` and `Decoder` alike.
  Encoding: `max_word_length` ≤ 997 and `line_length` ≤ 998 (RFC 5322
  §2.1.1), clamped by the setters.
- Stack: constant (iterative comment scanning); tested on a 512 KiB thread
  with deeply nested comments.

## Migration from 0.1.0 (unpublished)

| 0.1.0 | now |
|---|---|
| `decode(&[u8]) -> Result<String, Error>` | `decode(&I) -> Result<Cow<str>>` (`.into_owned()`) |
| `decode_with(&[u8], &DecodeOptions)` | same, returns `Cow` |
| `encode(&str)` always encodes | encodes only runs that need it; `EncodeMode::Always` for the old output |
| `encode_with(&str, &EncodeOptions)` with `EncodeOptions::with_charset` | `Encoder::new(charset).with_options(opts).encode(text)` |
| `Error::Variant { position, .. }` enum | `Error` struct: `kind()`, `offset()`, `line()`, `column()`, `charset()` |
| `Error::Undecodable { source: utilify_codepages::Error }` | `source()` is a `CharsetError` (no public dependency types) |
| `Charset::decode(bytes, OnError)` | `decode(bytes)` (fail), `decode_replacing(bytes)` (U+FFFD), `decode_lenient` |
| `Charset::encode -> Result<_, utilify_codepages::Error>` | `-> Result<_, CharsetError>` |
| `pub use utilify_codepages::OnError` | removed |
| `EncodedWord::decode_octets/decode` | same; plus `decode_octets_into`, `decode_into`, `as_str` |

## Test plan

- Spec vectors: every RFC 2047 §8 example, RFC 2231 §5, the §2–§6 rules
  and every error kind (existing `tests/rfc2047.rs`, migrated), errata 504,
  506, 5469.
- Differential: the 4818 mimelib cases (`tests/reference.rs`), plus
  `CodePages` lenient vs. the `encoding_rs` example backend on WHATWG
  labels whose meaning agrees.
- New: tokens (round trip of `as_str`, kinds and offsets, placements, strict
  errors fuse), `Cow` borrowing, `decode_into` / `decode_to_fmt`
  equivalence and atomicity, `join_adjacent`, error line/column,
  `Context::for_field`, custom backends and the tuple fallback,
  `BasicCharsets` against `CodePages` on their charsets, encoder
  `AsNeeded` (literal runs, placements, `=?` runs, line lengths with
  folding, `encode_field`), `encode_to_fmt` error propagation.
- Properties: round trips for every charset, both modes and placements,
  `encode_field` line lengths, unfold-exactness of folded output, never
  panics; tokens reassemble the input.
- Deep nesting: 100 000 nested comments decoded on a 512 KiB thread.
- Feature checks: `--no-default-features`, `--features alloc`, `std`,
  `codepages`, `--all-features`; `cargo +1.85 check --lib` for all of them.
- Fuzz targets: `decode` (all contexts, both modes, strict ⇒ lenient
  agreement, `decode_into`/`decode_to_fmt` agree), `tokens` (reassembly,
  decode via tokens consistent), `round_trip` (every charset, both modes,
  placements, folding, `encode_field`), each run ≥ 120 s.
