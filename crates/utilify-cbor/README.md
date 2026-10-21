# utilify-cbor

CBOR, the Concise Binary Object Representation ([RFC 8949]), for Rust:
a data model, strict decoding, preferred and deterministic encoding, a
serde data format, sync and async streaming, CBOR sequences ([RFC 8742]),
`tokio-util` codecs, diagnostic notation in both directions, and the JSON
mapping of RFC 8949 §6.

- **Strict by default.** [`decode`] rejects everything that is not
  well-formed (Appendix F) and every validity error of §5.3: invalid UTF-8,
  duplicate map keys (by the equivalence rules of §5.6.1, bignums compared
  by value as §3.4.3 allows), and tag content not allowed for the tags of
  §3.4 and the typed arrays of [RFC 8746]. Errors carry the byte offset.
  [`DecodeOptions::LENIENT`] relaxes validity; nothing relaxes
  well-formedness.
- **Exact data model** ([`Value`]): the full integer range
  (`-2^64..=2^64-1`, bignums beyond), byte and text strings (indefinite
  ones keep their chunks), arrays and maps (any key type, indefinite ones
  marked), tags, simple values, floats held exactly (NaN payloads
  included). Decoding then [`encode`] gives back the input whenever it is in
  preferred serialization.
- **Serialization** (§4): shortest arguments and the shortest float that
  keeps the value (exhaustively tested half precision);
  [`EncodeOptions::DETERMINISTIC`] (§4.2.1) and
  [`EncodeOptions::LENGTH_FIRST_DETERMINISTIC`] (§4.2.3); decoders can
  require either, or preferred serialization.
- **Bounded and stack-safe.** Decoding, encoding, dropping, cloning,
  comparing, hashing, printing, parsing and the JSON conversions never
  recurse: values nested a million levels deep are fine on a 512 KiB
  thread. Limits with finite defaults apply to every entry point (see
  below). No `unsafe`, no panics on input.
- **Ecosystem**: serde (`to_vec`, `from_slice` with borrowed `&str` and
  `&[u8]`, `from_reader`, `Tagged<T>`), `std::io`, tokio and futures-io
  streaming, `tokio-util` codecs, `serde_json` and ECMAScript JSON
  conversions, `no_std` + `alloc`.

```rust
use utilify_cbor::{decode, encode, DecodeOptions, EncodeOptions, Error, ErrorKind, Value};

// {_ "a": 1, "b": [_ 2, 3]} from RFC 8949 Appendix A.
let bytes = [0xbf, 0x61, 0x61, 0x01, 0x61, 0x62, 0x9f, 0x02, 0x03, 0xff, 0xff];
let v = decode(&bytes)?;
assert_eq!(v.to_string(), r#"{_ "a": 1, "b": [_ 2, 3]}"#); // diagnostic notation
assert_eq!(encode(&v), bytes); // the encoding is kept
assert_eq!(
    EncodeOptions::DETERMINISTIC.encode(&v),
    [0xa2, 0x61, 0x61, 0x01, 0x61, 0x62, 0x82, 0x02, 0x03]
);
// Diagnostic notation parses back.
assert_eq!(r#"{_ "a": 1, "b": [_ 2, 3]}"#.parse::<Value>()?, v);

// Validity: duplicate keys, bad tag content.
let e = decode(&[0xa2, 0x01, 0x00, 0x01, 0x00]).unwrap_err();
assert_eq!((e.kind(), e.offset()), (&ErrorKind::DuplicateMapKey, Some(3)));
assert!(matches!(decode(&[0xc1, 0x60]).unwrap_err().kind(), ErrorKind::InvalidTagContent { tag: 1, .. }));
assert!(DecodeOptions::LENIENT.decode(&[0xc1, 0x60]).is_ok());
# Ok::<(), Error>(())
```

With serde (feature `serde`):

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Reading<'a> { sensor: &'a str, value: f64, raw: Option<u128> }

let r = Reading { sensor: "t1", value: 21.5, raw: Some(u128::MAX) };
let bytes = utilify_cbor::to_vec(&r)?;          // preferred serialization; u128 beyond 64 bits is a bignum
let back: Reading<'_> = utilify_cbor::from_slice(&bytes)?; // borrows "t1" from `bytes`
assert_eq!(back, r);
# }
# Ok::<(), utilify_cbor::Error>(())
```

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | [`io`] streaming over `std::io::Read`/`Write`, `from_reader`/`to_writer`, `std::io::Write` sinks, random keys for duplicate-key digests. Implies `alloc`. |
| `alloc` | via `std` | Everything else, in `no_std` + `alloc` builds. |
| `serde` | | The serde data format: `to_vec`, `to_vec_with`, `to_writer`, `from_slice`, `from_reader`, `to_value`, `from_value`, `Serializer`, `Deserializer`, `StreamDeserializer`; `Serialize`/`Deserialize` for `Value`; `Tagged<T>`. |
| `serde_json` | | `json::to_serde_json` / `json::from_serde_json` (RFC 8949 §6). |
| `utilify-js-json` | | `json::to_js_json` / `json::from_js_json` for ECMAScript JSON values ([`utilify-js-json`]). |
| `tokio` | | The `tokio` module: async `SequenceReader`/`SequenceWriter`, `read_value`, `write_value`, `from_reader`, `to_writer`. |
| `futures-io` | | The `futures` module: the same over `futures_io` traits. |
| `tokio-util` | | `codec::CborCodec`, `codec::SerdeCodec<T>` and the frame-only `codec::RawCodec` for CBOR sequences (one frame per call, at most `max_frame_size`, default 32 KiB, in both directions). |

With no features, only the [`float`] module (exact binary16/32/64
conversions, pure `core`) is available.

## API overview

| Item | Purpose |
|---|---|
| [`Value`], [`Array`], [`Map`], [`TaggedValue`], [`Simple`] | the data model; `Display` prints diagnostic notation (§8), `FromStr` parses it; `Hash`, `Eq` (exact) |
| [`decode`], [`DecodeOptions`], [`Conformance`] | decoding: `decode`, `decode_prefix`, `decode_sequence` (RFC 8742), `validate`; presets `STRICT` (default), `LENIENT`, `DETERMINISTIC`; `max_depth`, `max_item_size`, `recursion_limit`, `allow_duplicate_keys`, `validate_tags`, `require`, `tag_validator` |
| [`check_well_formed`] | well-formedness only (Appendix F) |
| [`encode`], [`EncodeOptions`], [`KeyOrder`] | encoding: presets `PREFERRED` (default), `DETERMINISTIC`, `LENGTH_FIRST_DETERMINISTIC`; `key_order`, `definite_lengths`, `canonical_nan`, `preferred_bignums`, `self_described`; `encode_into`, `encode_to_writer`, `encode_checked` |
| [`Encoder`], [`Write`] | low-level streaming encoder (heads, indefinite items) over any sink |
| [`TagValidator`], [`TagRegistry`], [`tag`] | the tag extension point (§5.3.2), tag constants, RFC 8746 element types |
| [`diag`] | diagnostic notation parser (§8, §8.1 encoding indicators; RFC 8610 Appendix G: `h''`/`b32''`/`h32''`/`b64''` and `'text'` byte strings, `<< >>`, concatenated strings (G.4: the type of the first part; byte strings may encode characters in text, not the reverse), hexadecimal floats (correctly rounded), `/ comments /` (G.6; in `b64''`, where `/` is also a base64 digit, the one valid reading is used and a literal valid both ways is rejected)) |
| [`Error`], [`ErrorKind`], [`Result`] | one error type: `kind()`, `offset()`, `line_column()`, `is_well_formedness_error()`, `is_eof()`; I/O errors as `source()` |
| `io`, `tokio`, `futures`, `codec`, `json` | streaming, async, codecs, JSON (see the feature table) |

Streaming readers read exactly the bytes of each item (never past it),
hold one item in memory, and report the same values and errors as slice
decoding with offsets counted from the start of the stream, except that a
head showing its item cannot fit `max_item_size` fails with
`ItemTooLarge` before more is read (slice decoding reports the first error
at or after that point). Writers
stream: values are encoded and written in pieces of at most 64 KiB (serde
items written asynchronously are serialized into memory first, up to
`max_item_size`). Async methods yield to the executor after a bounded
amount of work (inner reads and writes, decoding, encoding, dropping); typed
serde reads run the visitors themselves in one step over the checked item
(use `read_raw` to deserialise elsewhere); reads are cancel-safe, and a cancelled
write makes the writer refuse further writes rather than continue a
corrupt sequence.

```rust
use utilify_cbor::io::{SequenceReader, SequenceWriter};
use utilify_cbor::{EncodeOptions, Value};

let mut w = SequenceWriter::new(Vec::new(), EncodeOptions::PREFERRED);
w.write_value(&Value::from(1))?;
w.write_value(&Value::from("two"))?;
let bytes = w.into_inner();
let items: Vec<Value> = SequenceReader::new(&bytes[..]).collect::<Result<_, _>>()?;
assert_eq!(items, [Value::from(1), Value::from("two")]);
# Ok::<(), utilify_cbor::Error>(())
```

Runnable examples for each integration are in `examples/` (`serde`,
`stream`, `tokio`, `codec`, `json`, `diagnostic`).

## Resource limits

| Limit | Default | Applies to |
|---|---|---|
| `max_depth` | 1024 ([`DEFAULT_MAX_DEPTH`]) | every decoder (slices, sequences, readers, async, codecs, serde) and the diagnostic parser; arrays, maps and tags count |
| `max_item_size` | 64 MiB ([`DEFAULT_MAX_ITEM_SIZE`]) | the encoded size of one data item, every decoder; readers check it from the head, before reading a payload |
| `max_frame_size` | 32 KiB (`codec::DEFAULT_MAX_FRAME_SIZE`) | the `tokio-util` codecs, decoding and encoding (each call handles one frame synchronously; the smaller of this and `max_item_size` applies) |
| `recursion_limit` | 128 ([`DEFAULT_RECURSION_LIMIT`]) | the serde `Deserializer` (serde recurses); `Value`'s `Serialize` refuses values nested deeper than `SERDE_MAX_DEPTH` (128) |

No memory is reserved from length headers (serde `size_hint`s are
`None`), readers grow their buffers as data arrives (codecs never grow the
caller's `BytesMut` ahead of data), declared item counts are checked
against the size limit before more is read, empty containers count as
nesting levels, and duplicate-key detection and deterministic encoding are
linear in the input. Deterministic encodings hold the encodings of map
keys while sorting them.

## Specifications

- [RFC 8949] (STD 94), *Concise Binary Object Representation (CBOR)*: all
  of it. §3 (encoding, major types, indefinite lengths, floats, simple
  values), §3.4 (tags 0–5, 21–24, 32–36, 55799 and the always-invalid
  65535, 2^32−1, 2^64−1), §4.1 (preferred serialization), §4.2.1–§4.2.3
  (deterministic encoding), §5.3 (validity), §5.6.1 (key equivalence),
  §6.1 / §6.2 (JSON), §8 (diagnostic notation), Appendix A (examples),
  Appendix D (half precision), Appendix F (well-formedness errors).
- [RFC 8742] (CBOR sequences), [RFC 8746] (typed arrays: validity of tags
  40, 41, 64–87, 1040), RFC 3339 §5.6 with RFC 4287 §3.3 (tag 0), RFC 3986
  §4.1 (tag 32 `URI-reference`), RFC 4648 (tags 21–23, 33, 34), RFC 8610
  Appendix G (diagnostic notation extensions accepted by the parser).

Out of scope: conversions to third-party date/time and big-integer types
(tags 0, 1, 2, 3 are reachable as `Value`, `Tagged<T>`, `i128`/`u128`),
and element conversion for typed arrays (the bytes are available).

### Tag validity (`DecodeOptions::STRICT`)

| Tag | Required content |
|---|---|
| 0 | text: RFC 3339 `date-time` with uppercase `T`/`Z`, valid month/day/time fields; second 60 only at 23:59:60 UTC (after the offset) on the last day of a month (§5.7; the table of past leap seconds is not consulted) |
| 1 | integer or float |
| 2, 3 | byte string |
| 4, 5 | array of an integer exponent and an integer or bignum mantissa |
| 24 | byte string holding exactly one well-formed data item (embedded tags are not validated) |
| 32 | text matching RFC 3986 `URI-reference` |
| 33 | text, base64url without padding, zero padding bits |
| 34 | text, base64 with correct padding, zero padding bits |
| 35, 36 | text |
| 40, 1040 | `[dimensions, elements]`: unsigned dimensions whose product is the element count (RFC 8746 §3.1) |
| 41 | array (RFC 8746 §3.2) |
| 64–75, 77–87 | byte string whose length is a multiple of the element size (RFC 8746 §2; 76 is reserved and not interpreted) |
| 65535, 4294967295, 18446744073709551615 | always invalid (§3.4) |

Other tags are accepted with any content; add checks with a
[`TagValidator`] or a [`TagRegistry`].

### Choices where RFC 8949 leaves room

| Topic | This crate |
|---|---|
| Indefinite-length items in the data model | kept (chunks and markers), so `encode(decode(x)) == x`; `PartialEq` is exact, use [`Value::to_definite`] or deterministic encodings to compare data-model values |
| Preferred encoding of indefinite items (§4.1) | the preferred encoder keeps them (the value asks for them); deterministic encoding makes them definite |
| Bignums (§3.4.3) | the encoder strips leading zeros and writes basic integers when they fit (`preferred_bignums(false)` to keep them); bignums already in preferred form are written as they are. `Conformance::Preferred` rejects non-preferred bignums. Rewriting can merge keys (`{1: 0, 2(h'01'): 1}`); `encode_checked` reports that |
| Decimal fractions and bigfloats (tags 4, 5) | not compared by numeric value (§4.2.2 notes that detecting equal ones may not be practical) |
| NaN as a map key (§5.6.1) | NaNs are equal keys when their zero-extended significands are; the sign is ignored |
| Duplicate keys | an error by default (§5.3.1); `allow_duplicate_keys(true)` keeps every entry. With tag checks on, keys are compared in the extended data model of §3.4.3 (a bignum equals the basic integer of the same value); with `validate_tags(false)`, in the basic generic data model (§5.6.1) |
| Tag 24 content | must be well-formed and use valid UTF-8 text |
| Simple values 24–31 | `Simple::new` refuses them (no well-formed encoding) |
| serde | tags are transparent except bignums (integers) and `Tagged<T>` (`Option` looks through them: `100(null)` is `None`); bignums are written in preferred form; structs are maps with text keys; enums are `"Variant"` or `{"Variant": content}`; unknown lengths are indefinite |
| `serde_json` | results do not depend on serde_json's features except object member order (`preserve_order`); `-0` stays -0.0; numbers outside binary64 are an error; `Value`'s `Deserialize` from serde_json with `arbitrary_precision` sees serde_json's own number maps (use `json::from_serde_json`) |
| §6.1 non-text keys | diagnostic notation (integers become decimals); `KeyConversion::Reject` to fail |
| §6.1 member name collisions | error; `DuplicateNames::LastWins` keeps the last |
| §6.1 tags | 2/3 on bytes → base64url (`~` first for 3); 21–23 set the byte string encoding for their content; other tags → their content, or what a `TagConverter` returns |
| §6.2 integers | `-(2^53-1)..=2^53-1` become integers (the RFC default), configurable; `-0` stays a float |
| §6.2 strings | an ECMAScript JSON string with a lone surrogate is an error (`LoneSurrogates::Replace` gives U+FFFD) |

## Testing

RFC 8949 Appendix A (all 81 examples, decoding, re-encoding and parsing
the diagnostic notation), Appendix F (every example that is not
well-formed), the examples of §3.4, §4.1, §4.2, §5.6.1, §6; exhaustive
binary16 tests; property tests (round trips, deterministic encoding,
duplicate keys against a reference definition, diagnostic notation,
JSON, no panics); serde, streaming, async and codec tests that compare
against slice decoding; deep-nesting tests on 512 KiB stacks; cargo-fuzz
targets for every decoder.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0. Built for Utilify.

[RFC 8949]: https://www.rfc-editor.org/rfc/rfc8949
[RFC 8742]: https://www.rfc-editor.org/rfc/rfc8742
[RFC 8746]: https://www.rfc-editor.org/rfc/rfc8746
[`utilify-js-json`]: https://docs.rs/utilify-js-json
[`Value`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/enum.Value.html
[`Value::to_definite`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/enum.Value.html#method.to_definite
[`Array`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.Array.html
[`Map`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.Map.html
[`TaggedValue`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.TaggedValue.html
[`Simple`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.Simple.html
[`decode`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/fn.decode.html
[`DecodeOptions`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.DecodeOptions.html
[`DecodeOptions::LENIENT`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.DecodeOptions.html#associatedconstant.LENIENT
[`Conformance`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/enum.Conformance.html
[`check_well_formed`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/fn.check_well_formed.html
[`encode`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/fn.encode.html
[`EncodeOptions`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.EncodeOptions.html
[`EncodeOptions::DETERMINISTIC`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.EncodeOptions.html#associatedconstant.DETERMINISTIC
[`EncodeOptions::LENGTH_FIRST_DETERMINISTIC`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.EncodeOptions.html#associatedconstant.LENGTH_FIRST_DETERMINISTIC
[`KeyOrder`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/enum.KeyOrder.html
[`Encoder`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.Encoder.html
[`Write`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/trait.Write.html
[`TagValidator`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/tag/trait.TagValidator.html
[`TagRegistry`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/tag/struct.TagRegistry.html
[`tag`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/tag/index.html
[`diag`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/diag/index.html
[`io`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/io/index.html
[`float`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/float/index.html
[`Error`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/struct.Error.html
[`ErrorKind`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/enum.ErrorKind.html
[`Result`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/type.Result.html
[`DEFAULT_MAX_DEPTH`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/constant.DEFAULT_MAX_DEPTH.html
[`DEFAULT_MAX_ITEM_SIZE`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/constant.DEFAULT_MAX_ITEM_SIZE.html
[`DEFAULT_RECURSION_LIMIT`]: https://docs.rs/utilify-cbor/latest/utilify_cbor/constant.DEFAULT_RECURSION_LIMIT.html
