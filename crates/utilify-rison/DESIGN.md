# utilify-rison design

## Scope

The specification is the Rison page, *Rison - Compact Data in URIs*
(`http://mjtemplate.org/examples/rison.html`, archived; republished as the
README of the original JavaScript implementation). It has no version
number; this crate implements the page as archived in 2010, all of it:

| Section | Coverage |
|---|---|
| Grammar (modified json.org grammar: `value`, `object`, `members`, `pair`, `array`, `elements`, `key`, `id`, `idstart`, `idchar`, `string`, `number`, `int`, `frac`, `exp`) | decoder (strict), encoder |
| Literals `!t` `!f` `!n`, `(…)` objects, `!(…)` arrays, string escapes `!!` `!'` | decoder, encoder |
| "Differences from JSON syntax": no whitespace, sorted keys when encoding, `e+` / `E` forbidden | decoder (strict), encoder (keys sorted by default) |
| "Variations": O-Rison and A-Rison | every entry point takes a `Form` |
| "Interaction with URI %-encoding" | `uri_encode`, `uri_decode`, `EncodeOptions::uri` |
| Examples table | `tests/spec.rs` |

The specification's data model is JSON's. Rison numbers are
JavaScript numbers in the reference implementation; this crate keeps
integers that fit `u64` / `i64` exact (as `serde_json` does) and formats
floats as JavaScript's `Number.prototype.toString` minus the `+` of `e+`.

Out of scope: nothing in the specification. The npm package's extensions
beyond the grammar (looser ids, any value as a key) are not accepted:
they are not Rison.

## Data model decision: own `Value`, plus a full serde data format

A crate-owned `Value` is kept because:

* the core (no `serde`, `no_std` + `alloc`) needs a type to decode into;
* it is stack-safe: decoding, encoding, `Clone`, `PartialEq`, `Drop` and
  `Debug` never recurse per nesting level, which neither `serde_json::Value`
  nor serde's recursive visitors can guarantee;
* `serde_json::Value` still works through serde, and through `From`
  conversions (feature `serde_json`).

`Value` is owned (`String` strings). Zero-copy decoding is offered where
it matters, through serde: `from_str` hands ids and escape-free quoted
strings to visitors as borrowed `&'de str`. A borrowing `Value<'a>` would
put a lifetime on every user of the value type for little gain on
URI-sized inputs.

`Map` is a `BTreeMap<String, Value>` newtype: duplicate keys keep the last
value (the specification is silent; this is `JSON.parse`'s rule), lookup
is `O(log n)`, and iteration is sorted, which is what the encoder needs.
The specification's sort is JavaScript's (UTF-16 code units); the encoder
re-sorts an object only when one of its keys has a supplementary-plane
character, the only case where the orders differ.

`Number` holds an integer in `i128::MIN..=u128::MAX` (stored as `u64`,
`i64`, or sign + magnitude beyond, so it stays 8-byte aligned) or a finite
`f64`. Equality is exact: integers compare as integers; an integer and a
float are equal only when the float is integral and is exactly that
integer (`Number::from(2) == Number::from_f64(2.0)`, since `2.0` encodes
as `2`); floats compare as `f64`. This is transitive, so `Number` and
`Value` are `Eq`, and `Number: Hash` hashes integral values by their
integer. Consequence: an integral float in `[2^53, 1e21)` is written
with JavaScript's shortest digits (`469299031493201150`) and decodes as
that exact integer, which is a different number; text round trips are
exact, value equality for those floats is not.

Floats are formatted with `ryu-js` (a no_std port of Ryū with
ECMAScript `Number::toString` layout and tie-breaking; MIT/Apache-2.0,
already a dependency of utilify-js-json, millions of downloads, used by
Boa). Rust's own `{:e}` shortest digits break ties differently from
JavaScript (675 of 1M seeded doubles). Non-finite floats cannot be stored, so
encoding a `Value` never fails (except for the O-/A-Rison shape check).

## Public API

```text
utilify_rison
├── Value, Number, Map, Array            (alloc)
├── Form, is_id                          (core)
├── DecodeOptions, EncodeOptions         (alloc)
├── Error, ErrorKind, Expected, Position, Result
├── DEFAULT_MAX_DEPTH (1024), DEFAULT_RECURSION_LIMIT (128),
│   DEFAULT_MAX_INPUT_LEN (16 MiB)
├── decode, decode_object, decode_array, decode_slice, decode_reader(std)
├── encode, encode_object, encode_array, encode_uri, encode_into,
│   encode_to_writer(std)
├── uri_encode, uri_encode_into, uri_decode
├── serde:      to_string, to_string_with, to_string_object, to_string_array,
│               to_vec, to_writer(std), to_writer_with(std), to_fmt_writer,
│               to_value, from_str, from_str_with, from_str_object,
│               from_str_array, from_slice, from_slice_with,
│               from_reader(std), from_reader_with(std), from_value,
│               Serializer, Deserializer;
│               Serialize/Deserialize for Value, Number, Map, Array
├── serde_json: TryFrom<Value> for serde_json::Value (checked: depth ≤ 128,
│               no integers beyond 64 bits), From<serde_json::Value> for Value,
│               SERDE_JSON_MAX_DEPTH
└── utilify-js-json: From<&Value> for utilify_js_json::Value,
                  TryFrom<&utilify_js_json::Value> for Value
```

Options are `#[non_exhaustive]`-style structs with private fields, `const
fn` builders, `Default` and a `SPEC` preset:

* `DecodeOptions { form, max_depth, recursion_limit, max_input_len }`
* `EncodeOptions { form, sort_keys, uri, recursion_limit }`

serde mapping (same in both directions, and the same as `to_value`;
`deserialize_f32` / `f64` accept any number, since Rison has one number
type and writes `1e20` as `100000000000000000000`):
unit / `None` / unit struct → `!n`; `Some(x)` / newtype struct → `x`;
bool → `!t` `!f`; integers → decimal; floats → JavaScript form (`f32` by
its own shortest digits); char / str → id or quoted string; bytes →
array of numbers; seq / tuple → `!(…)`; map / struct → `(…)`; unit
variant → its name; other variants → a one-member object
`(Variant:content)`. Map keys may be strings, chars, integers or floats
(written as strings, parsed back when the key type asks for a number).

Key order with serde: `to_string` / `to_writer` sort keys, as the
specification asks, by building a `Value` first (`to_value`) and encoding
that. `sort_keys(false)` and the public `Serializer` stream straight to the
writer in the order `Serialize` produces.

Extension points: the specification has none (no tags, no custom types).
`Form` and the options cover its variations.

### Errors

`Error` (one type for the crate, `#[non_exhaustive]` kind enum) with
`kind() -> &ErrorKind`, `position() -> Option<Position>` (byte offset,
1-based line and column) and `offset()`. `Display`, `core::error::Error`
(`source()` returns the wrapped `std::io::Error`), `Clone`, `PartialEq`,
`Send + Sync + 'static`; `serde::ser::Error` / `serde::de::Error` with
`serde`; `From<Error> for std::io::Error`; `Result<T, E = Error>`.

## Feature flags

| Feature | Default | Meaning |
|---|---|---|
| `std` | yes | `std::io` reader / writer entry points, `std::error::Error` via core; implies `alloc` |
| `alloc` | | `no_std` + `alloc` build of the whole core (Value, decoder, encoder, URI helpers) |
| `serde` | | full serde data format; implies `alloc` |
| `serde_json` | | `Value` ⇄ `serde_json::Value`; implies `alloc` |
| `utilify-js-json` | | `Value` ⇄ `utilify_js_json::Value`; implies `std` |

With no features at all the crate builds with `core` only and offers
`Form` and `is_id`.

Omitted standard integrations:

* `tokio`, `futures-io`: a Rison value is a single short text (a URI
  component), parsed and produced as a whole; there is no incremental
  decoding to offer, so an async API would only be `read_to_end` plus
  `from_slice`. Callers do that themselves in two lines.
* `tokio-util`: Rison has no framing for sequences of messages.
* `bytes`: there is no copy to save; inputs are `&str`.

Dependencies: `ryu-js` (with `alloc`), `serde`, `serde_json` (workspace, optional),
`utilify-js-json` (workspace path, optional). Dev: `proptest`, `serde`
(derive), `serde_json`, `serde_bytes`, `utilify-js-json` (to read the
reference fixtures, which hold lone surrogates).

## Resource limits

| Entry point | Limit |
|---|---|
| `decode*` (Value) | `max_depth`, default 1024; iterative, so any limit is stack-safe; linear time |
| `from_str*` / `from_slice*` / `from_reader*` (serde) | `min(max_depth, recursion_limit)`, default 128: serde visitors recurse, and 128 levels fit a 512 KiB stack |
| `from_reader*`, `decode_reader` | `max_input_len`, default 16 MiB, checked before decoding |
| `from_value` | `recursion_limit` |
| `to_string*` / `to_writer*` / `to_value` / `Serializer` | `min(max_depth, recursion_limit)`, default 128, counted per nested container (byte strings included): `Serialize` impls recurse; the same limit as deserialisation |
| `encode*` (Value) | `EncodeOptions::max_depth`, default 1024 (the decoder's), checked before writing; iterative, linear (n log n when re-sorting keys) |
| `Value` `Clone` / `PartialEq` / `Drop` / `Debug` / `Display` | iterative |
| `Value` → `serde_json::Value` | refused beyond 128 levels (`SERDE_JSON_MAX_DEPTH`, serde_json's own limit), checked before anything is built, because `serde_json::Value` drops, clones and prints recursively; integers beyond 64 bits are an error, not rounded |
| `serde_json::Value` → `Value` | iterative, consumes the tree (never dropped recursively), any depth |
| `Value` ⇄ `utilify_js_json::Value` | iterative (that type drops iteratively) |
| pre-checks (encode depth, JSON conversion) | iterator frames for the open ancestry only: memory proportional to depth |
| `uri_decode` | linear, output never longer than input; first reservation capped at 4 KiB, grows with decoded output |

## Migration from the previous API

| Before | After |
|---|---|
| `utilify_js_json::Value` re-exported as `Value` | crate-owned `Value`; `From`/`TryFrom` with `utilify_js_json::Value` under `utilify-js-json` |
| `encode(&Value) -> Result<String>` | same (depth limit, see above) |
| `encode_object` / `encode_array` | same, `Result` (shape check) |
| `EncodeOptions::encode_to_js_string` | removed: `Value` strings are UTF-8; converting a `utilify_js_json::Value` with a lone surrogate fails with `ErrorKind::LoneSurrogate` |
| `Error` enum with fields | `Error` struct + `ErrorKind` enum + `Position` |
| `Error::position() -> Option<usize>` | `Error::offset()`; `position()` returns `Position` |
| `Error::NonFiniteNumber` from `encode` | only from serde serialisation of NaN/∞ |
| `DecodeOptions` / `EncodeOptions` | same builders, plus `recursion_limit`, `max_input_len` |

## Test plan

* `tests/spec.rs`: the specification's examples table both ways, grammar
  productions, variations, whitespace, numbers, ids, strings, key sorting,
  URI encoding.
* `tests/reference.rs`: differential replay of the npm `rison` 0.1.1
  fixtures (`tools/reference/rison/gen.mjs`), valid Rison only.
* `tests/serde.rs`: derive round trips (structs, enums of every shape,
  options, maps with integer keys, bytes, i128), borrowed strings,
  O-/A-Rison, sorted vs streaming output, `to_value` / `from_value`,
  errors with positions, recursion limits, `serde_json::Value` through
  serde and through `From`.
* `tests/properties.rs`: proptest round trips (Value in every form, sorted
  and unsorted, serde path agreeing with the Value path, URI
  encode/decode), no panics.
* `tests/deep.rs`: 512 KiB stack: Value at 1 000 000 levels (decode,
  encode, clone, eq, drop, conversions), serde at its limit, serialiser
  limit errors instead of overflowing.
* Feature matrix: `cargo check` for no features, `alloc`, each feature
  alone, all features; `cargo +1.85 check --lib` for none and all.
* Fuzz: `decode`, `round_trip`, `encode_json` (existing), plus `serde_value`
  (`from_str` into `Value` and `serde_json::Value`, agreement with
  `decode`), `serde_typed` (a derived struct/enum), `uri_decode`.
