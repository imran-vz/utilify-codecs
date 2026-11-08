# utilify-asn1

ASN.1 encoding rules for Rust: **BER, CER and DER** as specified by
**ITU-T X.690 (02/2021)**, for the universal types of **ITU-T X.680
(02/2021)**. It has validating readers (borrowing, pull, `std::io`
streaming, tokio and futures-io async), an encoder for all three rule sets,
typed universal values, a serde data format, a tokio-util TLV codec and a
text dump. Built for Utilify, usable anywhere.

- Never panics on input, never recurses on the call stack, and bounds
  every resource with a finite limit (see [Limits](#limits)).
- Every check is made under the selected rules, cites its X.690 clause in
  the error, and is the same in every reader.
- `no_std` + `alloc`; no dependencies beyond the optional integrations;
  no `unsafe`.

## Quick start

```rust
# #[cfg(feature = "std")] {
use utilify_asn1::{parse, DecodeOptions, EncodeOptions, Encoder, Value};

// X.690 8.9.3: SEQUENCE { name IA5String "Smith", ok BOOLEAN TRUE }
let mut enc = Encoder::new(EncodeOptions::der());
enc.sequence(|e| {
    e.ia5_string("Smith")?;
    e.boolean(true)
})?;
let der = enc.finish()?;
assert_eq!(der, b"\x30\x0a\x16\x05Smith\x01\x01\xff");

let seq = parse(&der, &DecodeOptions::der())?;
assert_eq!(seq.children()[1].value(), Some(Value::Boolean(true)));
# }
# Ok::<(), utilify_asn1::Error>(())
```

## API

| Item | What |
|---|---|
| `Reader<'a>` | pull reader over a slice: `Event::Start` / `Primitive` / `End`, borrowing the input; `peek`, `skip`, `read_raw`, `read_element` |
| `parse`, `parse_all`, `parse_prefix` | slice to `Element<'a>` tree (built iteratively); `Element::value`, `walk`, `to_vec`, `raw` |
| `StreamReader<R: Read>`, `read_element` | the same events from any `std::io::Read` in bounded memory; long contents arrive in `Chunk`s |
| `tokio::StreamReader`, `futures::StreamReader` | async mirrors, same names, options and limits |
| `codec::ElementCodec` | `tokio_util::codec` `Decoder` / `Encoder` framing complete elements |
| `Encoder` | writes BER (definite or indefinite), CER or DER: typed writers, `sequence` / `set` / `set_of` / `explicit` / `implicit`, `begin` / `end`, `raw` |
| `Value`, `Integer`, `BitString`, `Oid`, `Real`, `CharString`, `StringType`, `Time`, `TimeFields` | typed universal values, borrowed when decoded, owned when built |
| `serde::{to_vec, from_slice, from_reader, to_writer, …}` | serde data format (mapping in the module docs) |
| `dump`, `dump_to`, `dump_bytes`, `DumpOptions` | the text dump |
| `RawWalker`, `RawElement`, `is_element_sequence` | lenient structural walk (no content checks) for tools that render encodings themselves; encapsulation test |
| `Error`, `ErrorKind` | one error type: `kind()`, `offset()`, `reason()` |

### Streaming

```rust
# #[cfg(feature = "std")] {
use utilify_asn1::{DecodeOptions, Event, StreamReader};
// A BER stream with an indefinite length: SEQUENCE { INTEGER 5 }.
let input: &[u8] = &[0x30, 0x80, 0x02, 0x01, 0x05, 0x00, 0x00];
let mut r = StreamReader::new(input, &DecodeOptions::ber());
while let Some(event) = r.next()? {
    if let Event::Primitive(h, contents) = event {
        println!("{} at {}: {contents:02x?}", h.tag, h.offset);
    }
}
# }
# Ok::<(), utilify_asn1::Error>(())
```

### serde

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};
use utilify_asn1::serde::{from_slice, to_vec, Explicit};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Record<'a> {
    name: &'a str,                      // UTF8String
    version: Explicit<Option<u8>, 0>,   // [0] EXPLICIT INTEGER OPTIONAL
    ok: bool,                           // BOOLEAN
}
let r = Record { name: "Smith", version: Explicit(None), ok: true };
let der = to_vec(&r)?;
assert_eq!(der, b"\x30\x0a\x0c\x05Smith\x01\x01\xff");
assert_eq!(from_slice::<Record>(&der)?, r);
# }
# Ok::<(), utilify_asn1::Error>(())
```

### Dump

```rust
# #[cfg(feature = "std")] {
use utilify_asn1::{dump_bytes, DecodeOptions, DumpOptions};
let text = dump_bytes(b"\x30\x0a\x16\x05Smith\x01\x01\xff", &DecodeOptions::der(), &DumpOptions::default())?;
assert_eq!(text, "     0: SEQUENCE (2 elements)\n     2:   IA5String 'Smith'\n     9:   BOOLEAN TRUE\n");
# }
# Ok::<(), utilify_asn1::Error>(())
```

One line per element: offset (optional), two-space indent per level, the tag
name, then the value: decimal integers up to 16 bytes, hex for longer ones
and for byte strings (cut at `max_bytes`), dotted OIDs with their name from
an RFC-derived table, quoted and escaped strings, times with their parsed
form (a GeneralizedTime fraction belongs to the last field present, X.680
46.3), REAL as its contents octets. OID arcs above 1024 bits are shown in
hex (`Arc::Hex`) so that every conversion stays linear.

### Raw structure

`RawWalker` yields every element in order with its offset, depth, raw
identifier octets, class, constructed bit, tag number, header length,
length (definite or indefinite) and contents range. It checks only what
delimits elements (X.690 8.1): truncation, contents past the end of the
input or the parent, the reserved `0xFF` length octet, an indefinite
primitive, a missing end-of-contents and `max_depth`. A BOOLEAN of three
octets, a non-minimal INTEGER, a padded OID or tag number are just bytes;
use `Reader` or `parse` to validate. `RawElement::encapsulated` tests
whether primitive contents (after a BIT STRING's zero unused-bits octet)
are themselves a complete sequence of elements and walks them with offsets
in the outer input; `is_element_sequence` does the same test on any bytes.
`Oid::subidentifiers` gives OID contents as encoded, without the X.690
8.19.4 split of the first subidentifier.

```rust
# #[cfg(feature = "alloc")] {
use utilify_asn1::{Length, RawWalker};
// OCTET STRING { INTEGER 00 05 }: the INTEGER is not minimal (8.3.2).
let ber = [0x04, 0x04, 0x02, 0x02, 0x00, 0x05];
for e in RawWalker::new(&ber).max_depth(32) {
    let e = e?;
    println!("{:>4} {:indent$}{:02x?} {:?} {:?}", e.offset, "", e.identifier, e.length, e.contents, indent = e.depth * 2);
    if let Some(inner) = e.encapsulated() {
        let inner: Vec<_> = inner.collect::<Result<_, _>>()?;
        assert_eq!((inner[0].offset, inner[0].depth), (2, 1));
        assert_eq!(inner[0].length, Length::Definite(2));
    }
}
# }
# Ok::<(), utilify_asn1::Error>(())
```

## Features

| Feature | Default | Effect |
|---|---|---|
| `std` | yes | `std::io` streaming (`StreamReader`, `read_element`, `IoOutput`), `From<Error> for std::io::Error` |
| `alloc` | via `std` | readers, tree, values, encoder, dump; without it only `Tag`, `Length`, `Header::decode`, `Rules` and `Error` |
| `serde` | no | the serde data format |
| `tokio` | no | `tokio::StreamReader` (`next`, `read_element`; cancel-safe) |
| `futures-io` | no | `futures::StreamReader` (`next`, `read_element`; cancel-safe) |
| `tokio-util` | no | `codec::ElementCodec` |
| `bytes` | no | `Output` for `bytes::BytesMut` |

There is no `serde_json` feature: the standard JSON mapping of ASN.1 (JER,
X.697) needs the schema. See `DESIGN.md`.

## The rules

| Rule (X.690) | BER | CER | DER |
|---|---|---|---|
| Indefinite length (8.1.3.6) | accepted | required for constructed (9.1) | rejected (10.1) |
| Long-form length with extra octets (8.1.3.5 note 2) | accepted | rejected (9.1) | rejected (10.1) |
| Constructed BIT STRING / OCTET STRING / character strings (8.6.3, 8.7.3, 8.23) | accepted, segments must carry the right tag | only above 1000 octets, as 1000-octet primitive fragments (9.2) | rejected (10.2) |
| BOOLEAN TRUE other than `FF` (8.2.2) | accepted | rejected (11.1) | rejected (11.1) |
| REAL other than base 2 with odd mantissa, F = 0 and minimal exponent and mantissa octets, or decimal other than the 11.3.2 NR3 form | accepted | rejected (11.3) | rejected (11.3) |
| Non-zero unused bits in BIT STRING (8.6.2) | accepted | rejected (11.2.1) | rejected (11.2.1) |
| SET components in neither tag order nor encoding order, or out of encoding order when a tag repeats (see below) | accepted | rejected (9.3, 11.6) | rejected (10.3, 11.6) |
| UTCTime / GeneralizedTime not `Z`, seconds missing, fraction trailing zero (11.7, 11.8) | accepted | rejected | rejected |
| UTCTime / GeneralizedTime not in the X.680 46 / 47 syntax, or a field out of range (UTCTime seconds 00–59, X.680 47.3) | rejected; accepted with `allow_invalid_strings` | rejected | rejected |
| Character-string contents outside the type's repertoire, ESC in IA5String (8.23.5.3), ESC, SO, SI, SS2 or SS3 in UTF8String, BMPString or UniversalString (8.23.9, 8.23.10, ISO/IEC 10646 clause 15), an IUCS control sequence `CSI Ps... SP m` in BMPString or UniversalString (8.23.9 e, ISO/IEC 10646 16.3); checked over the concatenated segments of a constructed string | rejected; accepted (`Value::InvalidString`) with `allow_invalid_strings` | rejected | rejected |
| Non-empty TeletexString, VideotexString, GraphicString, GeneralString, ObjectDescriptor (not interpreted, see below) | accepted | rejected unless `allow_unvalidated_strings` | rejected unless `allow_unvalidated_strings` |

Always rejected: REAL zero other than empty contents (plus zero, 8.5.2) or
the special value `43` (minus zero, 8.5.3), decimal REAL not in the ISO 6093
form, including a zero exponent without `+` (ISO 6093 8.3); non-minimal
INTEGER (8.3.2); padded OID subidentifiers (8.19.2); high tag form for
numbers below 31 (8.1.2.2); the `0xFF` length octet (8.1.3.5 c); the wrong
primitive/constructed form for any assigned universal type with a fixed
form (including EXTERNAL, EMBEDDED PDV, CHARACTER STRING, TIME, DATE,
TIME-OF-DAY, DATE-TIME, DURATION, OID-IRI and RELATIVE-OID-IRI, whose
contents are otherwise not interpreted); BOOLEAN length; NULL contents;
the BIT STRING unused-bits count; unused bits in a non-final BIT STRING
segment at any nesting level (8.6.4); malformed or reserved REAL forms
(8.5); end-of-contents outside an indefinite length (8.1.5).

### Out of scope

Some canonical rules cannot be checked exactly without the ASN.1 schema
or an ISO 2022 interpreter, which this crate does not have:

- **SET versus SET OF ordering.** A SET is ordered by its components'
  tags (10.3, 9.3, X.680 8.6: universal, application, context-specific,
  private, then by number; in DER an untagged CHOICE component sorts by the
  tag of the alternative encoded, in CER by the smallest tag of the
  CHOICE), a SET OF by the components' complete encodings (11.6), and the
  two orders can differ. The decoder accepts a SET whose components satisfy
  either order; when two components share a tag only a SET OF is possible
  and the encoding order is required. The encoder's `set` sorts by the
  encoded tags and `set_of` by encodings.
- **ISO 2022 strings.** TeletexString, VideotexString, GraphicString,
  GeneralString and ObjectDescriptor hold ISO/IEC 2022 byte streams whose
  escape sequences select registered character sets (8.23.5), and 11.4
  restricts those escape sequences. The crate does not interpret ISO 2022,
  so CER and DER reject non-empty values of these types unless
  `DecodeOptions::allow_unvalidated_strings` is set. BER always accepts
  them. They are shown as ISO 8859-1. `StringType::checks_contents`
  reports which types are validated.
- **DEFAULT values** (11.5) and **named-bit-list trailing zeros** (11.2.2)
  depend on the schema.
- The contents of **TIME, DATE, TIME-OF-DAY, DATE-TIME, DURATION, OID-IRI,
  RELATIVE-OID-IRI** are exposed as octets; the X.680 clause 38 syntax of
  TIME depends on property settings from the schema.
- PER, XER, OER and JER are other Recommendations.

## Limits

| `DecodeOptions` | Default | Bounds |
|---|---|---|
| `max_depth` | 100 | nesting in every decoder (frame stack, encapsulation, serde recursion) |
| `max_buffered_len` | 1 MiB | streaming readers: primitives delivered whole or validated, and SET components retained for the order check (memory ≈ 2 × this) |
| REAL and time contents | 64 KiB | REAL, UTCTime and GeneralizedTime are checked in one pass, so their contents are limited; all other contents are validated incrementally, at most 64 KiB per decoder step (async readers yield in between) |
| serde `Oid` / `Time` contents | 64 KiB | the serializer validates and stages these until their payload is complete |
| `RawWalker::max_depth` | 100 | nesting in the lenient walker (one frame per open element; the end of an indefinite length is found by a forward scan that visits each byte once) |
| `max_element_len` | 16 MiB | `read_element`, `StreamReader::read_element` (sync and async), `ElementCodec` frames (decoding and encoding), `serde::from_reader` |

`EncodeOptions::max_depth` (100) bounds the encoder and serializer, and
`EncodeOptions::max_buffered_len` (16 MiB) the bytes it holds for elements
whose length must come first (DER and definite BER constructed elements,
sorted SETs); primitives and CER structure stream to the output. Slice
decoding is linear in the input and needs no length limit. Dropping an
`Element` tree recurses once per level; the default depth fits a 512 KiB
stack.

## MSRV and licence

Rust 1.85 for the library with every feature combination. Licensed under
either of MIT or Apache-2.0 at your option.
