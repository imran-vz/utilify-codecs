# utilify-msgpack

[MessagePack], the whole specification: every format, extension types and
the timestamp extension, an encoder that writes each object in its smallest
form, and a strict decoder with positioned errors. It works with serde
(borrowing strings and binaries from the input), reads and writes streams
over `std::io`, tokio and futures-io, and has a `tokio-util` codec. JSON
conversion is optional. `no_std` + `alloc` is supported. Every decoder is
iterative or depth-limited and keeps memory bounded, so untrusted input
cannot overflow a 512 KiB stack or make it allocate ahead of the data.

```rust
use utilify_msgpack::{decode, encode, DecodeErrorKind, Timestamp, Value};

// The data model: every spec type, including ext and timestamp.
let v = decode(&[0x93, 0xc4, 0x02, 0xca, 0xfe, 0xd6, 0xff, 0x5a, 0x4a, 0xf6, 0xa5, 0x01])?;
assert_eq!(v.as_array().unwrap()[1], Value::Timestamp(Timestamp::from_seconds(1514862245)));
assert_eq!(encode(&v)?.len(), 12); // smallest forms throughout

// Strict decoding with byte offsets.
let e = decode(&[0x92, 0x01, 0xc1]).unwrap_err();
assert_eq!((e.kind(), e.offset()), (DecodeErrorKind::ReservedMarker, Some(2)));
# Ok::<(), Box<dyn std::error::Error>>(())
```

With serde (feature `serde`):

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};
use utilify_msgpack::{from_slice, to_vec, to_vec_with, EncodeOptions};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Event<'a> { name: &'a str, tags: Vec<u8>, at: utilify_msgpack::Timestamp }

let e = Event { name: "boot", tags: vec![1, 2], at: utilify_msgpack::Timestamp::from_seconds(9) };
let bytes = to_vec(&e).unwrap(); // a map keyed by field name
assert_eq!(from_slice::<Event>(&bytes).unwrap(), e); // `name` borrows from `bytes`
let compact = to_vec_with(&e, &EncodeOptions::COMPACT).unwrap(); // an array of fields
assert_eq!(from_slice::<Event>(&compact).unwrap(), e);
assert!(compact.len() < bytes.len());
# }
```

## Specification

The [MessagePack specification] (`spec.md`, last modified 2017-08-09), in
full:

| Section | Where |
|---|---|
| Type system, Limitation | [`Value`], [`Integer`], [`Str`], [`Map`], [`EncodeErrorKind::TooLong`] |
| Extension types | [`Extension`], [`ExtensionType`], [`Ext`], [`ext`] |
| Formats (nil, bool, int, float, str, bin, array, map, ext) | [`decode`], [`encode`], [`Serializer`], [`Deserializer`]; each format by name: [`Format`], [`TokenReader`], [`TokenWriter`] |
| Timestamp extension type (32/64/96, nanosecond limit) | [`Timestamp`] |
| Serialization: smallest format | [`encode`], [`FloatFormat`], [`Token::smallest_format`]; larger formats the spec also allows: [`TokenWriter::write_as`] |
| Deserialization: format to type | [`decode`], [`DecodeOptions`] |
| Profile (application subsets) | the JSON conversions (features `serde_json`, `utilify-js-json`) |

Choices the spec leaves to implementations:

| Question | This crate |
|---|---|
| Invalid UTF-8 in a String | error ([`DecodeErrorKind::InvalidUtf8`]); [`DecodeOptions::allow_invalid_utf8`] keeps the bytes ([`Str`] holds raw bytes). The encoder refuses them too unless [`EncodeOptions::allow_invalid_utf8`] |
| Extension type -1 with a length other than 4, 8, 12, or nanoseconds above 999999999 | error; [`DecodeOptions::timestamps`]`(false)` keeps every type -1 as an [`Extension`]. The encoder refuses them too unless [`EncodeOptions::timestamps`]`(false)` |
| Float 32 or 64 | float 32 when the double survives the round trip bit for bit (NaN payloads and `-0.0` included); [`FloatFormat::Float64`] always uses float 64 |
| Map keys | any type, wire order, duplicates kept |
| Nesting | [`DEFAULT_MAX_DEPTH`] (1024) levels, configurable |
| Streams of objects | objects concatenated with no framing, read one at a time |

## Features

| Feature | Default | Gives |
|---|---|---|
| `std` | yes | `std::io` readers and writers ([`decode_from_reader`], [`ValueReader`], [`Output`] for every `io::Write`), `SystemTime` conversions; implies `alloc` |
| `alloc` | via `std` | `no_std` + `alloc`: the value type, decoder, encoder and serde format (without readers and writers). Without `alloc` only [`Timestamp`] is available. |
| `serde` | no | [`to_vec`], [`to_writer`], [`from_slice`], [`from_reader`], [`Serializer`], [`Deserializer`], [`to_value`] / [`from_value`], `Serialize` / `Deserialize` for the value types, [`Ext`] |
| `serde_json` | no | [`to_serde_json`] / [`from_serde_json`], `TryFrom` / `From` with `serde_json::Value` |
| `utilify-js-json` | no | [`to_json`] / [`from_json`] with the ECMAScript JSON of [`utilify-js-json`], [`json_to_msgpack`] / [`msgpack_to_json`] |
| `tokio` | no | [`tokio`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/tokio/): async mirrors over `tokio::io` |
| `futures-io` | no | [`futures_io`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/futures_io/): the same over `futures_io` |
| `tokio-util` | no | [`codec`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/codec/): `Encoder` / `Decoder` for MessagePack streams |

## Streams

```rust
# #[cfg(feature = "std")] {
use utilify_msgpack::{encode_to_writer, Value, ValueReader};

let mut out = Vec::new();
encode_to_writer(&mut out, &Value::from("a")).unwrap();
encode_to_writer(&mut out, &Value::from(2)).unwrap();
let values: Vec<Value> = ValueReader::new(&out[..]).collect::<Result<_, _>>().unwrap();
assert_eq!(values, [Value::from("a"), Value::from(2)]);
# }
```

Readers consume exactly the bytes of each object (no read-ahead), so a
stream can be handed on between objects; wrap unbuffered readers in a
`BufReader`. The async modules mirror these names (`decode_from_reader`,
`encode_to_writer`, `ValueReader`, `from_reader`, `to_writer`) with the
same options and limits, spawn no tasks, and yield after a bounded amount
of work per poll (framing, decoding into `Value`, validation and encoding
are all budgeted; only caller-typed serde deserialization in
`ValueReader::read` / `from_reader` runs in one step, bounded by
`max_message_len`, with `ValueReader::read_message` as the frame-only
alternative). `ValueReader` and `ValueWriter` keep their progress
across dropped futures (cancel-safe: call again to continue the same
object); the free functions document that they are not cancel-safe:

```rust
# #[cfg(feature = "tokio")]
# tokio_test::block_on(async {
let mut out = Vec::new();
utilify_msgpack::tokio::encode_to_writer(&mut out, &true.into()).await.unwrap();
let v = utilify_msgpack::tokio::decode_from_reader(&mut &out[..]).await.unwrap();
assert_eq!(v, true.into());
# });
```

The codecs (feature `tokio-util`) split a byte stream into objects, one
whole frame per `decode` / `encode` call, with frames limited to
`codec::DEFAULT_MAX_FRAME_LEN` (64 KiB, about a millisecond of work) by
default. Their encoders check each frame against the decoder's settings
first, so they never emit a frame their decoder rejects. `MessageCodec`
passes raw message bytes (frame only); `SerdeCodec` runs the caller's serde
code in the call, unbounded by the codec:

```rust
# #[cfg(feature = "tokio-util")] {
use tokio_util::codec::Decoder;
let mut codec = utilify_msgpack::codec::ValueCodec::new();
let mut buf = bytes::BytesMut::from(&[0x01, 0x92][..]);
assert_eq!(codec.decode(&mut buf).unwrap(), Some(1.into()));
assert_eq!(codec.decode(&mut buf).unwrap(), None); // waiting for the array
# }
```

## Wire-level tokens

[`decode`] and [`encode`] work with values, which do not say how an
object was written. [`TokenReader`] reads a slice one object header at a
time and reports its [`Format`] (`uint 64` or positive fixint, `fixext 4`
or `ext 8`, `array 16` or fixarray) with a [`Token`]: the scalar, the
borrowed str / bin / ext payload, or an array or map length whose
elements follow as further tokens. It checks exactly what [`decode`]
checks, with the same [`DecodeOptions`], error kinds and offsets, and
allocates only a counter per open container (at most `max_depth`).

[`TokenWriter`] writes tokens in their smallest format
([`TokenWriter::write`], the same bytes as [`encode`]) or in a format the
caller names ([`TokenWriter::write_as`]): the spec allows any format whose
range holds the value, so 5 may be written as `int 64` and a 4-byte
extension as `ext 8`. A format that cannot hold the token is
[`EncodeErrorKind::UnsuitableFormat`] and writes nothing. The writer
applies the [`EncodeOptions`] UTF-8 and timestamp checks, limits nesting
to [`DEFAULT_MAX_DEPTH`] (`TokenWriter::max_depth`), and counts the
elements each header promises ([`TokenWriter::finish`] refuses to stop
inside a container), so its output always decodes.

```rust
use utilify_msgpack::{Format, Token, TokenReader, TokenWriter};

let mut w = TokenWriter::new(Vec::new());
w.write_as(Format::Array16, Token::Array(2))?;
w.write_as(Format::Int64, Token::Integer(5.into()))?;
w.write_as(Format::Ext8, Token::Ext { type_id: 7, data: &[1, 2, 3, 4] })?;
let bytes = w.finish()?;

let formats: Vec<Format> = TokenReader::new(&bytes)
    .map(|t| t.map(|(format, _)| format))
    .collect::<Result<_, _>>()?;
assert_eq!(formats, [Format::Array16, Format::Int64, Format::Ext8]);
assert_eq!(utilify_msgpack::decode(&bytes)?, utilify_msgpack::decode(&[0x92, 5, 0xd6, 7, 1, 2, 3, 4])?);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Serde

| serde | MessagePack |
|---|---|
| integers, `f32`, `f64` | smallest int; float 32, or the smallest exact float for `f64` |
| `str`, `char` / bytes | str / bin |
| `None`, `()`, unit structs | nil |
| sequences, tuples / maps | array / map (unknown lengths are buffered to write the smallest header) |
| structs | map of field names ([`StructRepr::Map`], default) or array of fields ([`StructRepr::Array`]) |
| unit variants | name ([`VariantRepr::Name`], default) or index ([`VariantRepr::Index`]) |
| other variants | a one-pair map `{variant: content}` |
| [`Extension`], [`Ext<T>`][`Ext`], [`Timestamp`] | ext; timestamp ext -1 (other formats see `(type, data)`, `data` as bytes or a `u8` sequence of known length, and `(seconds, nanoseconds)`) |

The deserializer accepts both struct forms, names and indexes. Names
starting with `$utilify_msgpack::` are reserved for the crate's private
serde protocols; the serializer rejects a wrong payload shape before
writing (only a `Serialize` impl that sends more tuple elements than it
declared is caught after the extension was written). Strings and
binaries are borrowed (`&'de str`, `&'de [u8]`, `Cow`). Extensions reach
self-describing visitors as a newtype struct wrapping `(type, data)`.
Application extension types implement [`ExtensionType`]:

```rust
# #[cfg(feature = "serde")] {
use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload};

struct Version(u16);
impl ExtensionType for Version {
    const TYPE_ID: i8 = 1;
    fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
        out.write(&self.0.to_be_bytes())
    }
    fn from_payload(d: &[u8]) -> Result<Self, ExtensionError> {
        Ok(Version(u16::from_be_bytes(d.try_into().map_err(|_| ExtensionError::new("2 bytes"))?)))
    }
}
let bytes = utilify_msgpack::to_vec(&Ext(Version(2))).unwrap();
assert_eq!(bytes, [0xd5, 1, 0, 2]);
assert_eq!(utilify_msgpack::from_slice::<Ext<Version>>(&bytes).unwrap().0 .0, 2);
# }
```

## Limits

| Limit | Default | Applies to |
|---|---|---|
| [`DecodeOptions::max_depth`] | [`DEFAULT_MAX_DEPTH`] = 1024 | the iterative decoders: [`decode`], readers, async, codecs, [`Value`] and ignored content through serde |
| [`DecodeOptions::max_recursion`] | [`DEFAULT_MAX_RECURSION`] = 128 | levels the serde [`Deserializer`] visits recursively (serde visitors use a few KiB of stack per level in debug builds); also the `Value` serde guards |
| [`DecodeOptions::max_message_len`] | [`DEFAULT_MAX_MESSAGE_LEN`] = 16 MiB | each object read from a stream: header ends, payloads and one byte per pending object are checked against it before any further byte is read |
| `TokenWriter::max_depth` | [`DEFAULT_MAX_DEPTH`] = 1024 | arrays and maps open at once in a [`TokenWriter`] ([`TokenReader`] uses [`DecodeOptions::max_depth`]) |
| [`EncodeOptions::max_message_len`] | 16 MiB | bytes serde serialization holds in memory: all staging buffers of unknown-length sequences and maps together, reserved payloads (extension data, staged until complete), and for the async serde writers (serde is synchronous) the whole encoding; refused before allocating. `Value` writers stream through an 8 KiB buffer |
| `codec::DEFAULT_MAX_FRAME_LEN` | 64 KiB | the codecs' frame limit (both directions) unless given options |
| [`SERDE_JSON_MAX_DEPTH`] | 128 | actual nesting of the `serde_json::Value`s [`to_serde_json`] builds, generated containers and extension-hook results included (serde_json drops and prints recursively); owned or rejected serde_json trees are dismantled iteratively |
| [`ToJsonOptions::max_key_text`] | [`DEFAULT_MAX_KEY_TEXT`] = 16 Mi units | stringified map keys per JSON conversion |

Async readers and writers yield to the executor after a bounded number of
operations per poll, even on always-ready I/O. The encoder checks a value
(lengths, UTF-8, timestamps) before writing anything, so it never writes
bytes the decoder with the matching options would reject; `encode_into`
leaves the caller's buffer as it was on error.

Declared lengths are never trusted for allocation: arrays and maps grow as
items decode, strings and binaries are copied (or borrowed) once present,
and stream buffers grow in steps of at most 64 KiB as bytes arrive. Drop,
clone, comparison, hashing, `Debug`, encoding and both JSON conversions
of [`Value`] are iterative, so values of any depth are safe.

## JSON conversion

[`to_serde_json`] (feature `serde_json`) and [`to_json`] (feature
`utilify-js-json`, ECMAScript JSON with UTF-16 strings) convert only what JSON
holds exactly unless [`ToJsonOptions`] choose a representation;
[`ToJsonOptions::LENIENT`] picks one for everything. Errors carry the JSON
Pointer of the value.

| MessagePack | STRICT | Options |
|---|---|---|
| Integer beyond ±2^53 (utilify-js-json only; serde_json numbers are exact) | error | [`IntegerRepr::Nearest`], [`IntegerRepr::StringIfInexact`] |
| NaN, ±Infinity | error | [`NonFiniteRepr::Null`] |
| Binary | error | [`BinaryRepr::Base64`] (RFC 4648 §4), [`BinaryRepr::ByteArray`] |
| Extension | error | [`ExtensionRepr::Object`] `{"type":n,"data":"<base64>"}`, or a hook ([`to_serde_json_with`], [`to_json_with`]) |
| Timestamp | error | [`TimestampRepr::Rfc3339`], [`TimestampRepr::Iso8601`], [`TimestampRepr::Object`] |
| Non-string map key | error | [`MapKeyRepr::Stringify`] (the key's JSON text) |
| Duplicate key | error | [`DuplicateKeys::LastWins`] |
| Invalid UTF-8 | error | U+FFFD ([`ToJsonOptions::replace_invalid_utf8`]) |
| Nesting beyond [`SERDE_JSON_MAX_DEPTH`] (serde_json only) | error | — |

Stringified keys nested in keys double in length with each level, so
their total text is budgeted by [`ToJsonOptions::max_key_text`] (UTF-16
code units for utilify-js-json, UTF-8 bytes for serde_json), measured before
the text is built. [`FromJsonOptions`] control the reverse direction
(integral numbers become Integers; [`KeyOrder`] picks the pair order).
utilify-js-json objects list members in ECMAScript property order, so a
JSON → MessagePack → JSON trip through it can reorder map pairs.

```rust
# #[cfg(feature = "serde_json")] {
use utilify_msgpack::{decode, to_serde_json, ToJsonOptions};

let v = decode(b"\x82\xa1a\x01\xa1b\xc4\x01\xff").unwrap();
assert!(to_serde_json(&v, &ToJsonOptions::STRICT).is_err()); // binary at /b
let j = to_serde_json(&v, &ToJsonOptions::LENIENT).unwrap();
assert_eq!(j, serde_json::json!({"a": 1, "b": "/w=="}));
# }
```

## Testing

- Spec vectors for every format and error (`tests/spec.rs`), and every
  format read and written by name, smallest or not (`tests/token.rs`).
- [msgpack-test-suite] (MIT, © 2017-2018 Yusuke Kawasaki), fetched by
  `tools/msgpack/fetch-test-suite.sh`: all 85 values and 233 encodings,
  through `decode` and serde.
- Differential fixtures from [@msgpack/msgpack] 3.1.3, generated black-box
  by `tools/reference/msgpack/`; every difference is a smaller encoding
  the spec prefers.
- Serde, stream, codec, async and JSON tests; property tests; deep-nesting
  tests on 512 KiB stacks; cargo-fuzz targets in `fuzz/`.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.

[MessagePack]: https://msgpack.org/
[MessagePack specification]: https://github.com/msgpack/msgpack/blob/master/spec.md
[msgpack-test-suite]: https://github.com/kawanet/msgpack-test-suite
[@msgpack/msgpack]: https://github.com/msgpack/msgpack-javascript
[`utilify-js-json`]: https://docs.rs/utilify-js-json
[`Value`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.Value.html
[`Integer`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Integer.html
[`Str`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Str.html
[`Map`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Map.html
[`Extension`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Extension.html
[`ExtensionType`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/trait.ExtensionType.html
[`Ext`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Ext.html
[`ext`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/ext/index.html
[`Timestamp`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Timestamp.html
[`decode`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.decode.html
[`encode`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.encode.html
[`decode_from_reader`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.decode_from_reader.html
[`ValueReader`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.ValueReader.html
[`Output`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/trait.Output.html
[`Serializer`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Serializer.html
[`Deserializer`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Deserializer.html
[`to_vec`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_vec.html
[`to_writer`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_writer.html
[`from_slice`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.from_slice.html
[`from_reader`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.from_reader.html
[`to_value`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_value.html
[`from_value`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.from_value.html
[`DecodeOptions`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.DecodeOptions.html
[`DecodeOptions::max_depth`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.DecodeOptions.html#method.max_depth
[`DecodeOptions::max_recursion`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.DecodeOptions.html#method.max_recursion
[`DecodeOptions::max_message_len`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.DecodeOptions.html#method.max_message_len
[`EncodeOptions::allow_invalid_utf8`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.EncodeOptions.html#method.allow_invalid_utf8
[`EncodeOptions::timestamps`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.EncodeOptions.html#method.timestamps
[`EncodeOptions::max_message_len`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.EncodeOptions.html#method.max_message_len
[`SERDE_JSON_MAX_DEPTH`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/constant.SERDE_JSON_MAX_DEPTH.html
[`DecodeOptions::timestamps`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.DecodeOptions.html#method.timestamps
[`DecodeOptions::allow_invalid_utf8`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.DecodeOptions.html#method.allow_invalid_utf8
[`DEFAULT_MAX_DEPTH`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/constant.DEFAULT_MAX_DEPTH.html
[`DEFAULT_MAX_RECURSION`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/constant.DEFAULT_MAX_RECURSION.html
[`DEFAULT_MAX_MESSAGE_LEN`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/constant.DEFAULT_MAX_MESSAGE_LEN.html
[`DecodeErrorKind::InvalidUtf8`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.DecodeErrorKind.html#variant.InvalidUtf8
[`EncodeErrorKind::TooLong`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.EncodeErrorKind.html#variant.TooLong
[`FloatFormat`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.FloatFormat.html
[`FloatFormat::Float64`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.FloatFormat.html#variant.Float64
[`StructRepr::Map`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.StructRepr.html#variant.Map
[`StructRepr::Array`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.StructRepr.html#variant.Array
[`VariantRepr::Name`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.VariantRepr.html#variant.Name
[`VariantRepr::Index`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.VariantRepr.html#variant.Index
[`to_serde_json`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_serde_json.html
[`to_serde_json_with`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_serde_json_with.html
[`from_serde_json`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.from_serde_json.html
[`to_json`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_json.html
[`to_json_with`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.to_json_with.html
[`from_json`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.from_json.html
[`json_to_msgpack`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.json_to_msgpack.html
[`msgpack_to_json`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/fn.msgpack_to_json.html
[`ToJsonOptions`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.ToJsonOptions.html
[`ToJsonOptions::LENIENT`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.ToJsonOptions.html#associatedconstant.LENIENT
[`ToJsonOptions::max_key_text`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.ToJsonOptions.html#method.max_key_text
[`ToJsonOptions::replace_invalid_utf8`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.ToJsonOptions.html#method.replace_invalid_utf8
[`DEFAULT_MAX_KEY_TEXT`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/constant.DEFAULT_MAX_KEY_TEXT.html
[`FromJsonOptions`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.FromJsonOptions.html
[`KeyOrder`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.KeyOrder.html
[`IntegerRepr::Nearest`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.IntegerRepr.html#variant.Nearest
[`IntegerRepr::StringIfInexact`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.IntegerRepr.html#variant.StringIfInexact
[`NonFiniteRepr::Null`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.NonFiniteRepr.html#variant.Null
[`BinaryRepr::Base64`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.BinaryRepr.html#variant.Base64
[`BinaryRepr::ByteArray`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.BinaryRepr.html#variant.ByteArray
[`ExtensionRepr::Object`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.ExtensionRepr.html#variant.Object
[`TimestampRepr::Rfc3339`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.TimestampRepr.html#variant.Rfc3339
[`TimestampRepr::Iso8601`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.TimestampRepr.html#variant.Iso8601
[`TimestampRepr::Object`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.TimestampRepr.html#variant.Object
[`MapKeyRepr::Stringify`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.MapKeyRepr.html#variant.Stringify
[`DuplicateKeys::LastWins`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.DuplicateKeys.html#variant.LastWins
[`Format`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.Format.html
[`Token`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.Token.html
[`Token::smallest_format`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.Token.html#method.smallest_format
[`TokenReader`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.TokenReader.html
[`TokenWriter`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.TokenWriter.html
[`TokenWriter::write`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.TokenWriter.html#method.write
[`TokenWriter::write_as`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.TokenWriter.html#method.write_as
[`TokenWriter::finish`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.TokenWriter.html#method.finish
[`EncodeErrorKind::UnsuitableFormat`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/enum.EncodeErrorKind.html#variant.UnsuitableFormat
[`EncodeOptions`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.EncodeOptions.html
