# utilify-rison

[Rison] is JSON rewritten to survive URIs: `{"q":"a b","tags":["x"],"on":true}`
becomes `(on:!t,q:'a b',tags:!(x))`. This crate is a strict implementation
of the Rison specification and of its two variants, O-Rison (an object
without the outer `()`) and A-Rison (an array without the outer `!()`):

- a [`Value`] type, with decoding and encoding that never recurse, so a
  value nested a million levels deep works on a 512 KiB thread (with the
  depth limits raised);
- a full serde data format (feature `serde`): [`to_string`], [`from_str`]
  with borrowed strings, O-/A-Rison entry points, [`to_value`] /
  [`from_value`];
- URI helpers: [`uri_encode`], [`uri_decode`], [`encode_uri`];
- conversions to and from `serde_json::Value` (feature `serde_json`);
- errors with byte offset, line and column; finite limits everywhere;
  `no_std` + `alloc` support.

```rust
use utilify_rison::{decode, decode_object, encode, encode_uri, ErrorKind, Expected, Value};

let v: Value = decode("(n:1e21,on:!t,q:'a b',tags:!(x,'-1'))")?;
assert_eq!(v["q"].as_str(), Some("a b"));
assert_eq!(v["tags"][1].as_str(), Some("-1"));
assert_eq!(encode(&v)?, "(n:1e21,on:!t,q:'a b',tags:!(x,'-1'))");
assert_eq!(encode_uri(&v)?, "(n:1e21,on:!t,q:'a+b',tags:!(x,'-1'))");

assert_eq!(decode_object("q:'*',start:10")?["start"].as_u64(), Some(10));

let e = decode("(a:1,b)").unwrap_err();
assert_eq!(e.kind(), &ErrorKind::UnexpectedChar { found: ')', expected: Expected::Colon });
assert_eq!(e.offset(), Some(6));
# Ok::<(), utilify_rison::Error>(())
```

## serde

```rust
# #[cfg(feature = "serde")] {
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Sort { Newest, Score { min: u32 } }

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Search<'a> { q: &'a str, page: u32, sort: Sort }

let s = Search { q: "rust", page: 2, sort: Sort::Score { min: 10 } };
let text = utilify_rison::to_string(&s)?;
assert_eq!(text, "(page:2,q:rust,sort:(Score:(min:10)))");
assert_eq!(utilify_rison::from_str::<Search>(&text)?, s); // `q` borrows from `text`

// O-Rison, as in a query string `?s=page:2,q:rust,sort:Newest`.
let s: Search = utilify_rison::from_str_object("page:2,q:rust,sort:Newest")?;
assert_eq!(s.sort, Sort::Newest);
# }
# Ok::<(), utilify_rison::Error>(())
```

The mapping: unit, `None` and unit structs are `!n`; `Some(x)` and newtype
structs are `x`; integers are exact (visited as `u64` / `i64`, or as
`i128` / `u128` beyond 64 bits, which types such as `serde_json::Value`
reject with an error rather than rounding); floats are written as JavaScript writes them without
the `+` of `e+` (`1e21`, `0.1`; shortest round-trip digits with
JavaScript's tie-breaking, via `ryu-js`), and NaN / ±Infinity fail; strings and
chars are ids or quoted strings; bytes are arrays of numbers; sequences
and tuples are arrays; maps and structs are objects; a unit variant is its
name and any other variant a one-member object `(Variant:content)`. Map
keys may be strings, chars, integers or floats.

[`to_string`] and `to_writer` sort keys, as the specification asks, by
building a [`Value`] first. `EncodeOptions::sort_keys(false)` and the
public [`Serializer`] stream in the order `Serialize` produces instead.

## serde_json

```rust
# #[cfg(all(feature = "serde", feature = "serde_json"))] {
let j = serde_json::json!({"filters": {"status": ["open", "closed"]}, "q": "a b"});
assert_eq!(utilify_rison::to_string(&j)?, "(filters:(status:!(open,closed)),q:'a b')");

let back: serde_json::Value = utilify_rison::from_str("(filters:(status:!(open,closed)),q:'a b')")?;
assert_eq!(back, j);

// Or through the Value type, without recursion (checked: at most 128
// levels, no integers beyond 64 bits):
let v = utilify_rison::Value::from(j.clone());
assert_eq!(serde_json::Value::try_from(v)?, j);
# }
# Ok::<(), utilify_rison::Error>(())
```

## URIs

The specification's "Interaction with URI %-encoding" section recommends
percent-encoding that keeps the Rison syntax readable. [`uri_encode`]
keeps ASCII letters and digits, `-_.~!*'()` and `,:@$/`, writes a space as
`+`, and percent-encodes everything else as UTF-8 (RFC 3986 §2.1, §3.4).
[`uri_decode`] reverses it (and any other percent-encoding).

```rust
use utilify_rison::{EncodeOptions, Form, Value, decode_object, uri_decode};

let v: Value = "(q:'a b?',lang:é)".parse()?;
let query = EncodeOptions::SPEC.form(Form::ORison).uri(true).encode(&v)?;
assert_eq!(query, "lang:%C3%A9,q:'a+b%3F'");
assert_eq!(decode_object(&uri_decode(&query)?)?, v);
# Ok::<(), utilify_rison::Error>(())
```

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `decode_reader`, `encode_to_writer`, `from_reader`, `to_writer`; `From<Error> for std::io::Error`. Implies `alloc` |
| `alloc` | | the whole core under `no_std` + `alloc`: [`Value`], decoding, encoding, URI helpers |
| `serde` | | the serde data format; `Serialize` / `Deserialize` for [`Value`], `Number`, `Map`, `Array` |
| `serde_json` | | `TryFrom<Value> for serde_json::Value` (at most 128 levels, since `serde_json::Value` drops recursively; no integers beyond 64 bits) and `From<serde_json::Value> for Value` |
| `utilify-js-json` | | `From` / `TryFrom` conversions with `utilify_js_json::Value` (JavaScript semantics: UTF-16 strings, `f64` numbers) |

Without any feature the crate is `core`-only and provides `Form` and
`is_id`. There are no async or codec integrations: a Rison value is a
single short text, read and written whole; see `DESIGN.md`.

## Limits

| Limit | Default | Applies to |
|---|---|---|
| `max_depth` (decode and encode) | 1024 (`DEFAULT_MAX_DEPTH`) | decoding and encoding a [`Value`] (iterative: any limit is stack-safe). The implied container of O-/A-Rison counts as one level. The encoder checks before writing, so it never produces text the decoder rejects under the default options |
| `recursion_limit` (decode and encode) | 128 (`DEFAULT_RECURSION_LIMIT`) | serde paths, which recurse on the call stack; fits a 512 KiB stack. Byte strings count as a level (they are arrays) |
| `DecodeOptions::max_input_len` | 16 MiB (`DEFAULT_MAX_INPUT_LEN`) | `decode_reader`, `from_reader` |

Encoding a [`Value`] fails only for the O-/A-Rison shape check and the
depth limit; `Display` writes any depth. Decoding is linear in the input
apart from `O(log n)` map insertion; encoding is linear (n log n when it
must re-sort keys). `uri_decode` grows its output as it decodes instead of
reserving from the input length.

## Specification

The Rison specification is the page *Rison - Compact Data in URIs*
(`http://mjtemplate.org/examples/rison.html`, archived; also the README of
the original JavaScript implementation). It is implemented in full:

- the grammar (a modified json.org grammar): `object`, `members`, `pair`,
  `array`, `elements`, `key` (= `id` | `string`), `value`, `id`
  (`idstart idchar*`), `string`, `number`;
- the literals `!t`, `!f`, `!n`, objects `(…)`, arrays `!(…)`, and the
  string escapes `!!` and `!'`;
- *idchar* is an ASCII letter or digit, one of `-_./~`, or any non-ASCII
  character. *idstart* is an idchar other than `-` or a digit ([`is_id`]);
- numbers: `int [frac] [exp]` with `exp` = `e` or `e-` followed by digits.
  `e+`, `E` and leading zeros are not allowed;
- "Differences from JSON syntax": no whitespace outside strings, and
  object keys sorted when encoding (by UTF-16 code unit, as JavaScript's
  `sort` does);
- "Variations": O-Rison and A-Rison ([`Form`]). The empty string is `{}`
  and `[]` there;
- "Interaction with URI %-encoding": see above.

The specification gives no rules for the cases below, so this crate decides:

| Case | Behaviour |
|---|---|
| Duplicate key | the last value wins (as `JSON.parse`) |
| `__proto__` key | an ordinary key, like any other name |
| A key that is not an id or a string (`((a:1):2)`, `(!t:1)`) | `UnexpectedChar`, as the grammar requires |
| Number too large for `f64` (`1e999`) | `NumberOutOfRange` |
| Number too small (`1e-999`) | `0` |
| Integer beyond `u64` / `i64` | exact up to 128 bits (`i128::MIN..=u128::MAX`), the nearest `f64` beyond |
| Integer vs float equality | exact: equal only when the float is integral and is that integer (transitive; `Number` is `Eq + Hash`) |
| `-0` | decodes to the float `-0`; encodes as `0`, as JavaScript does |
| NaN, ±Infinity | cannot be stored in a [`Value`]; serde serialisation fails with `NonFiniteNumber` |
| Float formatting | JavaScript's `Number.prototype.toString` (shortest round trip) without the `+` of `e+` |
| A string that is not an id | quoted; `''` for the empty string |

## Testing

- The specification's examples table, grammar productions, README
  examples and variations (`tests/spec.rs`).
- A differential test against the npm `rison` 0.1.1 package
  (`tests/reference.rs`, fixtures from `tools/reference/rison/gen.mjs`,
  seeded and deterministic) on spec-valid input, in all three forms.
- Float formatting against Node.js `String(x)` (`tests/review_r1.rs`,
  fixtures from `tools/reference/rison/numbers.mjs`): the 676 tie cases a
  1M-value differential found, plus 5000 seeded doubles.
- serde round trips for every data-model shape, borrowed strings, errors
  and limits (`tests/serde.rs`); property tests (`tests/properties.rs`);
  deep nesting on a 512 KiB stack (`tests/deep.rs`).
- cargo-fuzz targets for the decoders, encoders, serde paths and URI
  decoding (`fuzz/`).

There is no public Rison conformance suite.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.

[Rison]: https://web.archive.org/web/2010/http://mjtemplate.org/examples/rison.html
[`Value`]: https://docs.rs/utilify-rison/latest/utilify_rison/enum.Value.html
[`Form`]: https://docs.rs/utilify-rison/latest/utilify_rison/enum.Form.html
[`is_id`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.is_id.html
[`to_string`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.to_string.html
[`from_str`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.from_str.html
[`to_value`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.to_value.html
[`from_value`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.from_value.html
[`Serializer`]: https://docs.rs/utilify-rison/latest/utilify_rison/struct.Serializer.html
[`uri_encode`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.uri_encode.html
[`uri_decode`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.uri_decode.html
[`encode_uri`]: https://docs.rs/utilify-rison/latest/utilify_rison/fn.encode_uri.html
