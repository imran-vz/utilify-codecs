# utilify-amf

Action Message Format (AMF 0 and AMF 3) for Rust: a value model that keeps
references, strict decoders and encoders for both versions that work on
slices, `std::io` streams, async streams and `tokio_util` codecs, a full
serde data format, AMF packets, and an extension point for externalizable
classes.

- **The specifications, strictly.** Every type marker of AMF 0 (§2, the
  AVM+ switch of §3.1, packets of §4) and AMF 3 (§1.3, §2.2, §3, including
  vectors, dictionaries and externalizable objects). Anything else is an
  [`Error`] with its byte offset: unknown or reserved markers, invalid
  UTF-8, references to entries that do not exist or have another type,
  truncated input, trailing bytes. Lenient behaviour is opt-in and named
  (`lossy_utf8`, `check_packet_lengths(false)`).
- **References are kept or resolved, never trusted.** The value model keeps
  object references (they can form cycles) and shares AMF 3 strings and
  traits (`Arc`), so a decoded value takes memory linear in its input. serde
  and JSON resolve references into copies within budgets, and reject
  cycles.
- **Bounded and linear.** Declared lengths never reserve memory; nesting
  is limited; equality, encoding (string interning by address then
  content) and JSON conversion stay linear in the size of a value however
  it shares strings and traits.
- **Stack-safe.** Decoding, encoding, dropping, cloning and comparing are
  iterative: values nested to the depth limit (1024) are fine on a
  512 KiB thread. serde recursion is limited to 64 levels (measured safe on 512 KiB in debug builds).
- **`no_std`** with `alloc`; no dependencies by default.

```rust
use utilify_amf::{amf0, amf3, DecodeOptions, Error, ErrorKind, TableKind};

// AMF 0 (§2.5): an anonymous object { name: "AMF", version: 3 }.
let bytes = b"\x03\x00\x04name\x02\x00\x03AMF\x00\x07version\x00\x40\x08\0\0\0\0\0\0\x00\x00\x09";
let value = amf0::decode(bytes)?;
assert_eq!(value.as_object().unwrap().properties[0].1, amf0::Value::from("AMF"));
assert_eq!(amf0::encode(&value)?, bytes);

// AMF 3 (§3.11): repeated strings go by reference.
let list = amf3::Value::from(vec![amf3::Value::from("x"), amf3::Value::from("x")]);
let bytes = amf3::encode(&list)?;
assert_eq!(bytes, b"\x09\x05\x01\x06\x03x\x06\x00");
assert_eq!(amf3::decode(&bytes)?, list);

// Strict errors carry the offset.
let e = amf3::decode(b"\x06\x00").unwrap_err();
assert_eq!(e.kind(), &ErrorKind::InvalidReference { table: TableKind::Amf3String, index: 0 });
assert_eq!(e.offset(), Some(1));
# Ok::<(), Error>(())
```

## serde

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};
use utilify_amf::amf3;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Point<'a> { name: &'a str, x: i32, y: i32 }

let points = [Point { name: "a", x: 1, y: 2 }, Point { name: "a", x: 3, y: 4 }];
let bytes = amf3::to_vec(&points)?;
// Sealed traits sent once, then by reference; "a" sent once.
let back: Vec<Point> = amf3::from_slice(&bytes)?; // borrows the names
assert_eq!(back, points);
# }
# Ok::<(), utilify_amf::Error>(())
```

| serde | AMF 0 | AMF 3 |
|---|---|---|
| `bool` | boolean | false / true |
| integers | number (an error unless exactly a double) | integer in −2^28..2^28, else double (an error unless exact) |
| `f32`, `f64` | number | double |
| `char`, `str` | string (long string past 65535 bytes) | string |
| bytes | strict array of numbers | `ByteArray` |
| `None`, `()`, unit struct | null | null |
| `Some(x)`, newtype struct | `x` | `x` |
| sequence, tuple | strict array | dense array |
| map (string or integer keys) | ECMA array | anonymous dynamic object |
| struct | anonymous object (typed with `struct_class_names`) | object with **sealed traits** (class name with `struct_class_names`) |
| unit variant | string | string |
| other variants | `{variant: value}` | `{variant: value}` |
| [`Date`] | date | date |
| [`amf3::Externalized`] | AVM+ externalizable object | externalizable object |

**Reserved names.** `$utilify_amf::Date` and `$utilify_amf::Externalized`
are reserved `newtype_struct` names: this crate's serialisers and
deserialisers give them the AMF date and externalizable-object treatment,
and check that the payload has the right shape (`f64` milliseconds; a
`{class_name, body}` struct), rejecting anything else before writing it.
Other formats see the ordinary payload. Do not use these names for other
types.

Deserialisation accepts every marker (numbers into any integer type when
integral and in range, dates as `f64` milliseconds or [`Date`], XML as
strings, dictionaries and arrays with an associative part as maps, AVM+
values transparently). Object references read the referenced value again
from the input (limits: `DecodeOptions::max_expanded_values`,
`max_expanded_bytes`). `from_reader` reads exactly one value. The value
types implement `Serialize` (references resolved) and `Deserialize`.

## Streams, async and codecs

```rust
# #[cfg(feature = "std")] {
use utilify_amf::{amf0, DecodeOptions, EncodeOptions};

let mut wire = Vec::new();
amf0::write_value(&mut wire, &amf0::Value::from("connect"), &EncodeOptions::DEFAULT)?;
amf0::write_value(&mut wire, &amf0::Value::Number(1.0), &EncodeOptions::DEFAULT)?;
let mut input = wire.as_slice();
assert_eq!(amf0::read_value(&mut input, &DecodeOptions::STRICT)?, Some(amf0::Value::from("connect")));
assert_eq!(amf0::read_value(&mut input, &DecodeOptions::STRICT)?, Some(amf0::Value::Number(1.0)));
assert_eq!(amf0::read_value(&mut input, &DecodeOptions::STRICT)?, None);
# }
# Ok::<(), utilify_amf::Error>(())
```

The decoders are resumable state machines: readers take exactly the bytes
of a value (wrap slow sources in a `BufReader`), memory grows only with
the bytes received, and `amf0::Codec` / `amf3::Codec`
(`tokio_util::codec`) keep a partly received value between calls, so
values arriving in many chunks decode in linear time. `decode` and
`encode` are synchronous by contract, so a codec processes one frame (one
value's encoding) per call, bounded by `max_frame_len` (default
`DEFAULT_MAX_FRAME_LEN`, 64 KiB, within `max_message_len`) and the value
limits; the encoder checks a value against the decoder's limits before
writing, so it never emits a frame its decoder would reject.
`amf0::MessageCodec` / `amf3::MessageCodec` frame the same way and yield
(or write, after checking) the raw bytes of each value, to deserialise
elsewhere.

Async I/O goes through adapters that keep all progress, so dropping a
future loses nothing: `amf0::tokio`, `amf3::tokio`, `amf0::futures_io`
and `amf3::futures_io` each have a `Reader` (`read_value`, `deserialize`;
cancel-safe) and a `Writer` (`write_value`, `serialize`, `flush`). The
encoders are resumable, so `write_value` streams through an 8 KiB buffer
(long strings and byte arrays go out in pieces). A value is validated
before its first byte is written, and the writer remembers how much of it
was accepted: after an I/O error or a dropped future, writing the same
value again completes it (like `BufWriter`); a different value, or
`flush`, fails with `ErrorKind::PartialWrite` while it is incomplete.
`Reader::read_value` builds the value as bytes arrive; `read_message`
returns one value's bytes (the value is checked as it arrives, then freed
with its reference tables in budgeted pieces, like a failed value); `deserialize` reads the bytes cooperatively and
then deserialises them in one step (serde cannot pause between visitor
calls), within `DecodeOptions::max_message_len` (64 MiB).
Every async call yields to the executor after 64 inner reads or writes
(short and interrupted ones included) or pieces of CPU work (validation,
vector conversion). `serialize` serialises into memory first (serde cannot
pause), within `EncodeOptions::max_buffered_bytes` (64 MiB), which bounds
everything serde serialisation holds: temporary buffers, probed field
names, and the reference tables the value types' `Serialize` builds.

```rust
# #[cfg(feature = "tokio")] {
# tokio_test::block_on(async {
use utilify_amf::{amf3, DecodeOptions, EncodeOptions};

let mut writer = amf3::tokio::Writer::new(Vec::new(), &EncodeOptions::DEFAULT);
writer.write_value(&amf3::Value::from("hello")).await?;
let bytes = writer.into_inner();
let mut reader = amf3::tokio::Reader::new(bytes.as_slice(), &DecodeOptions::STRICT);
assert_eq!(reader.read_value().await?, Some(amf3::Value::from("hello")));
# Ok::<(), utilify_amf::Error>(())
# }).unwrap();
# }
# Ok::<(), utilify_amf::Error>(())
```

## Externalizable classes

An externalizable object's body (AMF 3 §3.12) is written by its class.
Register an [`Externalizable`] handler that says, part by part, whether
raw bytes or an AMF 3 value follow; the decoders then read the body into
`ExternalPart`s and the encoders write it back unchanged.
[`ExternalizableRegistry::FLEX`] (used by [`DecodeOptions::FLEX`]) knows
Flex's `ArrayCollection`, `ArrayList` and `ObjectProxy`, whose body is one
value. Unregistered classes are an `ErrorKind::Externalizable` error.

## Wire-level inspection

[`wire::Reader`] reads AMF 0 or AMF 3 as it is encoded, for inspectors
and protocol analysers: an iterator of events in wire order, each with its
offset, byte range, depth and type marker. AMF 3 events keep the raw U29
headers, inline values versus references (indices unresolved, checked),
the table index each inline entry receives, traits as encoded (inline or
by reference, class name, dynamic and externalizable flags, sealed names
in order), ECMA-array counts as declared, and vector kinds with their
fixed flag. Strings borrow the input. An externalizable object without a
registered handler ends the reader with `OpaqueExternalizable` (its class
name and the rest of the input) instead of an error.

```rust
use utilify_amf::wire::{Amf0Event, Amf3Event, EventKind, Reader, TraitsRef};
use utilify_amf::DecodeOptions;

// AMF 0 ECMA array (§2.10) declaring 5 entries, holding {o: AVM+ object}.
let bytes = b"\x08\0\0\0\x05\x00\x01o\x11\x0A\x0B\x01\x03k\x04\x07\x01\x00\x00\x09";
for event in Reader::amf0(bytes, &DecodeOptions::STRICT) {
    let event = event?;
    match &event.kind {
        EventKind::Amf0(Amf0Event::EcmaArrayStart { declared_count, .. }) => assert_eq!(*declared_count, 5),
        EventKind::Amf3(Amf3Event::ObjectStart { header, traits_ref, traits, .. }) => {
            assert_eq!((event.offset, *header), (9, 0x0B));
            assert_eq!(*traits_ref, TraitsRef::Inline { index: 0 });
            assert!(traits.dynamic && traits.sealed_names.is_empty());
        }
        _ => {}
    }
}
# Ok::<(), utilify_amf::Error>(())
```

## JSON

With `serde_json` (or `utilify-js-json`), the `json` module converts with the
mapping `JSON.stringify` gives the ActionScript value: references copied
(cycles rejected), dates as ISO strings, byte arrays as arrays of numbers,
dictionary keys as `String(key)`, bounded by `ToJsonOptions`.

```rust
# #[cfg(feature = "serde_json")] {
use utilify_amf::{amf3, json};

let value = amf3::decode(b"\x09\x05\x01\x04\x01\x06\x03x")?;
assert_eq!(json::amf3_to_serde_json(&value)?, serde_json::json!([1, "x"]));
# }
# Ok::<(), utilify_amf::Error>(())
```

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `std::io` streaming (`read_value`, `write_value`, `to_writer`, `from_reader`), `std::error::Error`; implies `alloc` |
| `alloc` | via `std` | `no_std` value model, decoders, encoders and packets |
| `serde` | | the serde data format and `Serialize`/`Deserialize` for the value types |
| `serde_json` | | `json` conversions to and from `serde_json::Value` |
| `utilify-js-json` | | `json` conversions to and from `utilify_js_json::Value`, `JsonOptions`, `decode_to_json`, `encode_from_json` |
| `tokio` | | `amf0::tokio`, `amf3::tokio` |
| `futures-io` | | `amf0::futures_io`, `amf3::futures_io` |
| `tokio-util` | | `amf0::Codec`, `amf3::Codec`, `amf0::MessageCodec`, `amf3::MessageCodec`, `DEFAULT_MAX_FRAME_LEN` |

## Limits

| Limit | Default | Applies to |
|---|---|---|
| `DecodeOptions::max_depth` | 1024 | value decoders, streams, codecs, packets, `wire::Reader` |
| `DecodeOptions::serde_max_depth` | 64 | serde deserialisers |
| `EncodeOptions::serde_max_depth` | 64 | serde serialisers |
| `DecodeOptions::max_expanded_values` | 2^24 | values re-read through references (serde) |
| `DecodeOptions::max_expanded_bytes` | 128 MiB | string, byte and name bytes delivered through references (serde) |
| `DecodeOptions::max_message_len` | 64 MiB | messages buffered whole (serde `from_reader`, async `deserialize`, `read_message`) |
| `DecodeOptions::max_value_nodes` | 2^20 | decoding steps of one value (each value, element or member slot, name, externalizable part, empty ones included): bounds the work of decoding and freeing it, partial values included |
| `DecodeOptions::max_value_bytes` | 64 MiB | bytes one value retains (payloads at their declared length, a slot per value, table entries, externalizable parts and decisions), checked before they are read: bounds every value tree, partial ones included |
| `EncodeOptions::max_buffered_bytes` | 64 MiB | bytes serde serialisation holds in memory (unknown-length containers, async `serialize`) |
| `json::ToJsonOptions` | 2^24 values, 128 MiB; `serde_json` depth 128 | JSON conversion |

## Specifications

- Adobe Systems, *Action Message Format -- AMF 0* (2006): §1.3, §2.1–§2.18,
  §3.1, §4.
- Adobe Systems, *AMF 3 Specification* (January 2013): §1.3.1, §1.3.2,
  §2.2, §3.1–§3.16, §4.1.
- RFC 3629 (UTF-8).

Notes on reading them:

- AMF 0 §2.18 writes `object-type = object-marker class-name …` for typed
  objects; the marker is the typed-object-marker 0x10 (§2.1).
- AMF 0 §2.10: the ECMA array count is kept in `amf0::EcmaArray::count`
  but not used for reading; the properties end at the object-end marker.
- AMF 0 §2.9 lists anonymous objects, typed objects, strict arrays and ECMA
  arrays as referenceable; dates are not.
- AMF 3 tables are shared by all AVM+ values in one AMF 0 value (one
  message, AMF 3 §4.1). Each header and message value of an AMF packet has
  its own tables.
- An AMF 3 object reference must point to an earlier object-table entry
  read with the same marker (a date reference to a date, …); otherwise
  `ErrorKind::ReferenceTypeMismatch`. The encoder repeats the marker.
- `U29O-traits-ext` (§3.12) carries only a class name, so the encoder
  rejects externalizable traits that are dynamic or have sealed names, and
  externalizable objects with dynamic members.
- AMF packets: the version must be 0 or 3; header and message lengths must
  match their values unless `0xFFFFFFFF` (unknown).

Out of scope: RTMP and Flex messaging (protocols on top of AMF; the
externalizable registry is the hook for Flex message classes).

## Testing

Specification vectors for every type, header form and error offset;
property tests (round trips, serde round trips, no panics, streaming and
codec decoding in any chunking agreeing with slices); regression tests
for linear time and bounded memory; deep-nesting tests on a 512 KiB
stack; cargo-fuzz targets for the decoders, serde, streams and packets.
There is no public AMF conformance suite.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.

[`Error`]: https://docs.rs/utilify-amf/latest/utilify_amf/struct.Error.html
[`Date`]: https://docs.rs/utilify-amf/latest/utilify_amf/struct.Date.html
[`amf3::Externalized`]: https://docs.rs/utilify-amf/latest/utilify_amf/amf3/struct.Externalized.html
[`Externalizable`]: https://docs.rs/utilify-amf/latest/utilify_amf/trait.Externalizable.html
[`ExternalizableRegistry::FLEX`]: https://docs.rs/utilify-amf/latest/utilify_amf/struct.ExternalizableRegistry.html#associatedconstant.FLEX
[`DecodeOptions::FLEX`]: https://docs.rs/utilify-amf/latest/utilify_amf/struct.DecodeOptions.html#associatedconstant.FLEX
