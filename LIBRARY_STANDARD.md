# Library standard

Every crate in this repository is a general-purpose, open-source Rust library.
Utilify is one consumer; nothing in a crate may depend on, mention or be shaped
by it beyond one "built for Utilify" line in the README, if any. Another
application must be able to `cargo add` a crate and use it without surprises.

This standard extends [CRATE_GUIDE.md](CRATE_GUIDE.md) (clean-room, spec-first,
no `unsafe`, never panic, bounded resources, testing). Where they differ, this
file wins.

## 1. Follow the specification exactly

- Name the specification and version the crate implements (RFC 8259 and
  ECMA-404 for JSON, RFC 8949 for CBOR, the MessagePack specification, Apache
  Avro 1.12, ITU-T X.690, RFC 4180, YAML 1.2.2, and so on) and cite sections
  in code and docs.
- The default behaviour is the specification's. Lenient or compatibility
  behaviour is opt-in, named after what it does (not after another library),
  and documented with the clause it relaxes.
- Cover the whole specification unless the README states what is out of scope
  and why. A crate named after a format must not silently implement only the
  slice one application needed.
- Use the specification's official conformance material where it exists
  (appendix vectors, interop files, test suites) and keep differential tests
  against independent implementations on valid input.

## 2. Fit the Rust ecosystem

Offer the integrations a Rust developer expects for this kind of crate, behind
feature flags, and say in `DESIGN.md` why any expected one is omitted.

| Feature | Meaning |
|---|---|
| `std` (default) | `std::io` integration, `std::error::Error`. |
| `alloc` | `no_std` + `alloc` build of the core encoder/decoder, wherever the format allows. `core::error::Error` is used for errors. |
| `serde` | Data formats: a full serde data format (`to_vec`, `to_writer`, `to_string` where textual, `from_slice`, `from_reader`, `from_str`, plus public `Serializer` / `Deserializer` types, borrowed (zero-copy) deserialisation where the format allows). Value types: `Serialize` / `Deserialize`. Encodings (Base58, hex, …): `serde` helper modules for `#[serde(with = "…")]`. |
| `serde_json` | Conversions between the crate's value type and `serde_json::Value`, only where the specification defines (or there is an unambiguous) JSON mapping. |
| `tokio` | Async counterparts of the streaming APIs over `tokio::io::AsyncRead` / `AsyncWrite`. |
| `futures-io` | The same over `futures_io::AsyncRead` / `AsyncWrite` (runtime-agnostic). |
| `tokio-util` | `tokio_util::codec::{Encoder, Decoder}` for formats that frame or stream messages (CBOR sequences, MessagePack streams, COBS frames, TLV records, Avro single-object messages, …). |
| `bytes` | `Buf` / `BufMut` support where it removes copies. |

Feature names are exactly these when they mean these things. Additional
features (codecs such as `deflate`, `snappy`, `zstd`; optional mapping tables)
are fine when documented. `cargo check` must pass for `--no-default-features`
(plus `--features alloc` where supported), for each feature alone, and for
`--all-features`.

## 3. API shape

- **Sync first, async mirrors it.** Slice and `&str` APIs; `_into` variants
  that append to a caller's buffer; streaming over `std::io::Read` /
  `std::io::Write` (and `core::fmt::Write` for text output) that works in
  bounded memory; adapters such as `EncoderWriter` / `DecoderReader` for
  byte encodings. Async APIs mirror the sync ones name for name, use the same
  options and limits, never spawn tasks, and do not tie the core to a runtime.
- **Cooperative async:** an async `poll_*` must return after a bounded amount
  of work. A loop that can keep consuming always-ready input without producing
  output (skipped characters, ignored whitespace, empty frames) needs a
  per-poll budget: when it is spent, wake the task and return `Pending`,
  keeping the decoder state. The budget is created once per public `poll_*`
  call, shared by every internal loop in that call (drain, then flush, then
  shutdown), and charged for every inner call — successful short reads and
  writes as well as `Interrupted` — so an always-ready reader or a writer
  that accepts one byte at a time cannot keep one poll running.
  Exception: caller-typed serde deserialisation (`T: Deserialize`) cannot be
  suspended between visitor calls. Async readers frame the message
  cooperatively, then may run that deserialisation in one step, provided the
  message is bounded by a documented finite limit, the method's docs say so,
  and a frame-only method (returning the raw message bytes or the crate's own
  value type, both cooperative) is offered so callers can deserialise
  elsewhere (e.g. `spawn_blocking`). Everything else (framing, validation,
  building the crate's own value type, finishing containers) is budgeted.
  Symmetrically, the work done inside a caller's `T: Serialize` (including
  this crate's own value types when they are used through a generic `T`)
  runs synchronously and is not bounded by the writer or codec, which bound
  only what they accept and emit; crate-owned value types must then offer
  a bounded typed path (a typed writer/codec or `serialize_with(&options)`),
  and the generic path's docs must say so.
  Likewise, `tokio_util::codec::Decoder::decode` / `Encoder::encode` are
  synchronous by contract: a codec may process one frame in one call,
  provided the frame is bounded by a documented finite limit (sized so
  the per-frame work stays small by default), the codec docs say so, and a
  frame-only codec (raw message bytes) is offered for callers who decode
  elsewhere.
  Allowed: amortised growth of a buffer the crate owns (`Vec`/`String`/
  `VecDeque` doubling), whose occasional reallocation copy is a memcpy of
  already-validated data, linear in total over the operation, and bounded by
  a documented finite limit. Element-wise work (validating, converting,
  cloning, dropping, comparing) is never covered by this allowance.
- **Reserve from validated work, not claimed size:** never reserve output
  capacity from an input's length (or a declared length) before validating
  it; cap the first reservation (e.g. 4–64 KiB) and grow as validated output
  is produced. Capping the argument to `Vec::reserve` is not enough: a
  caller's non-empty `Vec` would still double its capacity, so don't grow the
  caller's buffer before validated output needs the room (decode into a small
  local buffer and extend from it). On error, `_into` APIs that append to a caller's `Vec` or
  `String` restore its length and contents exactly; its capacity may have
  grown only to hold output that was validated before the error (bounded by
  the input processed), never from a declared length or unvalidated input. `_to_slice` APIs that write into a
  fixed `&mut [u8]` may leave its contents unspecified on error (as the
  `base64` crate does); say so in their docs.
- **serde and foreign value types:** `SeqAccess`/`MapAccess::size_hint` must
  not come from a declared length (bounding it by remaining input still
  multiplies across nesting levels): return `None` or a small constant.
  `serde_json::Value` (and similar third-party trees) drop and stringify
  recursively, so conversions must dismantle them iteratively on every path,
  including error and replacement paths, or refuse nesting beyond a safe
  depth.
- **Private serde protocols** (a value type that gets special treatment from
  the crate's own Serializer/Deserializer, like `serde_json::value::RawValue`):
  signal it with a reserved `newtype_struct` name starting with
  `$<crate_name>::` (documented as reserved), never with map keys, data
  values or `core::any::type_name`. Carry every piece of metadata as data
  inside the payload (e.g. a tuple `(unused_bits, bytes)`), never in the name,
  so foreign formats (serde_json, bincode, ciborium) round-trip the value
  through its ordinary representation. The crate's own serializer checks the
  payload shape and returns an error (no state change) when a type using the
  reserved name sends anything else; any state the protocol sets is scoped to
  that one payload.
- **Cancellation:** every async method documents whether it is cancel-safe.
  Progress (bytes already accepted by the inner writer, input already
  consumed) lives in the adapter, not in a future's local state, so dropping
  a future never duplicates or loses data silently.
- **Async writers stream:** they write as they encode, with a bounded internal
  buffer; never encode a whole value into memory first unless a documented
  finite limit applies.
- **I/O trait contracts:** a `Write::write` that returns `Err` has accepted
  none of that call's bytes (roll back, or return the accepted count first and
  the error on the next call); finalisation (`finish`, `shutdown`, `close`,
  `flush`) that fails because of the *data* (a codec error: invalid trailing
  input, unencodable text) keeps failing on retry with the same error, while a
  failure of the *wrapped* reader/writer (an `io::Error`) may be retried, like
  `std::io::BufWriter`: the retry redoes all outstanding work and returns `Ok`
  only once every byte has really been written — never `Ok` with output
  silently dropped; encoders validate
  options and limits before touching the destination, and never produce
  output their own decoder would reject under the same options.
- **Zero-copy where it is natural:** borrowed decoders (`&'de str`,
  `&'de [u8]`, `Cow`), `Value` types that can borrow.
- **Options:** `#[non_exhaustive]` structs or builders with `const fn`
  setters, `Default`, and named presets for the specification's profiles.
  Resource limits keep finite defaults.
- **Extension points** where the specification has them, as traits or
  registries: CBOR tags, MessagePack extension types, Avro logical types and
  codecs, AMF externalizable classes, custom alphabets, and so on.
- **Standard traits** on public types where meaningful: `Debug`, `Clone`,
  `Copy`, `PartialEq`, `Eq`, `Hash`, `Default`, `Display` / `FromStr`,
  `From` / `TryFrom`, `AsRef`, `IntoIterator`. `#[must_use]` on pure functions
  and builders. `Send + Sync` for everything that can be.
- **Small, stable surface:** private modules, deliberate re-exports, no public
  dependency types except those of the integration features. Every public item
  documented.

## 4. Errors

- One error type per direction or per crate, `#[non_exhaustive]`, with a
  `kind()` accessor (`#[non_exhaustive]` enum) and the position (byte offset,
  and line/column for text formats).
- `Display`, `Debug`, `core::error::Error` (with `source()` for wrapped
  errors), `Send + Sync + 'static`, `Clone` and `PartialEq` where the payload
  allows.
- I/O APIs return an error that wraps `std::io::Error` (kept as `source()`),
  and the crate provides `From<Error> for std::io::Error` where that is the
  natural conversion.
- With `serde`: implement `serde::ser::Error` / `serde::de::Error`.
- `type Result<T, E = Error>` alias. No panics, no `unwrap` on input.
- No mandatory error-library dependency; errors are written by hand.

## 5. Packaging and documentation

- `Cargo.toml`: `description`, `keywords` (≤ 5), `categories`, `readme`,
  `documentation`, `rust-version`, anchored `include`, and
  `[package.metadata.docs.rs] all-features = true` with
  `rustdoc-args = ["--cfg", "docsrs"]`; `#![cfg_attr(docsrs, feature(doc_cfg))]`
  so feature-gated items are labelled.
- Crate docs and README: what it is, the specification, a quick start, a
  feature table, one example per integration, limits and their defaults,
  MSRV, licence. `examples/` holds runnable examples for the main
  integrations. `CHANGELOG.md` in Keep a Changelog form.
- MSRV 1.85 for the library with every feature combination (no let-chains).
  Dev-dependencies may need newer Rust.

## 6. Quality gates (per crate)

`cargo fmt --check`; `cargo clippy --all-targets --all-features -D warnings`
and clippy for `--no-default-features`; `cargo test --all-features` and
default-feature tests; `cargo doc --all-features` with `-D warnings`;
`cargo +1.85 check --lib` for `--all-features` and `--no-default-features`;
the feature checks in section 2; fuzz targets (serde and streaming paths
included) for at least 120 s each; `cargo package --list`.
