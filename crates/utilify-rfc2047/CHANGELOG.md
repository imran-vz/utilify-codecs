# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0] - unreleased

### Added

- RFC 2047 encoded-word decoding of header field bodies: "B" and "Q",
  dropping of linear white space between adjacent words (§6.2),
  75-character limit (§2), RFC 5322 unfolding; strict mode with positioned
  errors (byte offset, line, column) and lenient mode for real-world mail.
- Placement (§5, §6.1) by `Context`: unstructured text, structured fields
  (comments only, nested, with quoted-pairs), address lists (display names
  and group names as phrases, addresses never decoded), phrases, and
  `Literal` (Received); `Context::for_field` picks the context from the
  field name (RFC 5322 §3.6, RFC 2045, RFC 2183). The comment and phrase
  "Q" restrictions of §5, with errata 504 and 5469; erratum 506 for
  `especials`.
- `decode`/`decode_with`/`Decoder::decode` return `Cow<str>` and borrow
  when there is nothing to decode or unfold; `Decoder::decode_into`
  (append to a `String`) and `Decoder::decode_to_fmt` (any `fmt::Write`).
- `DecodeOptions::with_join_adjacent`: recover characters split across
  adjacent words by joining a word that is invalid alone with its
  neighbours in the same charset (never for BOM or code-switching
  charsets; `CharsetDecoder::can_join`); on in `LENIENT`.
- `tokens()` / `Tokens`: an iterator over the text, white space and
  encoded-words of a field body, covering it exactly; `Token`,
  `TokenKind`, `Placement`.
- Encoder (`Encoder`, `encode`, `encode_with`): `EncodeMode::AsNeeded`
  (default; only runs that need it) or `Always`; placements (text,
  comment, phrase); "B" or "Q"; RFC 2231 language; folding before existing
  white space within a configurable line length (76 by default);
  `encode_field` writes `Name: body` folded for the field name;
  `encode_into`, `encode_to_fmt`.
- Pluggable charsets: `CharsetDecoder` and `CharsetEncoder` traits
  (implemented for references, boxes, and `(A, B)` fallback pairs),
  `CharsetError`; built-in `BasicCharsets` / `BasicCharset` (US-ASCII,
  ISO-8859-1, UTF-8 with their IANA aliases).
- Feature `codepages` (default): `Charset` (the 112 IANA-registered
  charsets with a code page in `utilify-codepages`, 433 names and aliases;
  `decode`, `decode_replacing`, `decode_lenient`, `encode`) and the
  `CodePages` backend; the registered CJK charsets as their standards
  define them in strict mode (GB 2312, KS X 1001, Big5-1984 repertoires;
  JIS X 0208/0212 mappings; RFC 1468's formal syntax), Windows pages in
  lenient mode.
- `no_std` + `alloc` support (features `std`, `alloc`); `From<Error> for
  std::io::Error`.
- `EncodedWord` for single words: `parse`, parts, `decode_octets`,
  `decode_octets_into`, `decode_into`, `decode`, `Display`.
- Examples: `decode`, `tokens`, `encode_field`, `encoding_rs`.
- Folding never adds white space: a body that cannot start on the first
  line and has no leading white space of its own is `NoRoom`;
  `encode_field` folds in place of the space after the colon.
- Errors never touch the destination: `_into` buffers are unchanged
  (capacity included) and `_to_fmt` sinks receive nothing; reservations
  are capped at 16 KiB.

### Not supported

- ISO-2022-CN and ISO-2022-CN-EXT (they need CNS 11643), and other
  charsets without a code page; callers can add them through
  `CharsetDecoder`.
