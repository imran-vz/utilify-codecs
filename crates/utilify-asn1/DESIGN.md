# utilify-asn1 design

## Scope

The crate implements **ITU-T X.690 (02/2021)** — the Basic, Canonical and
Distinguished Encoding Rules — for the universal types of **ITU-T X.680
(02/2021)**, without an ASN.1 schema compiler.

Covered:

- Decoding of any BER, CER or DER encoding: identifier octets of any form
  (8.1.2), definite and indefinite lengths (8.1.3), primitive and
  constructed encodings, end-of-contents (8.1.5).
- Validation of every universal type whose encoding X.690 defines, under
  the selected rules: clause 8 (BER) always; clause 9 (CER) or clause 10
  (DER) plus clause 11 (both) on request. All the checks that the earlier
  review rounds added stay as they are (fixed forms for every assigned
  universal tag, INTEGER/OID minimality, BOOLEAN, REAL 8.5 and 11.3,
  BIT STRING unused bits including nested segments, SET / SET OF order,
  time formats 11.7 / 11.8, character-string repertoires and the ISO/IEC
  10646 code-extension restrictions).
- Typed views of the universal values: BOOLEAN, INTEGER and ENUMERATED (any
  size), BIT STRING, OCTET STRING, NULL, OBJECT IDENTIFIER and RELATIVE-OID
  (arcs of any size), REAL (all binary, decimal and special forms, with
  `f64` conversion both ways), the restricted character strings, UTCTime and
  GeneralizedTime.
- Encoding: an `Encoder` that writes BER (definite or indefinite
  lengths), CER (clause 9: indefinite constructed lengths, 1000-octet string
  fragments, sorted SETs) and DER (clause 10: definite lengths, primitive
  strings, sorted SETs), with the same content validation as the decoder.
- A text dump of a decoded tree.
- Integrations: `std::io` streaming, tokio and futures-io async readers, a
  tokio-util TLV codec, and a serde data format.

Out of scope, and why:

- **Schema-dependent rules.** DER/CER rules that need the ASN.1 definition
  cannot be checked from the encoding alone: DEFAULT values must be omitted
  (11.5); named-bit-list trailing zero bits (11.2.2); telling a SET from a
  SET OF (10.3 versus 11.6, approximated as before: either order is
  accepted, encoding order is required when a tag repeats); the CER order of
  untagged CHOICE components in a SET (9.3). The README states each.
- **ISO 2022 interpretation** (TeletexString, VideotexString,
  GraphicString, GeneralString, ObjectDescriptor, 8.23.5 and 11.4): their
  contents are not interpreted; strict CER/DER rejects non-empty values
  unless `allow_unvalidated_strings` is set (unchanged behaviour).
- **TIME, DATE, TIME-OF-DAY, DATE-TIME, DURATION, OID-IRI,
  RELATIVE-OID-IRI** (8.21, 8.22, 8.26): their form is checked (primitive);
  their contents are exposed as raw octets. The X.680 clause 38 syntax of
  TIME depends on property settings from the schema.
- **EXTERNAL, EMBEDDED PDV, CHARACTER STRING** are SEQUENCE types and are
  read as constructed elements (form checked).
- **PER, XER, JER, OER** are other Recommendations (X.691, X.693, X.697,
  X.696).
- **`serde_json` feature**: the only standard JSON mapping for ASN.1 is JER
  (X.697), which is schema-driven; a schema-less mapping of the tree to JSON
  would be ambiguous (SET versus SEQUENCE, string types, tags), so the
  feature is omitted. Users can deserialize into their own serde types and
  serialise those as JSON.

## Architecture

One validating **sans-IO core** (`core.rs`) holds the decoding state: the
stack of open constructed elements and their pending checks (segment tags,
nested BIT STRING unused bits, CER fragment sizes, SET order). It is fed a
window of bytes (with its absolute offset) and returns either an event or
"need more bytes up to offset N". Every reader is a thin driver of it:

| Driver | Input | Memory |
|---|---|---|
| `Reader<'a>` | `&'a [u8]` | the frame stack; events borrow the input |
| `parse` / `parse_all` / `parse_prefix` | `&'a [u8]` | the `Element<'a>` tree, built iteratively from `Reader` events |
| `StreamReader<R: Read>` | `std::io::Read` | bounded by `max_buffered_len` |
| `tokio::StreamReader`, `futures::StreamReader` | async readers | the same |
| `codec::ElementCodec` | `BytesMut` | bounded by `max_element_len` |

`RawWalker` (`raw.rs`) is separate from the core on purpose: it checks
only the structure of X.690 8.1, for tools that render malformed input.
It keeps one frame per open element and finds the end of an indefinite
length with a forward scan that skips definite-length children by their
length and records the ends of nested indefinite-length ones, so each byte
is scanned at most once.

Because the core keeps its own stack, no decoder recurses: nesting is
bounded by `max_depth` in memory, and the call stack is constant. Tree
construction, encapsulation detection, re-encoding and the dump are all
iterative.

### Public API

```text
Tag, Class, universal::*, Length, Header       identifiers and lengths (no alloc needed)
Rules { Ber, Cer, Der }                         which rules to enforce / produce
DecodeOptions                                   rules, limits, detect_encapsulated, allow_unvalidated_strings
Error, ErrorKind, Result                        one error type for the crate

Reader<'a>          next() -> Option<Event<'a>>, peek, skip, position, depth
Event<'a>           Start(Header) | End(Header) | Primitive(Header, &'a [u8])
                    | PrimitiveStart(Header) | Chunk(&'a [u8]) | PrimitiveEnd(Header)   (streaming only)
Element<'a>, Content<'a>                        borrowing tree; value(), walk(), to_vec(), raw
parse, parse_all, parse_prefix                  slice -> tree

Value<'a>                                       typed universal value
Integer<'a>, BitString<'a>, Oid<'a>, Arc, Real<'a>, RealKind,
StringType, Time<'a>, TimeKind, TimeFields       typed views (Cow-backed: borrowed when decoded, owned when built)

Encoder<O: Output = Vec<u8>>, EncodeOptions, Output
                    typed writers (boolean, integer, ..., sequence(|e| ..), set, set_of,
                    explicit, implicit, raw, element), begin / begin_set /
                    begin_set_of / end for streaming, output_mut, flush / close
                    (retryable after output errors), finish(), into_output
                    Output::write follows io::Write::write: accepts a prefix,
                    Err = nothing accepted; the encoder retries only the rest

dump, dump_to (core::fmt::Write), dump_bytes, DumpOptions
oid_names                                       RFC-derived OID name table

std:        StreamReader<R> (next, read_element), read_element(&mut R, &DecodeOptions), IoOutput<W>
tokio:      tokio::StreamReader<R> (next, read_element; cancel-safe)
futures-io: futures::StreamReader<R> (next, read_element; cancel-safe)
tokio-util: codec::ElementCodec
serde:      serde::{to_vec, to_vec_with, to_writer, from_slice, from_slice_with, from_reader,
            Serializer, Deserializer, Explicit, Implicit, SetOf, RawElement, CharString, Enumerated}
```

Extension points: the `Output` trait (where encoded bytes go); `Reader`
events for custom schema-driven decoders; `Encoder::begin`/`end`/`raw` for
custom types; serde for user types; `RawElement` for open types (`ANY`).

### Errors

`Error` is a struct with `kind() -> ErrorKind` (`#[non_exhaustive]`:
`UnexpectedEnd`, `TrailingData`, `InvalidTag`, `InvalidLength`,
`InvalidValue`, `NotCanonical`, `DepthLimit`, `LengthLimit`,
`UnexpectedTag`, `InvalidInput`, `Unsupported`, `Message`, `Io`),
`offset() -> Option<u64>` and `reason() -> &str` (the X.690 clause is
cited in the reason). It is `Clone`, `PartialEq`, `Send + Sync + 'static`,
implements `core::error::Error` (`source()` is the wrapped `io::Error`,
held in an `Arc`), `serde::ser::Error` / `serde::de::Error`, and
`From<Error> for std::io::Error`. `Result<T, E = Error>`.

## Feature flags

| Feature | Default | Effect |
|---|---|---|
| `std` | yes | `std::io` streaming (`StreamReader`, `read_element`, `IoOutput`), `From<Error> for io::Error`; implies `alloc` |
| `alloc` | via `std` | everything except I/O: readers, tree, values, encoder, dump. Without it the crate offers `Tag`, `Class`, `Length`, `Header::decode`, `Rules` and `Error` only |
| `serde` | no | the DER/CER/BER serde data format (implies `alloc`) |
| `tokio` | no | `tokio::StreamReader` (`next`, `read_element`; cancel-safe) over `tokio::io::AsyncRead` |
| `futures-io` | no | the same over `futures_io::AsyncRead` |
| `tokio-util` | no | `codec::ElementCodec` (`Decoder` + `Encoder`), implies `bytes` |
| `bytes` | no | `Output` for `bytes::BytesMut` (encode straight into a `BufMut`) |

`serde_json` is omitted (see Scope).

**Async writing is out of scope.** The `Encoder` is driven by synchronous
typed calls (and serde, which is synchronous); an async writer would need
an async mirror of every typed method and of the serializer, and could not
stream a DER value anyway, since its length must precede its contents. The
`Encoder` already holds at most `EncodeOptions::max_buffered_len` (a finite
limit, 16 MiB by default) and streams everything else to its `Output`. Async
code encodes into an `Encoder<Vec<u8>>`, drains what is finished with
`core::mem::take(enc.output_mut())` between calls, and writes those bytes
with its runtime's `write_all`. This drain pattern bounds memory only when each
synchronous call's output is bounded: one call that writes a large
primitive (or ends a large buffered element) puts all of it into the `Vec`
before the async code can drain it. Callers that need a hard bound split
large values themselves (for example several OCTET STRINGs, or CER, whose
constructed values stream) or use a synchronous `IoOutput` on a blocking
thread.

**Async reading** has no counterpart of the free function `read_element`:
that function never reads past the element, which keeps its progress in the
call, so it could not be cancel-safe. `StreamReader::read_element` keeps the
partly read element in the reader instead (sync and async).

`no_std`: the crate is `#![no_std]`; `alloc` uses `alloc::{vec, string,
borrow}`; errors implement `core::error::Error`. Dependencies are only
the workspace's optional `serde`, `tokio`, `tokio-util`, `futures-io` and
`bytes`; dev-dependencies `proptest`, `tokio` (rt, macros), `futures-util`,
`serde` derive, the workspace's `utilify-alloc-counter` and `serde_json`, and
`bincode` 1.3 (test-only: the serde types must round-trip through foreign
formats; bincode is the most widely used compact serde format and is
maintained). No other crates.

## Resource limits

`DecodeOptions` (all finite by default):

| Limit | Default | Applies to |
|---|---|---|
| `max_depth` | 100 | every decoder (slice, tree, stream, async, codec, serde): nesting depth, including encapsulated values |
| `max_buffered_len` | 1 MiB | streaming readers: the largest primitive delivered whole, a validated primitive (which must be buffered), and the bytes retained to check DER/CER SET order. Larger OCTET STRING / BIT STRING / non-universal contents are delivered in chunks |
| `max_element_len` | 16 MiB | whole-element reads from a stream: `read_element` (sync/async), `ElementCodec` frames, `serde::from_reader` |

Contents are validated incrementally (the character strings by repertoire
and ISO/IEC 10646 rules, OBJECT IDENTIFIER subidentifiers), at most 64 KiB
per decoder step, so an async poll never scans a whole large value; a
constructed string is checked over its segments without holding them.
REAL, UTCTime and GeneralizedTime are checked in one pass and their contents
are limited to 64 KiB (`MAX_SCALAR_LEN`).

Slice decoding needs no length limit (everything is bounded by the input
and is linear in it). `EncodeOptions::max_depth` (100) bounds the encoder
and serializer nesting. Every conversion stays linear: OID arcs above 1024
bits and INTEGERs above 1024 bits are shown in hexadecimal.

### Decisions made while implementing

- **The dump stays a consumer of the tree** (which is built from `Reader`
  events). Its format prints each constructed element's child count on
  the element's own line, which a single streaming pass cannot know; the
  tree keeps it linear. Streaming users print from `StreamReader` events
  (see `examples/stream.rs`).
- **serde OPTIONAL**: serde's `Option` visitor cannot be retried, so an
  untagged `Option` can only be absent at the end of a SEQUENCE; the
  serializer rejects encodings that would be ambiguous, and tagged
  optionals use `Explicit<Option<T>, N>` / `Implicit<Option<T>, N>`
  (the wrapper peeks at the tag). This is the X.680 rule that optional
  components need distinct tags, applied mechanically.
- **serde recursion** uses the call stack once per nesting level (serde
  derive is recursive); `max_depth` bounds it, and a test runs depth 100 on
  a 512 KiB stack.
- **Streaming memory** is about twice `max_buffered_len`: the previous SET
  component retained for the order check plus the current buffered
  primitive.

## Migration from the previous API

| Before | After |
|---|---|
| `Options`, `Mode::{Der, Ber}` | `DecodeOptions`, `Rules::{Der, Cer, Ber}` (`DecodeOptions::der()`, `::ber()`, `::cer()`) |
| `Error::NotDer { offset, reason }` etc. (enum) | `Error` struct: `kind() == ErrorKind::NotCanonical`, `offset()`, `reason()` |
| `Error::Empty` | `ErrorKind::UnexpectedEnd` at offset 0 |
| `Element` (owned `Vec<u8>` contents) | `Element<'a>` borrowing the input; new `raw` field (whole encoding) |
| `Value::OctetString(&[u8])`, `Value::String(_, String)` | `Cow` payloads; BER constructed strings are concatenated |
| `Integer(pub &[u8])`, `Oid`, `BitString { unused_bits, bytes }` | Cow-backed `Integer<'a>`, `Oid<'a>`, `BitString<'a>` with constructors for encoding |
| `encode_oid(&str) -> Option<Vec<u8>>` | `Oid::from_str` / `"1.2.3".parse::<Oid>()` |
| `decode_hex` | removed (not ASN.1) |
| `dump_der` | `dump_bytes`; new `dump_to` |
| — | `Reader`, `StreamReader`, async readers, `Encoder`, codec, serde |

## Test plan

- **Spec vectors** (`tests/spec_vectors.rs`): every X.690 example and rule,
  by clause, ported to the new error API; new CER clause 9 vectors.
- **Conformance**: Wycheproof ECDSA DER signatures and the OpenSSL
  material (certificates, keys, CSRs, CRLs, CMS BER streams, PKCS #12),
  kept as before.
- **Encoder** (`tests/encode.rs`): X.690 examples encoded under each rule
  set; every encoder output re-decodes under the same rules; CER
  fragmentation at 1000 octets; SET / SET OF sorting; REAL from `f64`.
- **Readers agree**: proptests and fuzz targets check that `Reader`,
  `StreamReader` (with 1-byte reads), the async readers and `parse` accept
  the same inputs and produce the same events.
- **Property tests**: round trips for generated DER/BER trees, typed
  values (`Integer`, `Oid`, `Real` from `f64`), encoder → decoder, serde
  round trips, never-panic on arbitrary bytes.
- **Async tests**: tokio and futures-io readers on byte-at-a-time readers.
- **serde tests**: structs, OPTIONAL via trailing and tagged components,
  CHOICE enums, SET OF ordering, implicit/explicit tags, borrowed strings and
  bytes, RFC 5280 certificate parsing into typed structs.
- **Deep nesting**: decode, re-encode, dump, stream and deserialize at the
  depth limit on a 512 KiB stack.
- **Feature combinations**: `--no-default-features`, `--features alloc`,
  each feature alone, `--all-features`, MSRV 1.85 for the library.
- **Fuzz targets**: `parse_der`, `parse_ber` (kept), `parse_cer`,
  `stream` (stream reader versus slice reader), `encode` (encoder output
  re-decodes), `serde` (deserialize arbitrary DER into a typed struct,
  re-serialize, re-deserialize).
