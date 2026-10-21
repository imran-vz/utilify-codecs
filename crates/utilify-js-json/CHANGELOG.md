# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0] - Unreleased

### Added

- First release: `Value`, `JsString` (UTF-16), `Array`, `Object`
  (ECMAScript property order), strict RFC 8259 parser and `JSON.parse`
  (V8) compatibility mode with V8 error messages, `JSON.stringify` output,
  `Number.prototype.toString`, ECMAScript `ToString`, stack-safe drop, clone,
  equality and printing.
- `serde` feature: `Serialize` / `Deserialize` for the value types.
- `serde_json` feature: `From` conversions between `Value` and
  `serde_json::Value` in both directions, iterative, with the losses
  documented (non-finite numbers → `null`, lone surrogates → U+FFFD, key
  order handed to `serde_json`'s map).
- `stringify_to_fmt` and (`std`) `stringify_to_writer`: stream
  `JSON.stringify` output to a `fmt::Write` / `io::Write`.
- `Error::kind()` with a field-less `ErrorKind`, `Error::is_eof()`, the
  `Result` alias, `From<Error> for std::io::Error`, and getters on
  `ParseOptions` (`allows_bom`, `allows_infinity`, …).
- `no_std` + `alloc` support (`default-features = false, features =
  ["alloc"]`); large objects then use a B-tree index.
- README guidance on when to use `serde_json` instead.

### Fixed

- The `serde` impls of `Value`, `Array` and `Object` stop at
  `SERDE_MAX_DEPTH` (128, new constant) levels with the serializer's or
  deserializer's error instead of overflowing the stack (they recurse once
  per level; `Some` and newtype wrappers count as levels).
- The `serde_json` conversions read number tokens of any length exactly
  (a 64 MiB cutoff used to give `null`).
- `Object::iter` (and so `JSON.stringify` output, `keys`, `values`,
  equality) no longer builds ordering vectors when the object has
  array-index keys: the object keeps those keys in an ordered index, updated
  on insert and remove, and iteration borrows it.

- `serde_json` conversions no longer overflow small stacks on deep input:
  owned input is consumed iteratively, and members replaced by a lossy key
  collision are dismantled iteratively. The collision policy (the member
  later in ECMAScript order wins) is documented and tested, for `serde` too.
- The `serde_json` conversions read `arbitrary_precision` numbers as
  `JSON.parse` reads their text (`1e400` → `Infinity`, `1e-400` → `0`,
  `-0` → `-0`) instead of giving `null`. The generic `Deserialize` keeps
  maps as objects and does not interpret `serde_json` internals.
- `JSON.parse`-mode error messages no longer copy the whole input (a
  16 MiB input allocated about 45 MB); they use a bounded window.
- The streaming writers convert long strings in bounded chunks instead of
  one temporary of the string's size.
- `Deserialize for Value` reserves at most 32 KiB of elements from a size hint.

- Number tokens with very long digit runs and large compensating exponents
  (such as `1` followed by a million zeros and `e-1000001`) now parse to the
  correctly rounded double instead of a wrong value, `Infinity` or `0`.
