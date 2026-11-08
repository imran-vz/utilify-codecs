# utilify-tlv

Tag-length-value encodings in safe Rust:

- **BER-TLV** ([`ber`]) as profiled by ISO/IEC 7816-4 and EMV Book 3
  Annex B, on top of ITU-T X.690 §8.1: multi-byte tags, short and long
  definite lengths, constructed objects, `00`/`FF` padding, strict by
  default with named relaxations for each profile.
- **Fixed-size TLV** ([`fixed`]): tag fields of 0 (length-value records)
  to 32 bytes and length fields of 1 to 32 bytes, big or little endian,
  length of the value only or of the whole record (RADIUS, PPP), or a BER
  length (X.690 §8.1.3) after a fixed-size tag.

It offers a zero-copy lazy parser that works without `alloc`, a whole-input
parser into a flat tree, a linear-time writer, record readers over
`std::io`, tokio and futures-io, and `tokio-util` codecs. All of them apply
the same checks, report errors with byte offsets, never panic, never
recurse on the call stack and run in linear time with bounded memory.

## Quick start

```rust
use utilify_tlv::ber::{self, BerOptions, BerWriter, Tag};

// EMV READ RECORD response: template 70 holding the PAN (5A) and expiry (5F24).
let record = [
    0x70, 0x10,
    0x5A, 0x08, 0x47, 0x61, 0x73, 0x90, 0x01, 0x01, 0x00, 0x10,
    0x5F, 0x24, 0x03, 0x30, 0x12, 0x31,
    0x00, 0x00, // padding
];

// Whole input, checked and indexed.
let tree = ber::parse(&record, &BerOptions::EMV)?;
let template = tree.roots().next().unwrap();
let expiry = template.find(Tag::from_raw(0x5F24).unwrap()).unwrap();
assert_eq!(expiry.value(), [0x30, 0x12, 0x31]);
assert_eq!(expiry.offset(), 12);

// Lazily, without allocating: children are parsed on demand.
let template = ber::iter(&record, &BerOptions::EMV).next().unwrap()?;
let pan = template.find("5A".parse().unwrap())?.unwrap();
assert_eq!(pan.length(), 8);

// Building: lengths of constructed objects are filled in at the end.
let mut w = BerWriter::new();
w.begin(Tag::from_raw(0x70).unwrap());
w.primitive(Tag::from_raw(0x5F24).unwrap(), &[0x30, 0x12, 0x31]);
w.end()?;
assert_eq!(w.finish()?, [0x70, 0x06, 0x5F, 0x24, 0x03, 0x30, 0x12, 0x31]);
# Ok::<(), utilify_tlv::Error>(())
```

Errors carry a kind and the byte offset:

```rust
use utilify_tlv::ber::{self, BerOptions};
use utilify_tlv::ErrorKind;

let err = ber::parse(&[0x70, 0x03, 0x5A, 0x05, 0x01], &BerOptions::EMV).unwrap_err();
assert!(matches!(err.kind(), ErrorKind::TruncatedValue { length: 5, available: 1 }));
assert_eq!(err.offset(), Some(2));
assert_eq!(err.to_string(), "object has length 5 but only 1 bytes are available at offset 2");
```

## BER-TLV options and presets

| Option | `BerOptions::STRICT` (default) | `ISO_7816` | `EMV` |
|---|---|---|---|
| `padding`: skipped between top-level objects | none | `00`, `FF` | `00` |
| `padding_in_constructed`: also inside templates | no | no | yes |
| `require_minimal_tag`: numbers below 31 in one byte | yes | yes | no (EMV uses `9F02`, `BF0C`) |
| `max_tag_len` | 3 bytes | 3 | 3 |
| `max_length_bytes` (length-of-length) | 4 (`84`) | 4 | 2 |
| `emv_length_limits`: `81 xx` at most, `82 xx xx` only for 71, 72, 86 | no | no | yes |
| `allow_ff_tags`: first tag byte `FF` | no | no | yes |
| `require_minimal_length` | no (BER allows `81 05`) | no | no |
| `max_depth` | 64 | 64 | 64 |
| `max_value_len` | 16 MiB | 16 MiB | 16 MiB |
| `parse_constructed`: check and index template values | yes | yes | yes |

- **Padding.** ISO/IEC 7816-4 §5.2.2 allows `00` and `FF` before, between
  and after data objects, but a template's value is a plain concatenation
  of objects. EMV Book 3 Annex B allows `00` before, between and after
  objects, including inside templates (left by erased objects).
- **Tags.** X.690 §8.1.2.4 and ISO/IEC 7816-4 §5.2.2.1 write numbers below
  31 in one byte; EMV defines two-byte tags for some (`9F02`), so the EMV
  preset accepts them. A first subsequent tag byte with bits 7-1 all zero
  (`9F 80 ..`) is always rejected (X.690 §8.1.2.4.2 c, EMV Annex B1).
- **`FF` tags.** By default ISO/IEC 7816-4 §5.2.2.1 uses neither `00` nor
  `FF` as the first byte of a tag, so the ISO presets reject an `FF` tag
  wherever it is not consumed as padding (inside templates too). The
  standard permits `FF` tags when the data-coding byte says so; configure
  that as `BerOptions::ISO_7816.allow_ff_tags(true).padding(Padding::Zero)`
  (with `allow_ff_tags` alone, a top-level `FF` is still skipped as
  padding). EMV and generic BER allow private constructed tags such as
  `FF01`.
- **EMV length fields** (Annex B2): one or two bytes (`81 xx` at most);
  three bytes (`82 xx xx`) only for tags `71`, `72` and `86`.
- **Reserved tags.** Universal tag 0 (`00`, `20`) is reserved for the
  encoding rules (X.680 §8.6); `00 00` is the end-of-contents marker of
  indefinite lengths (X.690 §8.1.5). Such a tag is an error unless the
  byte is consumed as padding.
- **Lengths.** The indefinite length `80` is always rejected by the
  parsers: ISO/IEC 7816-4 and EMV use definite lengths only
  (`ber::decode_length` reports it as `Length::Indefinite`). Non-minimal long forms are BER
  and accepted unless `require_minimal_length` is set (DER-style).
  X.690 §8.1.3.5 allows up to 126 subsequent length bytes (`FE`); the
  presets stop at 4 (ISO/IEC 7816-4) or 2 (EMV), and
  `max_length_bytes(ber::MAX_LENGTH_BYTES)` accepts every long form.
  Lengths are `u64`, so beyond 8 subsequent bytes the extra leading bytes
  must be zero (otherwise `LengthOverflow`).

## Fixed-size TLV

```rust
use utilify_tlv::fixed::{self, Endian, FixedOptions, LengthEncoding};

// 2-byte little-endian tag, 2-byte length.
let opts = FixedOptions::new(2, 2).endian(Endian::Little);
let bytes = fixed::encode([(0x0102, &b"hi"[..])], &opts)?;
assert_eq!(bytes, [0x02, 0x01, 0x02, 0x00, b'h', b'i']);
let rec = fixed::iter(&bytes, &opts).next().unwrap()?;
assert_eq!((rec.tag(), rec.value()), (0x0102, &b"hi"[..]));

// RADIUS attributes (RFC 2865 §5): the length counts type and length.
let radius = FixedOptions::new(1, 1).length_includes_header(true);
let attrs = fixed::parse(&[0x01, 0x06, b'n', b'e', b'm', b'o'], &radius)?;
assert_eq!(attrs[0].value(), b"nemo");

// 2-byte tag, then a BER length of up to 4 subsequent bytes (`81`..`84`).
let mixed = FixedOptions::new(2, 4).length_encoding(LengthEncoding::Ber);
assert_eq!(&*fixed::encode_header(0x0102, 300, &mixed)?, [0x01, 0x02, 0x82, 0x01, 0x2C]);

// Length-value records: no tag field (every tag is 0).
let lv = fixed::parse(&[0x02, b'h', b'i'], &FixedOptions::new(0, 1))?;
assert_eq!((lv[0].tag(), lv[0].value()), (0, &b"hi"[..]));
# Ok::<(), utilify_tlv::Error>(())
```

- **Field widths.** `tag_size` is 0 to 32 bytes and `length_size` 1 to 32
  (`fixed::MAX_FIELD_SIZE`). Tags and lengths are `u64`: in a field wider
  than 8 bytes the extra most-significant bytes must be zero (leading
  bytes in big endian, trailing in little endian), otherwise decoding
  fails with `ErrorKind::TagOverflow` or `ErrorKind::LengthOverflow`;
  encoders write them as zeros.
- **BER length** (`LengthEncoding::Ber`): the definite form of X.690
  §8.1.3 / ISO/IEC 7816-4 §5.2.2.2, with `length_size` as the largest
  number of subsequent bytes (1 to 126, `ber::MAX_LENGTH_BYTES`). `80` (indefinite) is `IndefiniteLength`, `FF`
  and longer fields `InvalidLength`; non-minimal forms are accepted unless
  `require_minimal_length` is set; encoders write the minimal form. The
  byte order applies to the tag only, and `length_includes_header` is not
  available with it.

A single BER length field can be decoded and encoded on its own. The
indefinite form is reported as a value, so the caller decides:

```rust
use utilify_tlv::ber::{self, BerOptions, Length};

assert_eq!(ber::decode_length(&[0x81, 0xC9], &BerOptions::STRICT)?, (Length::Definite(201), 2));
assert_eq!(ber::decode_length(&[0x80], &BerOptions::STRICT)?, (Length::Indefinite, 1));
assert!(ber::decode_length(&[0xFF], &BerOptions::STRICT).is_err()); // reserved
assert_eq!(&*Length::Definite(201).to_bytes(), [0x81, 0xC9]);
# Ok::<(), utilify_tlv::Error>(())
```

## Streams and integrations

Readers return one top-level record at a time as an owned
[`ber::Record`] / [`fixed::Record`], with the checks of the slice parser
and stream offsets in errors. They never read past the record they return,
buffer values as they arrive (never more than `max_value_len`), and resume
after `WouldBlock` or a cancelled async call.

```rust
# #[cfg(feature = "std")]
# fn main() -> Result<(), utilify_tlv::Error> {
use utilify_tlv::ber::{BerOptions, Tag};
use utilify_tlv::io::{BerReader, write_ber};

let mut stream = Vec::new();
write_ber(&mut stream, Tag::from_raw(0x9F36).unwrap(), &[0x00, 0x01], &BerOptions::EMV)?;
for record in BerReader::new(&stream[..], &BerOptions::EMV) {
    let record = record?;
    assert_eq!((record.tag.to_string().as_str(), record.offset), ("9F36", 0));
}
# Ok(())
# }
# #[cfg(not(feature = "std"))]
# fn main() {} // `io` needs the `std` feature
```

The async readers mirror the sync ones name for name
(`utilify_tlv::tokio::BerReader`, `utilify_tlv::futures_io::BerReader`):

```rust,ignore
let mut reader = utilify_tlv::tokio::BerReader::new(socket, &BerOptions::EMV);
while let Some(record) = reader.read_record().await? { /* ... */ }
```

`tokio-util` codecs (values are split off the read buffer without copying):

```rust,ignore
use tokio_util::codec::FramedRead;
use utilify_tlv::codec::BerCodec;

let mut records = FramedRead::new(socket, BerCodec::new(&BerOptions::EMV));
while let Some(record) = records.next().await { let record = record?; /* Record<Bytes> */ }
```

A `Decoder`/`Encoder` call cannot yield, so `BerCodec` handles one record
per call and checks the nested objects of a constructed record in that
call; it bounds the encoded record by `max_frame_len` (default 1 MiB, a few
milliseconds of checking at worst in a release build). For larger records,
`BerCodec::frame_only(&opts)` only frames (constant work per record,
`parse_constructed(false)`) and yields the raw value bytes, to be checked
elsewhere, for example with `ber::validate(&record.to_vec(), &opts)` in
`spawn_blocking`.

With `serde`, a `Tag` serialises as `"9F02"` in human-readable formats (its
bytes otherwise) and records as `{ "tag", "value", "offset" }`. BER-TLV is
not mapped as a serde data format: it carries no field names or types.

Runnable examples: `examples/emv.rs`, `examples/stream.rs`,
`examples/codec.rs` (`--features tokio-util,tokio`) and
`examples/serde_json.rs` (`--features serde`).

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`, `io` readers and writers, `std::io::Error` conversions |
| `alloc` | via `std` | `ber::parse`/`validate`/`BerTree`, `BerWriter`, `Vec` APIs, owned records |
| `serde` | no | `Serialize`/`Deserialize` for `Tag`, `ber::Record`, `fixed::Record` |
| `tokio` | no | `tokio::{BerReader, FixedReader, write_ber, write_fixed}` |
| `futures-io` | no | `futures_io::{BerReader, FixedReader, write_ber, write_fixed}` |
| `tokio-util` | no | `codec::{BerCodec, FixedCodec}` |

Without default features the crate is `#![no_std]` and needs no allocator:
tags, lengths, options, the lazy `ber::iter` / `Tlv::children` API, the
fixed-size iterator and header encoders.

## Limits

| Limit | Default | Applies to |
|---|---|---|
| `BerOptions::max_depth` | 64 | every BER entry point (lazy, tree, validate, readers, codec) |
| `max_value_len` (both option types) | 16 MiB | every entry point, encoders included; bounds reader and codec buffers |
| `BerOptions::max_tag_len` | 3 bytes (1-4) | tag fields |
| `BerOptions::max_length_bytes` | 4 (1-126) | long-form length fields, `ber::decode_length` |
| `FixedOptions::tag_size`, `length_size` | 1, 1 (0-32, 1-32; BER length 1-126) | fixed-size fields; subsequent bytes of a fixed-size BER length |
| `BerCodec::max_frame_len` | 1 MiB | encoded size of a record decoded or encoded by `BerCodec` (`frame_only`: none) |
| `BerCodec::max_padding_run` | 64 KiB | padding skipped between records by `BerCodec` |

Readers allocate a value buffer of at most `min(declared length, max(8 KiB,
2 × bytes received))` once the header has passed the limits (so a header
alone costs at most 8 KiB, and the buffer never exceeds the declared,
limit-checked length). The codecs never reserve: the framing layer grows the
read buffer as data arrives.

Async reads and writes are cooperative: every poll does a bounded amount of
work and then yields to the executor (wakes the task and returns `Pending`,
keeping all progress): at most 128 inner reads or write attempts, about
32 Ki nested objects checked (on reads and, before anything is written, on
writes), or 2 MiB of value buffer zeroed (64 KiB at a time). Value buffers
grow by doubling; only the reallocation copies are not budgeted.

Encoders (`io`/async `write_ber`, `write_fixed`, the codecs,
`fixed::encode*`) check the options and limits first and never write output
their decoder would reject under the same options; nothing is written when
that check fails. An I/O error from the underlying writer can leave part of
a record written, as with `write_all`. `BerWriter` and `ber::encode` take no options and only guarantee a
well-formed encoding.

Parsing is iterative: a tree nested to any depth allowed by the options is
built, walked, re-encoded and dropped without recursion. Memory is linear in
the input (one tree node per object).

## Specifications

- ISO/IEC 7816-4:2005, §5.2 *BER-TLV data objects* (tag, length and value
  fields; padding bytes `00` and `FF`). Section numbers in this crate follow
  the 2005 edition; ISO/IEC 7816-4:2020 has the same rules in §6.3, §6.4 and
  §8.1 (constructed values are concatenated objects without padding).
- EMV 4.4 Book 3, Annex B *Rules for BER-TLV Data Objects* (B1 tag, B2
  length, B3 value), and Annex A data elements used in the tests.
- ITU-T X.690 (02/2021), §8.1.2 (identifier octets), §8.1.3 (length octets),
  §8.1.5 (end-of-contents); ITU-T X.680 §8.6.
- Fixed-size TLV: no single specification; the length-includes-header mode
  follows RFC 2865 §5 (RADIUS attributes) and RFC 1661 §6 (PPP options),
  the BER length mode X.690 §8.1.3 and ISO/IEC 7816-4 §5.2.2.2.

Out of scope: indefinite lengths and universal-type semantics (full BER/DER
belongs to an ASN.1 library), EMV / ISO/IEC 7816-6 tag dictionaries,
SIMPLE-TLV and COMPACT-TLV (ISO/IEC 7816-4 §5.2.1 / §8.1.1), bit-packed TLV.

## MSRV and license

MSRV 1.85 (edition 2024), for every feature combination. Licensed under
either of MIT or Apache-2.0 at your option.
