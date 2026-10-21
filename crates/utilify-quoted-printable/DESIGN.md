# utilify-quoted-printable: design

## Scope

- **RFC 2045 §6.7** Quoted-Printable Content-Transfer-Encoding: encoder
  (rules 1–5, text and binary modes, the "WARNING TO IMPLEMENTORS"), strict
  decoder (the §6.7 grammar and the NOTE on illegal substrings, items 1–5)
  and lenient decoder (the NOTE's robustness advice).
- **RFC 2047 §4.2** "Q" encoding of `encoded-text`, with the §5 placement
  rules (1) `*text`, (2) `comment`, (3) `phrase` for the encoder.

Out of scope, by design:

- The `=?charset?Q?…?=` framing, charsets and header folding of RFC 2047:
  that is `utilify-rfc2047`, which builds on this crate.
- MIME entity parsing (headers, multipart boundaries, RFC 2046): this crate
  works on the body octets of one part.
- Character-set conversion: the crate works on octets. Text-mode line breaks
  are recognised as ASCII CR/LF octets, which is what RFC 2045 §6.7 rule 4
  defines.

## Public API

```text
encode(&[u8]) -> String                  encode_with(&[u8], &EncodeOptions) -> String
encode_into(&[u8], &EncodeOptions, &mut String)
encode_to_fmt(&[u8], &EncodeOptions, &mut impl fmt::Write) -> fmt::Result
decode(&[u8]) -> Result<Vec<u8>>         decode_with(&[u8], &DecodeOptions) -> Result<Vec<u8>>
decode_into(&[u8], &DecodeOptions, &mut Vec<u8>) -> Result<()>

encode_q(&[u8]) -> String                encode_q_with(&[u8], QPlacement) -> String
encode_q_into(&[u8], QPlacement, &mut String)
decode_q(&[u8], Strictness) -> Result<Vec<u8>>
decode_q_into(&[u8], Strictness, &mut Vec<u8>) -> Result<()>

Encoder  (push-based, no I/O): new(EncodeOptions), encode_chunk(&[u8], &mut String), finish(&mut String)
Decoder  (push-based, no I/O): new(DecodeOptions), decode_chunk(&[u8], &mut Vec<u8>) -> Result<()>,
                               finish(&mut Vec<u8>) -> Result<()>, position()

EncoderWriter<W: io::Write>   (std)        io::Write; finish(), into_inner(), get_ref(), get_mut()
DecoderReader<R: io::Read>    (std)        io::Read; into_inner(), get_ref(), get_mut()
tokio::{EncoderWriter, DecoderReader}       (tokio)       AsyncWrite / AsyncRead
futures_io::{EncoderWriter, DecoderReader}  (futures-io)  AsyncWrite / AsyncRead
serde, serde::lenient, serde::q             (serde)       #[serde(with = "…")] helpers

EncodeOptions { mode, line_length, line_ending }   presets RFC2045
DecodeOptions { strictness, line_ending, max_whitespace_segments }   presets STRICT, LENIENT
Mode { Text, Binary }  LineEnding { CrLf, Lf }  Strictness { Strict, Lenient }
QPlacement { Text, Comment, Phrase }
Error (enum, positioned) + ErrorKind + Error::kind() + Error::position()
Result<T, E = Error>
```

`Encoder` and `Decoder` are the single implementation: the slice functions
run them over the whole input, the std and async adapters over chunks. So
streaming and one-shot results are identical by construction, and the
fuzzers check that for arbitrary chunkings.

The encoder holds at most two input octets back (it must know whether an
octet ends a line, rule 3, and whether a CR belongs to a CRLF, rule 4). The
decoder holds an unfinished escape (at most `=X`), a pending CR, and a run of
SPACE/TAB that may turn out to be transport padding (rule 3), all across
chunk boundaries, together with the current line's length.

Extension points: none in the specification (no alphabets, no extensions);
the options are the variation the RFCs allow.

### Errors

`Error` stays the positioned `#[non_exhaustive]` enum `utilify-rfc2047`
matches on (`InvalidEscape`, `EqualsAtEnd`, `InvalidCharacter`,
`BareLineBreak`, `LineTooLong`), unchanged. It gains `kind() -> ErrorKind`
(`#[non_exhaustive]`) and `position() -> usize` (byte offset in the input or
stream). Quoted-Printable is a byte-oriented transfer encoding and its errors
are located by byte offset; line/column is not tracked (doing so would change
the variants `utilify-rfc2047` matches on), but `Error::line_column(input)`
computes it for slice input. `Error` is `Copy + Eq + Hash + Send + Sync`,
implements `core::error::Error`, and `From<Error> for std::io::Error`
(`InvalidData`, the `Error` kept as the inner error, so
`io_error.get_ref().and_then(|e| e.downcast_ref::<Error>())` recovers it).
The I/O adapters report I/O failures as the inner `std::io::Error` unchanged
and decoding failures as such an `InvalidData` error.

Error precedence: decoders report the first error in input order. A line
that is too long (strict) is reported once the whole line has been seen, with
its full length (the line may end in transport padding, which does not
count). This differs from the previous slice decoder only in which error is
reported when a line has several.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `EncoderWriter` / `DecoderReader`, `From<Error> for io::Error` |
| `alloc` | via `std` | every encoder and decoder (`no_std` + `alloc`) |
| `serde` | no | `serde` helper modules (needs `alloc`) |
| `tokio` | no | `tokio::{EncoderWriter, DecoderReader}` (needs `std`) |
| `futures-io` | no | `futures_io::{EncoderWriter, DecoderReader}` (needs `std`) |

Without `alloc` the crate offers only the option and error types (every
operation produces output of input-dependent size).

Omitted standard features: `serde_json` (there is no value type), `tokio-util`
(Quoted-Printable does not frame messages; the async reader/writer adapters
are the streaming interface), `bytes` (no copies to save over `&[u8]` and
`Vec<u8>`).

Dependencies (all optional, all `[workspace.dependencies]`): `serde` (no
features; only `serialize_str` and a `Visitor` are used), `tokio` (no
features; its `io` traits are always available), `futures-io` (`std`). Dev:
`proptest`, `serde` (`derive`), `serde_json` (`std`), `tokio` (`rt`,
`macros`, `io-util`), `tokio-test` (`block_on` for the futures-io tests) and
`futures-util` (`io`). No other dependencies.

The async adapters require `Unpin` streams instead of using pin projection,
which would need `unsafe` or an extra dependency; `Box::pin` covers the
`!Unpin` case. `EncoderWriter` (sync) has no `Drop`-time finishing: the
writer must be finished explicitly (`finish`, or `shutdown` / `close` for
the async ones), because finishing can fail and `Drop` cannot report it.

## Resource limits

- Time: every entry point is linear in its input; no backtracking.
- Memory, slice APIs: output is at most `3 × input + soft breaks` (encode)
  and at most `2 × input` (decode; a bare LF may become CRLF in lenient
  mode). Encoders reserve output capacity from the input length (every input
  is encodable); decoders reserve nothing up front and grow the caller's
  buffer only as decoded octets need room.
- Memory, streaming: `Encoder` holds 2 octets. `Decoder` holds pending
  SPACE/TAB run-length encoded, so padding of any length keeps its rule 3
  meaning. In strict mode it records at most 76 octets' worth (beyond that a
  run is either padding or makes the line too long). In lenient mode a run
  that alternates SPACE/TAB more than `max_whitespace_segments` (default
  1024) times fails with `Error::WhitespaceLimit` rather than be decoded
  differently. The adapters use fixed 8 KiB input chunks.
- Reservations: decoders never reserve; the caller's `Vec` grows only when
  decoded octets need room, so a full, populated buffer is untouched by
  invalid input or padding (checked with `utilify-alloc-counter`). On
  error, caller buffers are left exactly as they were (`decode_into`,
  `decode_q_into`, `Decoder::decode_chunk` / `finish`); the readers still
  hand out octets decoded before an error first.
- Readers keep decoded output as a queue of literal blocks and octet runs:
  a white-space run that turns out to be data stays a count and is expanded
  only into the caller's read buffer, across as many reads/polls as needed.
  A read or poll hands out at most 64 KiB, whatever the size of the
  caller's buffer (tokio: and initialises no more of its `ReadBuf`), so
  the expansion is budgeted per poll; held white space with many SPACE/TAB
  alternations (up to `max_whitespace_segments`) is moved into the queue as
  one list and its runs are traversed only as they are read. Audit fix:
  before, a lenient 32 MiB run was expanded into a 32 MiB buffer in one
  poll (33,554,433 octets, 1.7 ms); now 64 KiB per poll.
- Async: one budget per public poll (32 inner calls), shared by the drain,
  flush and shutdown/close steps and by the read loop, charged for every
  inner call (short reads/writes and `Interrupted` included); when spent,
  the adapter wakes the task and returns `Pending`. All adapters are
  cancel-safe: progress lives in the adapter.
- I/O contracts: a failing `write` accepts none of its bytes (pending output
  is drained before input is taken). Encoding has no data errors, so a
  failed `finish` / `shutdown` / `close` is always a wrapped-writer error and
  is retryable like `BufWriter`: the retry continues the outstanding drain
  and finalisation and returns `Ok` only once everything was written.
  Decoding errors are permanent (sticky).
- Long lines: lenient decoding of lines longer than the default
  `max_whitespace_segments` whose white space alternates SPACE/TAB needs a
  higher limit; `DecodeOptions::for_line_length(n)` derives it.
- Encoder output under `EncodeOptions::RFC2045` (any mode) always passes the
  strict decoder. `line_length > 76` and `LineEnding::Lf` are documented
  departures from RFC 2045 that only the lenient decoder accepts.
- Stack: no recursion.
- serde: the helpers decode what the deserializer hands them, under the
  same bounds.

## Migration

All existing items stay with the same signatures and behaviour (the brief:
`utilify-rfc2047` uses `encode_q`, `decode_q`, `Strictness`, `Error` and its
variants). Changes:

- New items listed above; `Mode`, `LineEnding`, `Strictness` gain `Default`.
- `DecodeOptions` gains `max_whitespace_segments`; `Error` gains
  `WhitespaceLimit` (lenient decoding can fail on that limit only).
- The `serde` byte helpers encode in binary mode, so bytes round-trip
  exactly (CR/LF are escaped).
- Decoders leave caller buffers unchanged on error.
- When a strict input has several errors, the first in input order is
  reported (previously a bare LF or an overlong line could be reported ahead
  of an earlier error).
- `std` is a default feature; `--no-default-features --features alloc` is
  the `no_std` build.

## Test plan

- RFC 2045 §6.7 rules 1–5 and NOTE items 1–5, RFC 2047 §4.2 and §8 vectors,
  §5 placements (existing `tests/rfc2045.rs`, `tests/rfc2047.rs`, extended).
- Differential: mimelib-encoded corpus must strict-decode to mimelib's
  octets (existing `tests/reference.rs`), also through `DecoderReader`.
- Streaming: every split point / byte-at-a-time chunking gives the slice
  result (unit tests and proptest), for both encoder and decoder, success and
  error (same error, same position); writer behaviour with short writes and
  `Interrupted`.
- Async: tokio and futures-io adapters on in-memory streams, round trips
  and error propagation.
- serde: round trips through `serde_json` for each helper, error on invalid
  input.
- Limits: long white-space runs in strict and lenient mode, 4 MB inputs on a
  512 KiB stack.
- Features: `cargo check` for no-default, `alloc`, each feature alone, all.
- Fuzz: `decode`, `decode_q`, `round_trip` (existing), plus `streaming`
  (random chunking of encoder and decoder vs slice) and `serde` (helpers on
  arbitrary strings), 120 s each.
