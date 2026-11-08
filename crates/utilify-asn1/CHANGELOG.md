# Changelog

All notable changes to this crate are documented here. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- `RawWalker` and `RawElement`: a lenient, non-validating walk over the
  TLV structure of any BER/CER/DER input, yielding each element's offset,
  depth, raw identifier octets, class, constructed bit, tag number (`None`
  above `u64`), header length, length and contents range. Only structural
  problems (X.690 8.1: truncation, contents past the end or the parent, the
  `0xFF` length octet, indefinite primitives, missing end-of-contents) and
  `max_depth` fail, with their offset. Iterative and linear.
- `RawElement::encapsulated` and `is_element_sequence`: test whether
  primitive contents (BIT STRING after a zero unused-bits octet) are a
  complete sequence of elements, with the same leniency.
- `Oid::subidentifiers`: OID contents as encoded, without the 8.19.4 split
  of the first subidentifier.

### Fixed (library review round 11)

- CER accepts a BIT STRING whose last fragment holds only the unused-bits
  octet (X.690 9.2: 1..=1000 contents octets per fragment, the unused-bits
  octet included), in every reader and in serde; an OCTET STRING fragment
  with no contents octets is still refused. The encoder still writes the
  minimal CER form, with data in the last fragment; decoding also accepts
  the empty final segment, so CER acceptance is not a byte-uniqueness check
  (X.690 7.4 vs 8.6.4 / 9.2).

### Fixed (library review round 10)

- Under CER the generic `Encoder::primitive` / `string_bytes` paths split a
  BIT STRING longer than 1000 contents octets into BIT STRING fragments,
  each with its own unused-bits octet (8.6.4.1, 9.2), exactly as
  `Encoder::bit_string` does; every other string type keeps OCTET STRING
  fragments (8.7.3, 8.23.3), with or without an implicit tag.

### Fixed (library review round 9)

- Field-based time encoding (`TimeFields::to_text`, `Encoder::utc_time` /
  `generalized_time`) checks the 64 KiB limit and the fraction's digits on
  the borrowed fields before building text, and validates without
  allocating.
- The serde OID contents limit (64 KiB) also applies when deserialising,
  for every tagging form, so serde round trips are symmetric; the core
  reader and encoder are not bound by it.

### Fixed (library review round 8)

- serde staging of OBJECT IDENTIFIER and time contents checks the limit
  (64 KiB, documented) and validates the borrowed contents before copying
  them.

### Fixed (library review round 7)

- serde: a value with a reserved name is one transaction: the encoder's
  frames, pending tags and the serializer's state are checkpointed for the
  whole dispatch and restored on any failure; OBJECT IDENTIFIER and time
  contents are staged and written only once the payload is complete, and
  EXPLICIT / IMPLICIT payloads close their frame at the payload's end. The
  one irreversible case (BIT STRING / character-string contents already
  streamed, then a serde tuple-contract violation) poisons the encoder and
  is documented on `Serializer`.
- Implicitly tagged time values hit the 64 KiB limit before validation or
  concatenation; time validation no longer copies the fraction.

### Fixed (library review round 6)

- UniversalString validation kept its partial-character carry across
  segments (BMP and UTF-8 too; every split position is tested). Found by the
  stream fuzzer; its input is in the corpus and a regression test.
- Lossless serde in human-readable formats: `Real` is its contents octets
  in every format; OID text accepts arcs of any size (decimal, or the `0x`
  hex `Display` writes above 1024 bits).
- Private-protocol payloads are checked field by field for their exact
  type, and a malformed payload rolls the encoder back (including a pending
  implicit tag) or poisons it if bytes already went out.
- The 64 KiB REAL / time limit applies on encode and on implicitly tagged
  typed decoding too.
- DER / CER SET OF order comparisons run in bounded slices across decoder
  steps; `StreamReader::read_element` hands its buffer over instead of
  copying the element.

### Fixed (library review round 5)

- serde private protocol: one reserved `$utilify_asn1::` newtype name per
  type, all metadata in the payload (`BitString` = `(unused bits, bytes)`,
  `CharString` = `(tag number, text)`, `Oid`, `Time`, tagging wrappers =
  `(class, number, value)`), so every value round-trips through foreign
  formats (tested with serde_json and bincode). The serializer checks the
  payload shape (errors before writing) and keeps protocol state inside the
  payload; other `$utilify_asn1::` names are refused.
- `StreamReader::read_element` charges only the element's own bytes to
  `max_element_len` (not read-ahead).
- I/O errors of the inner reader are no longer sticky: a later call reads
  again; malformed-data errors stay sticky.
- Contents validation is incremental (character strings, OIDs), at most
  64 KiB per decoder step, and async readers yield between steps; REAL and
  time contents are limited to 64 KiB.
- `EncodeOptions::allow_unvalidated_strings`: under CER and DER the encoder
  refuses non-empty ISO 2022 string types by default, like the decoder.

### Fixed (library review round 4)

- Stream readers: `next()` is refused (`InvalidInput`) while a cancelled
  `read_element` is unfinished, and an active capture is bounded by
  `max_element_len` on every polling path.
- serde `BitString` and `CharString` pass their bits / text borrowed to the
  encoder's streaming paths (no whole-value copies); `CharString::new`
  validates BMP / Universal text without transcoding it.
- Encoder closures cannot end or cancel frames they did not open (error,
  no state change), so rollback never meets a replaced frame.
- `flush` writes the completed bytes before the first buffering element,
  and returns `Ok` only when nothing flushable is pending.
- Resuming an interrupted value checks its length and a 64-bit FNV-1a hash
  of the bytes already written; the documented precondition is a value
  that encodes to identical bytes.

### Fixed (library review round 3)

- Encoder frames count their completed components instead of inferring
  emptiness from buffer offsets (which went stale once streamed bytes were
  written): partial output no longer drops an EXPLICIT component, and an
  EXPLICIT tag must hold exactly one element (8.14.3).
- The bytes kept after an interrupted streamed write are bounded by
  `max_buffered_len`; a larger remainder makes the call fail, and repeating
  it with the same value resumes where the output stopped.
- Closure rollback restores the enclosing frame (or poisons the encoder
  when that is impossible); no panic on misuse.
- Checks use the tag actually written: an IMPLICIT UNIVERSAL tag must be
  the type's own, tag 0 is refused, and constructed strings / unsorted SETs
  cannot be produced by retagging.
- CER fragments count against `max_depth`; `end` accounts for length
  octets and end-of-contents within `max_buffered_len`.
- BIT STRING and BMPString / UniversalString values stream without copying
  the payload (text is transcoded in bounded chunks).
- `Integer::parse_text` (and human-readable serde) accepts every form
  `Display` writes; `Integer::from_sign_magnitude` added.

### Fixed (library review round 2)

- serde: a SEQUENCE OF / SET OF component that consumes no input is
  rejected (no endless absent elements).
- `Output::write` now follows `io::Write::write` (accepts a prefix, `Err`
  accepts nothing). The encoder tracks what the output accepted, never
  loses or duplicates bytes on an output error, and retries only the rest
  in the new `flush` / `close` (BufWriter-style); `finish` = `close` plus
  the output; `into_output` added.
- The encoder streams primitive contents and CER fragments straight from
  the caller's slice (at most 64 KiB per write); buffered elements are
  bounded by the new `EncodeOptions::max_buffered_len` (16 MiB).
- The encoder refuses structures it could not check: hand-made
  constructed strings, an unsorted `begin(Tag::SET)` under CER/DER, and an
  empty EXPLICIT tag (8.14.3).
- Async readers: `StreamReader::read_element` (sync and async) keeps the
  partly read element in the reader, so it is cancel-safe; the async free
  `read_element` functions were removed (they could not be). One budget per
  call is charged for every inner read, `Interrupted` included.
- `ElementCodec` no longer reserves from a declared length, and its encoder
  applies `max_element_len` before touching the destination.
- BMPString / UniversalString encoding validates the text before
  allocating.
- README rules table documents the BER defaults and `allow_invalid_strings`.

### Fixed (library review round 1)

- Async readers are cancellation-safe (reads go to a scratch buffer and are
  committed only when complete) and yield cooperatively after a bounded
  amount of work.
- Byte-at-a-time readers no longer re-initialise the buffer per read.
- `ElementCodec` enforces `max_element_len` however the input is split,
  and reserves at most 64 KiB at a time.
- Character-string repertoires (X.680 41, X.690 8.23) and the time syntax
  (X.680 46, 47) are checked under BER too (`ErrorKind::InvalidValue`);
  `DecodeOptions::allow_invalid_strings` restores the lenient BER
  behaviour. Under CER and DER these are now `InvalidValue` rather than
  `NotCanonical`.
- Constructed character strings (BER, CER) are validated over their
  concatenated contents.
- serde: OPTIONAL absence no longer leaks across nesting; collection
  elements must have an encoding; empty EXPLICIT tags and empty CHOICE
  alternatives are rejected (8.14.3); absence propagates through nested
  wrappers; `SetOf` enforces SET OF order (11.6) with or without an
  implicit tag; IMPLICIT is refused on every enum (use `Enumerated`);
  empty input and values with no encoding are rejected.
- `Encoder::raw` (and serde `RawElement`) check the element against the
  remaining depth budget.

## 0.1.0 (unreleased)

### Added

- BER/DER decoder per ITU-T X.690 (02/2021): high tag numbers, definite and
  indefinite lengths, primitive and constructed encodings, universal types
  including arbitrary-size INTEGER and OID arcs, strings and times.
- CER (X.690 clauses 9 and 11) for decoding and encoding: indefinite
  constructed lengths, 1000-octet string fragments, sorted SETs.
- A sans-IO validating core shared by every reader; no decoder recurses.
- `Reader` (borrowing pull reader with `peek`, `skip`, `read_raw`,
  `read_element`), `Event`.
- `StreamReader` over `std::io::Read` and `read_element`, in bounded memory
  (`DecodeOptions::max_buffered_len`, `max_element_len`).
- `tokio::StreamReader` / `tokio::read_element` (feature `tokio`) and
  `futures::StreamReader` / `futures::read_element` (feature `futures-io`).
- `codec::ElementCodec` for `tokio_util::codec` (feature `tokio-util`).
- `Encoder` with `EncodeOptions` for BER (definite or indefinite), CER and
  DER: typed writers, SET / SET OF sorting, EXPLICIT and IMPLICIT tags,
  checked raw elements, `Output` sinks (`Vec<u8>`, `IoOutput`, `BytesMut`).
- Typed values: `Integer`, `BitString`, `Oid` (with `FromStr`), `Real`
  (`f64` conversion both ways, canonical form), `CharString`, `Time` /
  `TimeFields` (encoding from fields).
- serde data format (feature `serde`) with `Explicit`, `Implicit`,
  `SetOf`, `RawElement` and `Enumerated`.
- `dump_to` (any `core::fmt::Write`); the dump, the OID name table and the
  `Element` tree.
- `no_std` + `alloc` support.
- REAL contents validation (8.5) and canonical form (11.3); REAL zero must
  use its own encodings (8.5.2, 8.5.3) and an NR3 zero exponent its plus
  sign (ISO 6093 8.3).
- OID arcs wider than 1024 bits are rendered in hex (`Arc::Hex`), keeping
  OID conversion linear.
- CER and DER SETs must be in tag order or encoding order, and in encoding
  order when a component tag repeats.
- IA5String rejects ESC; UTF8String, BMPString and UniversalString reject
  ESC, SO, SI, SS2 and SS3 (8.23.5.3, 8.23.9, 8.23.10, ISO/IEC 10646
  clause 15); BMPString and UniversalString also reject IUCS control
  sequences (8.23.9 e, ISO/IEC 10646 16.3).
- Every assigned universal tag with a fixed form is checked under all
  rules (8.17, 8.18, 8.21, 8.22, 8.24, 8.26).

### Changed (from the pre-release API)

- `Options` / `Mode` became `DecodeOptions` / `Rules` (with `Cer`).
- `Error` is a struct with `kind()`, `offset()` and `reason()`;
  `Error::NotDer` is `ErrorKind::NotCanonical`; `Error::Empty` is
  `ErrorKind::UnexpectedEnd` at offset 0.
- `Element` borrows the input (`Element<'a>`, `Content::Primitive(&[u8])`)
  and gained `raw`.
- `encode_oid` became `Oid::from_str`; `dump_der` became `dump_bytes`.

### Removed

- `decode_hex` (not part of ASN.1).
