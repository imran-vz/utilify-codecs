# utilify-yaml-emit

A **YAML 1.2.2 emitter** for Rust. It writes YAML text; it does **not**
parse YAML (use a YAML parser for that). Feed it any `serde::Serialize`
value, a stream of events, or a `utilify_js_json::Value`, and it writes YAML
whose every scalar reads back as the same value.

- **Specification:** [YAML 1.2.2](https://yaml.org/spec/1.2.2/), presentation
  (chapters 5 to 9: scalar styles, block and flow collections, quoting,
  node properties, documents) and tag resolution (chapter 10). Quoting
  follows the core schema by default, with a YAML 1.1-safe profile.
- **Safe scalars.** Every string gets a style (plain, `'single'`,
  `"double"`, literal `|`, folded `>`) that reads back as that exact string.
  Strings that a schema would resolve to another type (`true`, `null`,
  `0x1F`, `1e3`, `.inf`) are quoted; with `Schema::Yaml11Safe` also YAML 1.1
  types (`yes`, `on`, `y`, `0777`, `1:20`, `2001-12-14`, `<<`), which many
  parsers still apply.
- **General.** serde `Serializer` (structs, enums, maps with non-string
  keys, bytes, `i128`/`u128`, floats), an event API with anchors, aliases,
  tags and style requests, multi-document streams, `core::fmt::Write`,
  `std::io::Write` and async (tokio, futures-io) sinks, `no_std` + `alloc`.
- **Bounded.** The emitter is iterative, nesting depth is limited (1024 by
  default), work is linear in the output, and output is written as it is
  produced.

Built for Utilify, usable anywhere.

## Quick start

```toml
[dependencies]
utilify-yaml-emit = "0.1"
```

```rust
use serde::Serialize;
use utilify_yaml_emit::{to_string, to_string_with, Options};

#[derive(Serialize)]
struct Service {
    name: String,
    ports: Vec<u16>,
    debug: bool,
    note: Option<String>,
}

let s = Service {
    name: "yes".into(),
    ports: vec![80, 443],
    debug: false,
    note: Some("line 1\nline 2\n".into()),
};
assert_eq!(
    to_string(&s)?,
    "name: yes\nports:\n  - 80\n  - 443\ndebug: false\nnote: |\n  line 1\n  line 2\n"
);
// For YAML 1.1 parsers (PyYAML, ruamel.yaml, libyaml-based tools), where
// `yes` is a boolean:
assert!(to_string_with(&s, &Options::YAML_1_1_SAFE)?.starts_with("name: 'yes'\n"));
# Ok::<(), utilify_yaml_emit::Error>(())
```

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `Emitter::from_io`, `IoWriter`, `to_writer`, `ErrorKind::Io`, `From<Error> for std::io::Error` |
| `alloc` | with `std` | `no_std` builds (`--no-default-features --features alloc`); the crate always needs an allocator |
| `serde` | yes (\*) | `Serializer`, `to_string`, `to_string_with`, `to_string_into`, `to_fmt`, `to_vec`, `to_writer` |
| `utilify-js-json` | no | `to_yaml`, `to_yaml_with`, `to_yaml_into` for `utilify_js_json::Value`, `KeyOrder` |
| `tokio` | no | `tokio::Emitter` over `tokio::io::AsyncWrite` (implies `std`) |
| `futures-io` | no | `futures_io::Emitter` over `futures_io::AsyncWrite` (implies `std`) |

(\*) A deliberate deviation from the usual "`std` only" default: writing
Rust values is the main use of an emitter and serde is a light dependency.
`default-features = false, features = ["std"]` drops it.

`serde_json::Value` (or any other value type) needs no feature: it is
`Serialize`.

## Integrations

### serde

```rust
use std::collections::BTreeMap;
use serde::Serialize;
use utilify_yaml_emit::{EnumFormat, Options, Serializer, to_string, to_string_with};

#[derive(Serialize)]
enum Shape { Point, Circle { r: f64 } }

let shapes = vec![Shape::Point, Shape::Circle { r: 1.0 }];
assert_eq!(to_string(&shapes)?, "- Point\n- Circle:\n    r: 1.0\n");
let tagged = Options::YAML_1_2.enums(EnumFormat::Tag);
assert_eq!(to_string_with(&shapes, &tagged)?, "- Point\n- !Circle\n  r: 1.0\n");

// Non-string keys are YAML nodes: scalars stay typed, collections become
// explicit keys.
let m = BTreeMap::from([((1, 2), "pair")]);
assert_eq!(to_string(&m)?, "? - 1\n  - 2\n: pair\n");

// One `Serializer`, several documents.
let mut ser = Serializer::new(String::new());
1u8.serialize(&mut ser)?;
"two".serialize(&mut ser)?;
assert_eq!(ser.finish()?, "1\n---\ntwo\n");
# Ok::<(), utilify_yaml_emit::Error>(())
```

The serde `Serializer` is synchronous: it writes as the value's
`Serialize` implementation calls it, and the work inside that
implementation (and serde's own recursion) is the caller's, not bounded
by the emitter beyond `recursion_limit` and the event limits. There is no
async serde path; the async emitters take events.

How the serde data model maps to YAML:

| serde | YAML |
|---|---|
| `bool`, integers (`i8`..`i128`, `u8`..`u128`) | `true`, `-3`, `340282366920938463463374607431768211455` |
| `f32`, `f64` | shortest round-trip digits, always with a `.` so they read back as floats under both schemas: `1.0`, `0.1`, `1.0e+21`, `-0.0`, `.nan`, `.inf`, `-.inf` |
| `char`, `str` | string scalar, style chosen automatically |
| bytes | `BytesFormat::Sequence` (default): a sequence of integers; `BytesFormat::Binary`: `!!binary` base64 |
| `()`, unit struct, `None` | `null` |
| `Some(x)`, newtype struct | `x` |
| sequences, tuples, tuple structs | sequence |
| maps, structs | mapping; keys are full nodes (`1: a`, `null: b`, `? [1, 2]` for collections) |
| unit variant | its name, `Point` |
| other variants | `EnumFormat::Map` (default, the serde convention): `{Circle: {r: 1.0}}`; `EnumFormat::Tag`: `!Circle {r: 1.0}`, the form serde_yaml 0.9 reads (a variant directly inside a tagged variant uses the map form) |

### Events

```rust
use utilify_yaml_emit::{Collection, CollectionStyle, Emitter, Event, Scalar, ScalarStyle, Tag};

let mut e = Emitter::new(String::new());
e.emit(Event::MappingStart(Collection::new()))?;
e.emit(Scalar::str("base"))?;
e.emit(Event::MappingStart(Collection::new().anchor("b").style(CollectionStyle::Flow)))?;
e.emit(Scalar::str("x"))?;
e.emit(Scalar::int(1))?;
e.emit(Event::MappingEnd)?;
e.emit(Scalar::str("copy"))?;
e.emit(Event::Alias("b"))?;
e.emit(Scalar::str("when"))?;
e.emit(Scalar::str("2001-12-14").tag(Tag::Yaml("timestamp")))?;
e.emit(Scalar::str("quoted"))?;
e.emit(Scalar::str("text").style(ScalarStyle::DoubleQuoted))?;
e.emit(Event::MappingEnd)?;
assert_eq!(
    e.finish()?,
    "base: &b {x: 1}\ncopy: *b\nwhen: !!timestamp 2001-12-14\nquoted: \"text\"\n"
);
# Ok::<(), utilify_yaml_emit::Error>(())
```

- A node event outside a document starts one; a node after a complete root
  starts the next document. `Event::DocumentStart` / `DocumentEnd` are
  needed only for empty documents.
- Mapping children alternate key and value; keys may be any node.
- A **style request** (`ScalarStyle`, `Chomping`, `CollectionStyle`) is
  used when it reads back as the same value in that place, and replaced by
  the automatic choice otherwise (plain `true`, a literal scalar in a flow
  collection, single quotes around a control character). So requests never
  break the round trip. With `StyleMode::Require` or `StyleMode::Trusted` a
  scalar request is written exactly or fails (see [Exact scalar
  styles](#exact-scalar-styles)).
- Anchors (`&a`) and alias names are checked against `ns-anchor-char`
  (§6.9.2); tags are written as `!local`, `!!yaml` or `!<verbatim>` with
  `%`-encoding of characters the form does not allow (§6.8.1).
- Aliases must name an anchor defined earlier in the same document (§7.1),
  otherwise `ErrorKind::UndefinedAlias`. Verbatim tags must be a local tag
  (`!x`) or, as written (after escaping), a URI matching RFC 3986 `URI`
  (`!<!>`, `!<$:?>` and `!<https://[invalid>` fail with
  `ErrorKind::InvalidTag`; Example 6.25). Brackets are only valid around
  an IP literal host.
- Equal scalar keys in one mapping fail with `ErrorKind::DuplicateKey`
  (§3.2.1.1). Keys compare as a parser reads the written scalar, by
  expanded tag and canonical value as separate fields (§3.2.1.3):
  untagged strings, `!` and `!!str` are all `tag:yaml.org,2002:str`;
  scalars with a core schema tag (`null`, `bool`, `int`, `float`),
  explicit or resolved, compare by value whatever event produced them
  (`Float(0.1)` = `Float32(0.1)` = `"0.1"` tagged `!!float`; `Int(1)` =
  `"0x1"` tagged `!!int`; `1` and `1.0` differ; all NaNs are one key,
  `.nan`); other tags compare by text. Integers compare at any size across
  radices (`2^128` written in decimal, `0x` or `0o` is one key); a decimal
  integer key of more than 10,000 digits, or any typed (`int`, `float`,
  `null`, `bool`) key of more than 16 Ki characters, fails with
  `ErrorKind::KeyTooLarge` (its `measure` says which limit). String keys longer than 16 Ki characters are
  compared by a SHA-256 digest of their text (computed while they are
  read), so their text is not kept. This keeps the scalar keys of each
  open mapping; `Options::unique_keys(false)` turns it off for streaming
  very wide mappings whose keys are known to be unique.
- Events in the wrong order (a `MappingEnd` after a key, a `SequenceEnd`
  closing a mapping, ...) fail with `ErrorKind::UnexpectedEvent`; after
  any such error the emitter repeats that error. An I/O error of an
  `Emitter::from_io` sink does not stop it (like `std::io::BufWriter`):
  - `ErrorKind::Io`: the event was taken and the unwritten part of its
    output is kept; do not emit it again.
  - `ErrorKind::OutputPending`: output kept from an earlier error still
    could not be written, so this event was refused; emit it again.
  - `Emitter::events()` counts taken events, and `flush` retries the kept
    output. At most one event's output is ever kept.

### Exact scalar styles

For reproducing a given layout (another dumper's output, a style guide),
a scalar's style can be **required** instead of preferred. It is then
written exactly, or the event fails with `ErrorKind::StyleNotAllowed {
requested, reason }` and nothing is written for it (the emitter stops, as
for any event error).

```rust
use utilify_yaml_emit::{
    Chomping, Collection, Emitter, ErrorKind, Event, Options, Scalar, ScalarStyle, StyleMode,
    StyleRefusal,
};

// An adapter's policy decides every style; the emitter applies it verbatim.
fn exact<'a>(text: &'a str, style: ScalarStyle) -> Scalar<'a> {
    Scalar::str(text).style(style).style_mode(StyleMode::Require)
}
// Plain text whose meaning the caller vouches for (here: numbers).
fn trusted(text: &str) -> Scalar<'_> {
    Scalar::str(text).style(ScalarStyle::Plain).style_mode(StyleMode::Trusted)
}

let mut e = Emitter::with_options(String::new(), Options::YAML_1_2.indent(2));
e.emit(Event::MappingStart(Collection::new()))?;
e.emit(exact("name", ScalarStyle::DoubleQuoted))?;
e.emit(exact("Ada", ScalarStyle::SingleQuoted))?;
e.emit(exact("big", ScalarStyle::Plain))?;
e.emit(trusted("1.e+21"))?; // a float to the reader
e.emit(exact("script", ScalarStyle::Plain))?;
e.emit(exact("  indented\nmake\n", ScalarStyle::Literal).chomping(Chomping::Keep))?;
e.emit(Event::MappingEnd)?;
assert_eq!(
    e.finish()?,
    "\"name\": 'Ada'\nbig: 1.e+21\nscript: |2+\n    indented\n  make\n...\n"
);

// Styles that cannot be written as requested are typed errors.
let mut e = Emitter::new(String::new());
let err = e.emit(exact("a: b", ScalarStyle::Plain)).unwrap_err();
assert_eq!(
    err.kind(),
    &ErrorKind::StyleNotAllowed { requested: ScalarStyle::Plain, reason: StyleRefusal::PlainSyntax }
);
# Ok::<(), utilify_yaml_emit::Error>(())
```

- `StyleMode::Prefer` (default): the request is a preference, as above.
- `StyleMode::Require`: written exactly when the text reads back as the
  same string there, else an error. The accepted combinations are exactly
  those `Prefer` honours, so the round-trip guarantee holds; a plain
  scalar with a tag other than `!` is not checked against the schema, as
  its tag decides its type (§3.3.2).
- `StyleMode::Trusted`: like `Require`, but plain text is written even
  when the schema would resolve it to another type (`1.e+21`, `0xC`,
  `.nan`, `~`; `yes` or `2001-12-14` under `Schema::Yaml11Safe`). The
  caller is responsible for what it means; the emitter still refuses what
  would not parse, or would parse as other text. As keys, such scalars
  are compared for duplicates by their core-schema value (`1` and
  `Int(1)` are the same key).
- `Chomping::{Auto, Strip, Clip, Keep}` picks the block scalar's chomping
  indicator (§8.1.1.2); it must match the text's trailing line breaks
  (`Strip`: none, `Clip`: one, `Keep`: one or more), so it only adds a
  choice for text ending in one line break (`|` or `|+`). The indentation
  indicator (§8.1.1.1) is written whenever the first non-empty line starts
  with a space; it equals `indent`.
- Refusal reasons (`StyleRefusal`): `NeedsEscape` (characters this crate
  writes only as escapes: control characters, TAB, NEL, NBSP, LS, PS, BOM),
  `LineBreak` (plain or single-quoted text with a line break: this crate
  writes those styles on one line), `PlainSyntax` (§7.3.3 grammar,
  document markers, the flow-collection portability rules below),
  `Resolves` (`Require` only), `BlockContext` (block scalars in flow
  collections or implicit keys), `Empty` (block scalars of empty or
  line-break-only text), `RootIndentationIndicator`,
  `IndentationIndicatorRange` (indicator needed with `indent` above 9),
  `Chomping`, and `NotAString` (quoted or block style on a null, boolean or
  number).
- **Not supported: an indentation indicator at the document root.** The
  specification puts the root node's parent at indentation -1 (§9.1.3,
  rule 207), so `--- |1` means content at column 0, but libyaml-based
  parsers and saphyr count from column 0 (`--- |1\n  x` reads as `" x\n"`
  with saphyr and `"  x\n"` by the grammar). No text reads the same both
  ways, so a root block scalar whose first line starts with a space fails
  with `RootIndentationIndicator`; put it in a collection, or quote it.
  Root block scalars that need no indicator are fine (`|`, `>-`, `|+`).
- Collections: `Collection::style(CollectionStyle::Flow | Block)` per
  collection, `Options::flow_level` from a nesting level, and
  `Options::indent` (1 to 64) for the width. A block collection cannot
  appear inside a flow one (§7.4), so such a request is written in flow
  style.

### `std::io::Write`

```rust
use utilify_yaml_emit::{to_writer, Emitter, Options, Scalar};

let mut out = Vec::new();
to_writer(&mut out, &vec!["a", "b"])?;
assert_eq!(out, b"- a\n- b\n");

let mut e = Emitter::from_io(Vec::new(), Options::YAML_1_2); // events to io::Write
e.emit(Scalar::str("x"))?;
assert_eq!(e.finish()?.into_inner(), b"x\n");
# Ok::<(), utilify_yaml_emit::Error>(())
```

Write errors are `ErrorKind::Io` with the `std::io::Error` as `source()`.
Output goes out in small pieces: wrap files and sockets in a `BufWriter`.
`to_fmt` and `Emitter::new` take any `core::fmt::Write`.

### Async (tokio, futures-io)

```rust
# tokio_test::block_on(async {
use utilify_yaml_emit::{Collection, Event, Scalar};

let mut out = Vec::new();
let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut out);
e.emit(Event::SequenceStart(Collection::new())).await?;
for i in 0..3 {
    e.emit(Scalar::int(i)).await?;
}
e.emit(Event::SequenceEnd).await?;
e.finish().await?;
drop(e);
assert_eq!(out, b"- 0\n- 1\n- 2\n");
# Ok::<(), utilify_yaml_emit::Error>(())
# }).unwrap();
```

`utilify_yaml_emit::futures_io` has the same `Emitter` over
`futures_io::AsyncWrite`. Nothing spawns tasks.

- **Streaming and memory.** A string scalar is read, profiled and written
  in steps of 16 Ki characters, with output identical to the sync
  emitter's. Output is written in pieces of at most 8 KiB whenever 8 KiB
  is waiting, and earlier output is written before more is produced, so
  at most 8 KiB plus one step's output is buffered, even if futures are
  cancelled against a blocked sink. Memory is that buffer, the current
  string's code points (4 bytes per character, at most `max_event_len` of
  text), and key and anchor tracking (at most `max_tracked`).
- **Fairness.** One budget per poll: sink calls cost 1, work steps (16 Ki
  characters read, profiled or written; 256 tracking entries freed) cost
  8, and after 32 the emitter wakes its task and returns `Pending`. A poll
  therefore does at most about 64 Ki characters of work or 32 sink calls
  (measured: under 1.3 ms per poll for an 8 MiB scalar in release, where
  the whole scalar used to take about 43 ms in one poll), whatever the
  sink. Tracking sets released at the end of a mapping or document are
  freed over several polls (20,000 keys: at most about 2,200 frees per
  poll, instead of 43,092 in one). A block scalar's indentation is written
  a space at a time against the same budget (1,024 nested sequences around
  `"x\n"` × 4,096: at most 0.22 ms per poll); the indentation before a key
  or `- ` is at most `max_depth` × `indent` columns per event.
- **Cancellation.** Every method is cancel-safe: the count of bytes the
  sink accepted and the string being written live in the emitter, so
  dropping an `emit`, `flush` or `finish` future never repeats or loses
  output. A string event is taken once its text has been read; a dropped
  `emit` either took its event or did not, and `events()` tells which.
- **Errors.** As for the sync emitter: `Io` means the event was taken,
  `OutputPending` that it was refused; `flush` / `finish` retry and return
  `Ok` only once everything has been written. Event errors stop the
  emitter.
- **No async serde `to_writer`.** `Serialize` is synchronous and cannot
  wait for the sink, so an async `to_writer` would have to build the whole
  document in memory. Serialize with `to_string` and write that, or emit
  events through the async `Emitter` to stream.

### `utilify_js_json::Value`

```rust
use utilify_js_json::parse;
use utilify_yaml_emit::{to_yaml, to_yaml_with, Options, Schema};

let v = parse(r#"{"name": "Ada", "tags": ["x", "true", "yes", null],
                  "note": "line 1\nline 2\n", "big": 1e21}"#)?;
assert_eq!(
    to_yaml(&v)?,
    "name: Ada\ntags:\n  - x\n  - 'true'\n  - yes\n  - null\nnote: |\n  line 1\n  line 2\nbig: 1e+21\n"
);
let safe = to_yaml_with(&v, &Options::YAML_1_2.schema(Schema::Yaml11Safe))?;
assert!(safe.contains("- 'yes'\n") && safe.ends_with("big: 1.0e+21\n"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

JSON numbers are written as JavaScript prints them (`1`, `0.5`, `1e+21`),
so integral values read back as integers. Strings are UTF-16 and may hold
lone surrogates (see `LoneSurrogates`). `KeyOrder::EcmaScript` writes
integer-like keys first, as a JavaScript program iterates them.

## Options and the specification

`Options` is a `const` builder; presets `Options::YAML_1_2` (the default)
and `Options::YAML_1_1_SAFE`.

| Option | Default | Effect |
|---|---|---|
| `indent` | 2 | spaces per level, `1..=64` (`MAX_INDENT`); other values give `ErrorKind::InvalidIndent`. A block scalar's indentation indicator is one digit (§8.1.1.1), so with an indent above 9 strings that need one are quoted |
| `line_width` | `Some(80)` | preferred width for folded scalars (§6.5, §8.1.3); `None` never folds |
| `flow_level` | `None` | nesting level from which collections use flow style (§7.4) |
| `schema` | `Core` | `Core`: quote what the core schema (§10.3.2) resolves to a non-string. `Yaml11Safe`: also the yaml.org YAML 1.1 types and the looser variants YAML 1.1 parsers accept (`0_`, `01:20`, `._1`, `1_e3`, `0o0_7`, `0o_`): every string made only of digits, `_`, `.`, signs and `e`/`E` that holds a digit, `_` or `.`, and `0o`, `0x`, `0b` forms whose suffix is digits and `_` (even `_` only); JSON numbers get a `.` before the exponent, as the YAML 1.1 float pattern requires |
| `quote_style` | `Single` | quotes for strings that cannot be plain but need no escapes (§7.3.1, §7.3.2) |
| `block_scalars` | `true` | allow the automatic choice to use literal and folded scalars; when `false`, multi-line strings are double-quoted |
| `max_depth` | 1024 (`DEFAULT_MAX_DEPTH`) | nesting limit for sequences and mappings, empty ones included, in every API |
| `lone_surrogates` | `Escape` | UTF-16 input: `Reject` fails with `ErrorKind::LoneSurrogate`, so the output is always valid Unicode |
| `explicit_start` | `false` | `---` before every document (otherwise only where needed: later documents, empty documents, directives, a root block collection with properties) (§9.1.3) |
| `explicit_end` | `false` | `...` after every document (otherwise only after a keep-chomped last scalar, or before a directive) (§9.1.2) |
| `version_directive` | `false` | `%YAML 1.2` before every document (§6.8.1) |
| `key_order` | `Insertion` | `utilify-js-json` only: `EcmaScript` puts integer-like keys first, ascending (ECMA-262 property order) |
| `bytes` | `Sequence` | `serde` only: `Binary` writes `!!binary` base64 |
| `enums` | `Map` | `serde` only: `Tag` writes `!Variant value` |

## How a string is written

In this order (YAML 1.2.2 sections in brackets):

1. Double-quoted with escapes [§5.7, §7.3.1] if it contains a character
   that is not printable [§5.1], a TAB, NEL, NBSP, LS, PS, BOM, `U+FFFE`,
   `U+FFFF` or a lone surrogate, or if it is made only of white space and
   line breaks (also Unicode spaces such as `U+3000`), which would be hard
   to see.
2. In block context (not a key): literal [§8.1.2] when it contains a line
   break, folded [§8.1.3] when a line is longer than the available width and
   can be broken at a space. The header has an indentation indicator when
   the first non-empty line starts with a space and a chomping indicator
   [§8.1.1] for the trailing line breaks (`-` none, `+` two or more). A
   document whose last node uses `+` ends with `...` [§9.1.2]. At the
   document root, where the grammar (§9.1.3, indentation -1) and common
   parsers (indentation 0) disagree on what an indentation indicator means,
   a string that would need one is double-quoted instead (a required block
   style fails with `StyleRefusal::RootIndentationIndicator`). Empty strings and
   strings made only of line breaks are never block scalars.
3. Plain [§7.3.3] if it is a valid one-line plain scalar in its context
   (no leading indicator, `: `, ` #`, trailing `:`, edge spaces, or flow
   indicators in flow context), is not a document marker where a line
   could start with it [§9.1.2], and the schema would not resolve it to
   another type [§10.3.2] (a string longer than 64 Ki characters made only
   of characters numbers use and holding a digit, `_` or `.` is treated as
   resolvable and quoted, without matching each pattern). For portability, a few strings the grammar
   allows plain are quoted too: a number with a misplaced sign (`++3`,
   `+-96`, `0x-3`, `0o+7`), which some parsers read as an integer, and, in
   flow context, a scalar that starts with `:` or contains `?` (PyYAML and
   ruamel.yaml read `[?a]` as `[{a: null}]` and reject `[:a]` and `[a?b]`)
   or ends in ` -`.
4. Single-quoted [§7.3.2] (or double, with `QuoteStyle::Double`) if it has
   no line breaks; otherwise double-quoted.

The available width is `line_width` minus the content indentation, but at
least `min(line_width, 40)`, counted in Unicode characters. Folding
replaces a single space followed by a non-space, so no line starts with a
space; more-indented lines are never folded. Keys that contain a line break
or would be longer than 1024 characters as written (properties, quotes and
escapes included) are explicit `? ` keys [§7.4.2, §8.2.2]; in a flow mapping
(where keys never contain a line break) the entry becomes `{? key: value}`
[§7.4.1]. Collection keys are always explicit. An alias used as an
implicit key is followed by a space (`*a : v`), since `:` may be part of an
anchor name. Empty collections are `[]` and `{}`.

## Round trips

**Guarantee.** Under the YAML 1.2 core schema, the output loads back to
what was emitted: the same scalars (strings stay strings; `null`,
booleans, integers and floats keep their type and value, `-0.0`, NaN and
infinities included), the same collections and key order, and the same
anchors, aliases and tags. Strings must be valid Unicode for parsers with
Unicode strings (see lone surrogates below). With `Schema::Yaml11Safe` the
same holds for YAML 1.1 parsers. Strings left plain only because the
default schema is `Core` (`yes`, `0b1`, `1_000`, `2001-12-14`) are read as
other types by YAML 1.1 parsers, and also by parsers that call themselves
YAML 1.2 but keep YAML 1.1 types (ruamel.yaml's default loader reads
`1_000`, `2001-12-14`, `=` and `<<` as non-strings); use `Yaml11Safe` for
those.

**Preconditions** (the emitter enforces the first three and reports an
error otherwise):

- aliases refer to an anchor earlier in the same document;
- keys of a mapping are unique, compared by the value a parser reads:
  `BTreeMap<Option<()>, _>` with `None` and `Some(())` serializes two
  `null` keys and fails with `DuplicateKey`. Collection and alias keys are
  not compared; keeping those unique is up to the caller;
- serde values nest at most `recursion_limit` levels (default 128) and
  collections at most `max_depth` (default 1024);
- a tag is written and read back as given; what a tag means (`!!int` on
  `abc`, an application tag) is up to the consumer, so the guarantee for a
  tagged scalar covers its tag and text, not a resolved type.

**Verified against** (black-box, on the output of this crate):

| Parser | What | Check |
|---|---|---|
| saphyr 0.2 / saphyr-parser 0.2 (Rust, YAML 1.2 core) | 15,000-value corpus × option matrix, the YAML test suite values, random event streams with anchors, aliases, tags, complex keys and style requests, random `serde_json::Value`s, fuzzing | same value / same events |
| serde_yaml 0.9 (libyaml) | derived Rust types (structs, enums with `EnumFormat::Tag`, `i128`/`u128`, floats, non-string keys), random `serde_json::Value`s | same Rust value |
| js-yaml 5.4.1 | corpus, all presets (core schema); `Yaml11Safe` ones also with its YAML 1.1 schema | same value |
| PyYAML 6.0.3 `safe_load`, ruamel.yaml 0.19.1 safe loader (default and `%YAML 1.1`) | corpus, `Yaml11Safe` presets | same value |
| PyYAML 6.0.3 `BaseLoader`, ruamel.yaml 0.19.1 `base` | corpus, `Core` presets | same structure, key order and string text (these loaders read every scalar as a string) |
| PyYAML 6.0.3 and ruamel.yaml 0.19.1 event parsers | 23,000 random event streams (`Yaml11Safe`): anchors, aliases, tags with any characters, complex keys, style requests, directives, several documents | same events, tags decoded, plain scalars resolve to strings |

Other parsers are not checked.

**Lone surrogates.** A lone surrogate (an unpaired UTF-16 code unit, in
`ScalarValue::Utf16` or a `utilify_js_json::Value` string) is not a Unicode
character, so YAML text cannot contain it. By default it is written as a
`\uD800`-style escape: loaders with UTF-16 strings (such as JavaScript ones)
read it back, while loaders that produce Unicode strings reject the
document. Set `LoneSurrogates::Reject` to get an error instead.

**Anchors under `Yaml11Safe`.** libyaml and PyYAML accept only ASCII
letters, digits, `-` and `_` in anchor names (and read `&x:y` in a flow
collection as the anchor `x`), so with `Schema::Yaml11Safe` other names
fail with `ErrorKind::InvalidAnchor`. Under `Core` every `ns-anchor-char`
(§6.9.2) is accepted.

**Known parser differences.** saphyr-parser 0.2 decodes `%`-escaped
non-ASCII tag characters incorrectly, and ruamel.yaml 0.19.1 fails on
`%25` (a literal `%`) in a tag; PyYAML and js-yaml read both. The emitter
writes escapes as UTF-8 octets as §5.6 requires, and also escapes `#`
(`%23`), which PyYAML and ruamel.yaml do not accept in tags.

## Limits

| Limit | Default | Applies to |
|---|---|---|
| `max_depth` | 1024 | every API (checked by the emitter on each collection start) |
| `recursion_limit` | 128 (`DEFAULT_RECURSION_LIMIT`) | the serde `Serializer`: every nested `serialize` call (`Some`, newtypes, variants, elements, keys, values) |
| `unique_keys` | `true` | the scalar keys of each open mapping are kept to detect duplicates |
| `max_event_len` | 8 MiB (`DEFAULT_MAX_EVENT_LEN`) | text of one event (scalar, anchor, tag), checked before allocating; `ErrorKind::EventTooLarge` |
| `max_rendered_len` | 32 MiB (`DEFAULT_MAX_RENDERED_LEN`) | written form of one scalar node: properties (tag, anchor), indicators and text, for every scalar kind, keys and values alike; checked before every append, so output past the limit is never allocated; `ErrorKind::RenderedTooLarge` |
| `max_name_len` | 64 KiB (`DEFAULT_MAX_NAME_LEN`) | each anchor, alias and tag name; `ErrorKind::NameTooLong` |
| `max_tracked` | 8 MiB (`DEFAULT_MAX_TRACKED`) | memory for the keys of open mappings and the anchors of the document (text + 32 bytes each); `ErrorKind::TrackingLimitExceeded` |
| `indent` | `1..=64` | every API |
| implicit key length | 1024 characters (§7.4.2) | longer keys become explicit |

The emitter and the `utilify_js_json::Value` walker are iterative: depth costs
heap, not stack (a test writes a million-level flow document on a 512 KiB
stack). The serde layer recurses as `Serialize` implementations do, and
`recursion_limit` bounds that. Measured on a 512 KiB thread with nested
`serde_json::Value`s, a level costs about 1.5 KiB of stack in unoptimised
builds (arrays; about 0.9 KiB for objects; 330 levels fit) and about
0.2 KiB in optimised ones (2,700 fit), so the default of 128 stays below
200 KiB in either; a test serializes 1,024-level values with the default
options on a 512 KiB stack in both build modes and gets
`RecursionLimitExceeded`. Types with large `Serialize` frames need a lower
limit on small stacks. Memory beyond the output is the current event (4
bytes per character of analysis, at most `max_event_len` = 8 MiB of text,
so 32 MiB; plus its written form, at most `max_rendered_len` = 32 MiB,
checked before every append, since escapes and a block scalar's repeated
indentation make it longer than the text), a small entry per open
collection, and the tracked keys and anchors (at most `max_tracked`).
Lines are traversed lazily. Output buffers shrink back after a large
event; an `Emitter::from_io` sink keeps at most one event's unwritten
output after an I/O error.

## Out of scope

- **Parsing YAML.**
- **Comments** (§6.6): neither serde nor the event model carries them.
- **`%TAG` directives and named tag handles** (§6.8.2): every tag can be
  written in shorthand (`!x`, `!!x`) or verbatim (`!<uri>`) form instead.

## Testing

- Spec vectors by section (`tests/spec_vectors.rs`, `tests/events.rs`) and
  core / YAML 1.1 resolution tables. `tests/exact_styles.rs`: Examples 2.19,
  2.20, 8.1, 8.2 and 8.4 written with exact styles, every refusal reason,
  and a property test that every accepted strict request re-parses
  (saphyr-parser) with exactly the requested text, style and chomping.
- YAML test suite (data release 2022-01-17, MIT licence, stored with its
  licence in `tests/fixtures/`): the JSON form of every case is written
  with several option sets and read back with saphyr.
- Round trips over a 15,000-value corpus (`tools/reference/yaml-emit/gen.mjs`),
  property tests over random event streams, serde values and options, and
  serde round trips through serde_yaml. `examples/emit_corpus.rs` writes
  the corpus with several presets for the interop scripts
  `tools/reference/yaml-emit/verify.mjs` (js-yaml) and
  `tools/yaml-emit/verify_python.py` (PyYAML, ruamel.yaml), plus serde-path
  presets; `examples/emit_events.rs` writes random event streams for
  `tools/yaml-emit/verify_events.py` (PyYAML and ruamel.yaml events).
- cargo-fuzz targets (`fuzz/`): `emit`, `roundtrip` (`utilify_js_json::Value`),
  `events` (arbitrary event orders; well-formed streams round-trip) and
  `serde`; async tests against the sync output; deep nesting on a 512 KiB
  stack; linear-time checks on multi-megabyte input; every feature
  combination builds.

## MSRV

Rust 1.85, with every feature combination.

## License

MIT OR Apache-2.0.
