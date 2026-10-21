# utilify-js-json

JSON exactly as JavaScript sees it: `JSON.parse` and `JSON.stringify`
semantics (ECMA-262) over the RFC 8259 / ECMA-404 grammar.

## Should you use this crate?

**Almost always, use [`serde_json`] instead.** It is the standard,
RFC 8259-conforming JSON library for Rust, with serde integration,
streaming, and a general value type. Use it for configuration, APIs,
storage, and any JSON whose exact JavaScript behaviour does not matter.

Use this crate when you need **byte-exact interoperability with
JavaScript**: the result must match what a JavaScript engine produces or
sees, for example when reproducing a browser tool's output, comparing
against Node.js, or round-tripping data that JavaScript code wrote.
Concretely:

- **Strings are UTF-16** ([`JsString`]), so lone surrogates such as
  `"\ud800"` survive parsing and printing, as they do in JavaScript
  (`serde_json` rejects them; a Rust `String` cannot hold them).
- **Numbers are `f64`** and print like `Number.prototype.toString` (`1e+21`,
  `1e-7`, `0.30000000000000004`). `-0` prints as `0`, `NaN` and `±Infinity`
  as `null`. Parsing rounds every number token to the nearest double (ties
  to even), as `JSON.parse` does, however many digits it has: a token is
  normalised in linear time (zeros dropped, point and exponent folded, at
  most 800 significant digits kept plus a sticky digit) before conversion.
- **Objects use ECMAScript property order** ([`Object`]): array-index keys
  (`"0"`, `"1"`, … up to `"4294967294"`) come first in ascending order, then
  the other keys in insertion order. A duplicate key replaces the value and
  keeps the first position, like `JSON.parse`.
- **Parsing is strict RFC 8259 by default**, with a `JSON.parse` mode
  ([`ParseOptions::JSON_PARSE`]) that also reproduces V8's (Node.js 24)
  `SyntaxError` messages, including the position text.
- **Stack-safe**: nothing recurses on the call stack. That covers parsing,
  dropping, cloning, comparing, printing and `ToString`, so values nested a
  million levels deep are fine on a 512 KiB thread. Nesting depth is still
  limited (1024 by default, configurable) to bound work on hostile input.

The subset implemented is `JSON.parse(text)` and
`JSON.stringify(value, null, space)`: there are no reviver or replacer
callbacks, and no `toJSON` (a JSON value has no methods).

Built for Utilify, usable anywhere.

## Quick start

```toml
[dependencies]
utilify-js-json = "0.1"
```

```rust
use utilify_js_json::{json_parse, parse, stringify, stringify_pretty, Value};

// Strict RFC 8259 parsing.
let v = parse(r#"{"b": [1, 2.50, -0], "a": "😀", "10": null, "2": true}"#)?;

// JSON.stringify: integer-like keys first, numbers in JS form.
assert_eq!(stringify(&v), r#"{"2":true,"10":null,"b":[1,2.5,0],"a":"😀"}"#);
assert_eq!(stringify_pretty(&v["b"], 2), "[\n  1,\n  2.5,\n  0\n]");

// Lone surrogates are kept and printed as escapes.
let lone = parse(r#""\udead""#)?;
assert_eq!(lone.as_js_string().unwrap().as_code_units(), &[0xDEAD]);
assert_eq!(stringify(&lone), r#""\udead""#);

// JSON.parse compatibility, including V8's error messages.
let err = json_parse(r#"{"a": 1,}"#).unwrap_err();
assert_eq!(
    err.to_string(),
    "Expected double-quoted property name in JSON at position 8 (line 1 column 9)"
);
assert_eq!(json_parse("1e999")?, Value::Number(f64::INFINITY));
# Ok::<(), utilify_js_json::Error>(())
```

## API overview

| Item | Purpose |
|---|---|
| [`Value`] | `Null`, `Bool`, `Number(f64)`, `String(JsString)`, `Array(Array)`, `Object(Object)` |
| [`JsString`] | UTF-16 string; `From<&str>`, `to_rust_string` (lossless, errors on lone surrogates), `to_string_lossy`, `as_code_units` |
| [`Array`] | `Vec<Value>` newtype (derefs to `Vec`), so dropping it is iterative |
| [`Object`] | ordered map: `insert`, `get`, `remove`, `iter` (ECMAScript order), `iter_insertion_order` |
| [`parse`], [`parse_bytes`], [`parse_utf16`] | strict RFC 8259 parsing of `&str`, UTF-8 bytes, UTF-16 code units |
| [`json_parse`], [`ParseOptions`] | `JSON.parse` mode and per-rule options (`max_depth`, `allow_bom`, `allow_infinity`, …) |
| [`stringify`], [`stringify_pretty`], [`stringify_to_js_string`], [`stringify_into`] | `JSON.stringify(v)` and `JSON.stringify(v, null, indent)` |
| [`stringify_to_fmt`], [`stringify_to_writer`] | the same, streamed to a `fmt::Write` or (`std`) an `io::Write` |
| [`Indent`] | the `space` argument: `Indent::spaces(n)`, `Indent::v8_spaces(n)`, `Indent::from("\t")` |
| [`number_to_string`] | `Number.prototype.toString()` |
| [`Value::to_js_string`] | ECMAScript `ToString` (how a value becomes a property key) |
| [`array_index`] | whether a key is an array index (sorted first) |
| [`Error`], [`ErrorKind`], [`SyntaxErrorKind`], [`Position`], [`Result`] | parse errors with `kind()`, offset, line and column |

`Display` for `Value` is `JSON.stringify` (`{:#}` indents by two spaces), and
`value["key"]` / `value[0]` index objects and arrays (returning `null` when
the key or index is missing).

## Specifications

- RFC 8259, *The JavaScript Object Notation (JSON) Data Interchange Format*,
  §2–§9 (grammar, numbers, strings, UTF-8, limits).
- ECMA-404, *The JSON Data Interchange Syntax*, 2nd edition.
- ECMA-262 (ECMAScript 2025): §25.5.1 `JSON.parse`, §25.5.2 `JSON.stringify`
  (SerializeJSONProperty, QuoteJSONString, SerializeJSONObject,
  SerializeJSONArray), §6.1.6.1.20 `Number::toString`, §7.1.17 `ToString`,
  §10.1.11.1 OrdinaryOwnPropertyKeys (property order), §6.1.4 (the String
  type, UTF-16 code units).

## Strict default and `JSON.parse` compatibility

Both modes use the same grammar, so they accept and reject the same texts
except where this table says otherwise:

| Behaviour | `ParseOptions::STRICT` (default) | `ParseOptions::JSON_PARSE` (V8 / Node.js 24) |
|---|---|---|
| Number too large for a double (`1e400`) | `Error::NumberOutOfRange` (RFC 8259 §6 allows range limits) | `Infinity` / `-Infinity` |
| Unpaired surrogate code unit in UTF-16 input | `Error::InvalidUnicode` | accepted inside strings, as in JS |
| `\uD800`-style escapes leaving a lone surrogate | accepted (grammar-valid), exact; `reject_lone_surrogate_escapes(true)` rejects | accepted |
| Error message (`Display`) | this crate's wording plus line, column and offset | V8's `SyntaxError` message, e.g. `Unexpected token 'x', "[x]" is not valid JSON` |
| Byte order mark | rejected; `allow_bom(true)` skips it | rejected (as `JSON.parse` does) |
| Nesting depth | at most 1024 by default | at most 1024 by default; V8 has no limit, so set `max_depth(usize::MAX)` to match it exactly (parsing stays stack-safe) |

Invalid UTF-8 given to `parse_bytes` is always `Error::InvalidUnicode` (RFC
8259 §8.1). In JavaScript, decoding would already have replaced it with
U+FFFD before `JSON.parse` saw it.

Error positions count input units: bytes for `&str` and `&[u8]` input, code
units for UTF-16 input. Lines end at LF, CR or CR LF. V8 messages always
count UTF-16 code units, as JavaScript does.

### Serialisation

`stringify*` follows ECMA-262 `JSON.stringify` for the values a JSON value can
hold. `Indent::spaces(n)` follows the specification. `Indent::v8_spaces(n)`
reproduces one V8 deviation: when `0 < n < 1`, V8 puts members on their own
lines (with an empty indent and `": "`), where the specification gives
compact output. For a string indent, the gap is its first 10 UTF-16 code
units. If that cut splits a surrogate pair, the exact result is only
available from `stringify_to_js_string`.

`Value::to_js_string` gives `"[object Object]"` for every object, as for a
plain object without its own `toString`. In JavaScript, `String(obj)` throws
when the object has an own non-function `toString` property.

## Features

| Feature | Default | What it adds |
|---|---|---|
| `std` | yes | [`stringify_to_writer`], `From<Error> for std::io::Error`, a randomly seeded hash index for large objects. Implies `alloc`. |
| `alloc` | via `std` | Everything else, `no_std`: build with `default-features = false, features = ["alloc"]`. Large objects then use a B-tree index (O(log n) lookups; no hashing, so still immune to collision attacks). |
| `serde` | no | `Serialize` / `Deserialize` for [`Value`], [`JsString`], [`Array`], [`Object`] |
| `serde_json` | no | `From` conversions between [`Value`] and `serde_json::Value`, both directions |

Without `alloc` the crate is empty: every JSON value needs allocation.

Not offered, because the JavaScript operations work on a whole string:
reading from `std::io::Read` or async readers (read the text first, then
call [`parse_bytes`]; for untrusted input bound it with `Read::take`),
`tokio` / `futures-io` mirrors, `tokio-util` codecs and `bytes` support.
Output can already be streamed with [`stringify_to_writer`].

### Feature `serde`

Implements `Serialize` and `Deserialize` for `Value`, `JsString`, `Array` and
`Object`. Integer-valued numbers up to 2^53 serialise as `i64`, other
numbers as `f64`. Strings serialise lossily, because serde strings are UTF-8:
each lone surrogate becomes U+FFFD. Keys too, so two keys that differ only
in lone surrogates reach the serializer as the same key twice, in
ECMAScript order, and the format decides: `serde_json::to_value` keeps the
later member, `serde_json::to_string` writes both. Deserialising, a
repeated key keeps the last value at the first key's position (as
`JSON.parse` does). Maps always deserialise as objects, so with
`serde_json`'s `arbitrary_precision` feature on (which passes numbers to
`Deserialize` as a private one-member map), `serde_json::from_str::<Value>`
and `serde_json::from_value::<Value>` give such objects: convert with the
`serde_json` feature's `Value::from(&serde_json_value)` instead, which reads
the number text exactly. serde (de)serialisation recurses once per nesting
level, so it stops at [`SERDE_MAX_DEPTH`] (128, the limit `serde_json` uses)
with the serializer's or deserializer's error (`Some` and newtype wrappers
a deserializer nests count as levels too); deeper values are fine with
the crate's own (iterative) `parse` and `stringify`. For a JSON *data
format* (`to_string`, `from_str` on your own types), use `serde_json`.

### Feature `serde_json`

`serde_json::Value::from(&value)` and `Value::from(&serde_json_value)` (also
by value). The models differ, so the conversion is lossless only where both
can hold the same thing:

| This crate → `serde_json` | Result |
|---|---|
| integer-valued numbers within ±2^53, not `-0` | `i64` numbers (exact) |
| other finite numbers, including `-0` | `f64` numbers (exact; `-0.0` is kept) |
| `NaN`, `±Infinity` | `null` (what `JSON.stringify` writes) |
| strings with lone surrogates | each lone surrogate becomes U+FFFD |
| keys that become equal that way (`"\ud800"`, `"\ud801"`, `"\u{FFFD}"`) | one member: the one **later in ECMAScript order** wins, the others are dropped (with `preserve_order`, at the first one's position) |
| object member order | handed over in ECMAScript order (array-index keys first); `serde_json` without its `preserve_order` feature then sorts keys, losing the order |

| `serde_json` → this crate | Result |
|---|---|
| `u64` / `i64` beyond ±2^53 | rounded to the nearest double, as `JSON.parse` would |
| numbers under `serde_json`'s `arbitrary_precision` | read from their text as `JSON.parse` would: `1e400` → `Infinity`, `1e-400` → `0`, `-0` → `-0` |
| object member order | insertion order of the `serde_json` map; array-index keys then iterate first, as in JavaScript |
| everything else | exact |

```rust
# #[cfg(feature = "serde_json")] {
use utilify_js_json::{Value, json_parse};

let v = json_parse(r#"{"x": [1e400, -0, "\ud800"]}"#).unwrap();
let j = serde_json::Value::from(&v);
assert_eq!(j["x"][0], serde_json::Value::Null);
assert_eq!(j["x"][2], "\u{FFFD}");
assert_eq!(Value::from(&j)["x"][1], Value::Number(-0.0));

// Lossy keys can collide: the later member wins.
let v = json_parse(r#"{"\ud800": 1, "\ud801": 2}"#).unwrap();
assert_eq!(serde_json::Value::from(&v), serde_json::json!({"\u{FFFD}": 2}));
# }
```

Both directions are iterative, so deep values convert on small stacks: owned
input is taken apart child by child, and members replaced by a key
collision are dismantled iteratively. (Dropping a deep `serde_json::Value`
you own still recurses, inside `serde_json`.)

## Limits

| Limit | Default | Option |
|---|---|---|
| nesting depth | 1024 ([`DEFAULT_MAX_DEPTH`]) | [`ParseOptions::max_depth`] (`usize::MAX` disables) |
| serde nesting depth (feature `serde`) | 128 ([`SERDE_MAX_DEPTH`]) | fixed: serde recurses, so this bounds the stack |

Memory is linear in the input and work is linear in the input. Error
messages in `JSON.parse` mode quote at most 20 UTF-16 units of the input and
count positions without copying it. [`stringify_to_fmt`] and
[`stringify_to_writer`] convert strings in chunks of a few KiB (never
splitting a surrogate pair) and iterate objects without per-member scratch
(objects keep an ordered index of their array-index keys), so their memory
beyond the sink is bounded.
Number tokens are normalised in one pass, and object lookups use a hash index with
a random seed (`std`) or a B-tree (`no_std`).

## Errors

[`Error`] is `#[non_exhaustive]`, `Clone + Eq + Send + Sync + 'static`, and
implements `core::error::Error`. Every variant carries a [`Position`]
(offset, line, column); [`Error::kind`] gives a field-less [`ErrorKind`];
[`Error::is_eof`] tells truncated input apart; with `std`,
`std::io::Error::from(err)` is `UnexpectedEof` or `InvalidData`.

## Testing

The tests include RFC 8259 and ECMA-262 vectors, the [JSONTestSuite] parsing
files (MIT licence, stored with their licence under `tests/fixtures/`), and
reference fixtures recorded from Node.js 24 by
`tools/reference/js-json/generate.mjs`: `JSON.parse` results and error
messages, `JSON.stringify` output, `String()` and `Number.prototype.toString`,
and `JSON.parse` of number tokens up to a million digits long. Number
conversion is also checked against an exact big-rational model (long zero
runs, compensating exponents, range edges, halfway cases). They also include
property tests, cargo-fuzz targets (`parse`, `roundtrip`, `serde_json`),
and deep-nesting tests on a 512 KiB stack. The `serde_json` conversions are
checked against `serde_json` itself (used as a black-box oracle) on every
JSONTestSuite `y_` file.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.

[RFC 8259]: https://www.rfc-editor.org/rfc/rfc8259
[ECMA-404]: https://ecma-international.org/publications-and-standards/standards/ecma-404/
[JSONTestSuite]: https://github.com/nst/JSONTestSuite
[`Value`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.Value.html
[`Value::to_js_string`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.Value.html#method.to_js_string
[`JsString`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.JsString.html
[`Array`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.Array.html
[`Object`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.Object.html
[`ParseOptions`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.ParseOptions.html
[`ParseOptions::JSON_PARSE`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.ParseOptions.html#associatedconstant.JSON_PARSE
[`Indent`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.Indent.html
[`Error`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.Error.html
[`SyntaxErrorKind`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.SyntaxErrorKind.html
[`Position`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.Position.html
[`parse`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.parse.html
[`parse_bytes`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.parse_bytes.html
[`parse_utf16`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.parse_utf16.html
[`json_parse`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.json_parse.html
[`stringify`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.stringify.html
[`stringify_pretty`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.stringify_pretty.html
[`stringify_to_js_string`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.stringify_to_js_string.html
[`stringify_into`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.stringify_into.html
[`number_to_string`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.number_to_string.html
[`array_index`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.array_index.html
[`ErrorKind`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.ErrorKind.html
[`Error::kind`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.Error.html#method.kind
[`Error::is_eof`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/enum.Error.html#method.is_eof
[`Result`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/type.Result.html
[`DEFAULT_MAX_DEPTH`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/constant.DEFAULT_MAX_DEPTH.html
[`ParseOptions::max_depth`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/struct.ParseOptions.html#method.max_depth
[`stringify_to_fmt`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.stringify_to_fmt.html
[`stringify_to_writer`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/fn.stringify_to_writer.html
[`serde_json`]: https://docs.rs/serde_json
[`SERDE_MAX_DEPTH`]: https://docs.rs/utilify-js-json/latest/utilify_js_json/constant.SERDE_MAX_DEPTH.html
