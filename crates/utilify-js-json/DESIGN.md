# utilify-js-json design

## Scope

General-purpose JSON in Rust is `serde_json`, which implements RFC 8259 (its
departures from the RFC are choices the RFC allows: a depth limit,
rejecting overflowing numbers, rejecting a BOM and lone-surrogate escapes).
This crate deliberately does **not** duplicate it. It covers what
`serde_json` does not: exact ECMAScript `JSON.parse` / `JSON.stringify`
semantics, with a strict RFC 8259 mode over the same grammar.

Specifications:

- RFC 8259 §2–§9 and ECMA-404 2nd edition: the grammar, strict by default.
- ECMA-262 (ECMAScript 2025): §25.5.1 `JSON.parse` (without reviver),
  §25.5.2 `JSON.stringify` (without replacer / `toJSON`; `space` supported),
  §6.1.6.1.20 `Number::toString`, §7.1.17 `ToString`, §10.1.11.1 property
  order, §6.1.4 UTF-16 strings.
- V8 (Node.js 24) `SyntaxError` messages, observed black-box.

Out of scope, and why:

- **A general JSON value model, serde data format, streaming pull parser,
  I-JSON profile, JSON text sequences / NDJSON.** `serde_json` (and crates
  around it) cover them; general JSON in this workspace goes through serde
  / `serde_json`. (An earlier plan to add them here was dropped.)
- **Reading from `io::Read`, async (`tokio`, `futures-io`), `tokio-util`
  codecs, `bytes`.** `JSON.parse` takes a complete string, and V8's
  messages quote the whole input, so there is no streaming form; callers
  read the text and call `parse_bytes`. Output does stream
  (`stringify_to_fmt`, `stringify_to_writer`), which covers the `io::Write`
  side; a `BufMut` user can call `BufMut::writer()`.
- **Reviver / replacer / `toJSON`.** They are JavaScript callbacks on
  JavaScript objects; a JSON value has none.

## Public API (after)

All items that other workspace crates use are unchanged (same paths, same
behaviour). Additions are marked `+`.

```text
Value, Array, Object, Iter, IterMut, ObjectKey, JsString, LoneSurrogateError
ParseOptions   STRICT | JSON_PARSE; max_depth, allow_bom, allow_infinity,
               allow_lone_surrogates, reject_lone_surrogate_escapes, js_messages;
               parse, parse_bytes, parse_utf16, parse_js_string; depth_limit
             + allows_bom, allows_infinity, allows_lone_surrogates,
               rejects_lone_surrogate_escapes, has_js_messages; #[must_use]
parse, parse_bytes, parse_utf16, json_parse, DEFAULT_MAX_DEPTH
stringify, stringify_pretty, stringify_to_js_string, stringify_into, Indent
             + stringify_to_fmt (fmt::Write), stringify_to_writer (io::Write, std)
number_to_string, array_index
Error (enum, #[non_exhaustive]; variants unchanged), Position, SyntaxErrorKind
             + Error::kind() -> ErrorKind, Error::is_eof(), Result<T, E = Error>,
               From<Error> for std::io::Error (std), Position: Default
serde        Serialize / Deserialize for Value, JsString, Array, Object (unchanged)
           + serde_json: From<&Value>/From<Value> for serde_json::Value and back
```

`Error` stays an enum with public variants (each carrying its `Position`)
because the variants are part of the existing API; `kind()` gives the
standard's field-less category. It has no `io` variant: the crate does no
input I/O, and `stringify_to_writer` returns `std::io::Result`.

## Feature flags

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `stringify_to_writer`, `From<Error> for io::Error`, random-seeded hash index; implies `alloc` |
| `alloc` | via `std` | the whole crate in `no_std` (B-tree index for large objects, since there is no randomness for a hash seed) |
| `serde` | no | `Serialize` / `Deserialize` impls |
| `serde_json` | no | conversions to / from `serde_json::Value` |

`tokio`, `futures-io`, `tokio-util` and `bytes` are omitted (see Scope).
Without `alloc` the crate compiles to nothing (every value allocates).

Dependencies: `ryu-js` (`no_std`, shortest-digit `f64` formatting in
ECMAScript form, maintained by the Boa project) as before; `serde` and
`serde_json` from the workspace table, optional. Dev: `serde_json` with
`float_roundtrip` as a black-box oracle.

## Resource limits

- `max_depth` (default 1024, `usize::MAX` disables): the only limit;
  everything is iterative, so it bounds work, not stack.
- Memory is linear in the input; work is linear (number tokens normalised in
  one pass, any length; object index hashed with a random seed, or a
  B-tree).
- `Object` keeps its array-index keys in a `BTreeMap<u32, position>`
  maintained on insert (amortised O(log n) for an array-index key,
  amortised O(1) otherwise) and on remove (O(n) with `std`, O(n log n)
  without: the later entries shift and the key index is rebuilt), so
  `Object::iter` yields ECMAScript order without allocating; the streaming
  writers' scratch is therefore bounded for any object width. `iter_mut` and
  the consuming iterator still build an order vector (they hand out owned or
  mutable entries in a non-storage order).
- `serde` (de)serialisation recurses once per level (serde's design), so
  the impls carry the depth (a counted `Serialize` adapter, a
  `DeserializeSeed` per element, `visit_some` / `visit_newtype_struct`
  included; `Some` and newtype wrappers count as levels, like containers)
  and stop at `SERDE_MAX_DEPTH` = 128 (as `serde_json`) with the
  serde error. Tested on a 512 KiB stack in debug and release builds:
  128 levels succeed, 129 to 1,000,000 fail cleanly. The
  `serde_json` conversions are iterative, consume owned input child by
  child and dismantle members replaced by lossy key collisions iteratively.
- `JSON.parse`-mode messages copy at most 20 UTF-16 units of the input
  (positions are counted, not copied); the streaming writers convert in
  chunks of 2048 code units (plus one to keep a surrogate pair together).
  Both are checked with a counting allocator (`utilify-alloc-counter`).
- `Deserialize for Value` reserves at most 32 KiB of elements from a size hint.

## serde_json details

- Key collisions after the lossy UTF-16 → UTF-8 key conversion: the member
  later in ECMAScript order wins (`serde_json::Map::insert` semantics);
  through `serde`, both keys reach the serializer and the format decides.
- `arbitrary_precision`: `serde_json::Number` values are read from their
  text with the crate's exact `JSON.parse` number conversion (integers via
  `as_i64` / `as_u64`, with `-0` special-cased), using only `Number`'s
  public API (its `Display` is the exact token under that feature). The
  generic `Deserialize for Value` does not interpret `serde_json`'s private
  number map (an unstable internal, and indistinguishable from a real
  object with that key): it stays an object, and the docs direct
  `arbitrary_precision` users to the `From` conversions. CI covers this by
  running the tests with `--features serde,serde_json,serde_json/arbitrary_precision`
  (no crate feature is exposed for it, so it can't leak into other crates
  through feature unification).

## Migration

None needed: nothing was removed or renamed. `Error::position()` still
returns `Position`.

## Test plan

- Existing: RFC 8259 / ECMA-262 vectors, JSONTestSuite (`y_`/`n_`/`i_`,
  MIT, provenance in `tests/fixtures/JSONTestSuite/SOURCE.md`), Node.js 24
  differential fixtures, exact big-rational number model, property tests,
  512 KiB-stack deep nesting.
- New: `serde_json` conversions (documented losses, exactness, ECMAScript
  order, 512 KiB stack at the depth limit, agreement with `serde_json` on
  every `y_` file), streaming writers equal to `stringify_pretty` and
  error propagation, `ErrorKind` / `io::Error` conversion, the whole suite
  under `--no-default-features --features alloc` (B-tree index).
- Fuzz: `parse`, `roundtrip` (existing), `serde_json` (new; the
  `serde_json` text re-parse oracle only below its 128-level recursion
  limit, conversions at any depth), ≥ 120 s each.
- Feature checks and MSRV 1.85 for every combination.
