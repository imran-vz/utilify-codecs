//! Writes random event streams (anchors, aliases, tags with any
//! characters, complex keys, style requests, several documents) as YAML,
//! with the events each must parse back to, for
//! `tools/yaml-emit/verify_events.py` (PyYAML and ruamel.yaml event
//! parsers).
//!
//!     cargo run -p utilify-yaml-emit --example emit_events -- [count] [seed] > OUT.json
//!
//! Output: `[{"yaml": "...", "events": [...]}, ...]`, events as
//! `["DocumentStart"]`, `["DocumentEnd"]`, `["SequenceStart", anchor, tag]`,
//! `["SequenceEnd"]`, `["MappingStart", anchor, tag]`, `["MappingEnd"]`,
//! `["Scalar", anchor, tag, text]` and `["Alias", name]`, where `tag` is
//! the full tag (`!x`, `tag:yaml.org,2002:x`, a URI, or `!`) or null.
//! Every scalar is a string; untagged ones must resolve to `str` under
//! YAML 1.1 rules (the streams are written with `Schema::Yaml11Safe`).

use serde_json::{Value, json};
use utilify_yaml_emit::{
    Collection, CollectionStyle, Emitter, Event, Options, Scalar, ScalarStyle, Tag,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const TEXTS: &[&str] = &[
    "",
    "a",
    "null",
    "true",
    "yes",
    "1",
    "0x1F",
    "1_000",
    "2001-12-14",
    "- a",
    "a: b",
    "#",
    "a #b",
    "---",
    "...",
    " lead",
    "trail ",
    "line\nline",
    "a\n\n",
    "\n",
    "\t",
    "é",
    "😀",
    "\u{85}",
    "'q'",
    "\"d\"",
    "1:2",
    "<<",
    "=",
    "?a",
    ":a",
    "a?b",
    "[a]",
    "{a}",
    "*a",
    "&a",
    "!a",
    "%a",
    "@a",
    "`a",
    "|",
    ">",
    "word word word word word word word word word word word word word word word word word",
];
// Names YAML 1.1 parsers accept (`Schema::Yaml11Safe` enforces this).
const ANCHORS: &[&str] = &["a", "b1", "a-b", "_x", "A9", "-"];
const TAG_TEXT: &[&str] = &["t", "a b", "x!y", "é", "😀 z", "%", "[x]", "a,b", "~/x#y"];

fn text(r: &mut Rng) -> String {
    if r.below(4) == 0 {
        // Random characters, from a mix of ranges.
        let n = r.below(8);
        (0..n)
            .filter_map(|_| {
                let c = match r.below(4) {
                    0 => r.below(0x80) as u32,
                    1 => 0x80 + r.below(0x780) as u32,
                    2 => 0x800 + r.below(0xF000) as u32,
                    _ => 0x10000 + r.below(0x1000) as u32,
                };
                char::from_u32(c)
            })
            .collect()
    } else {
        (*r.pick(TEXTS)).to_string()
    }
}

#[derive(Clone)]
enum T {
    Local(String),
    Yaml(String),
    Verbatim(String),
    NonSpecific,
}

impl T {
    fn tag(&self) -> Tag<'_> {
        match self {
            T::Local(s) => Tag::Local(s),
            T::Yaml(s) => Tag::Yaml(s),
            T::Verbatim(s) => Tag::Verbatim(s),
            T::NonSpecific => Tag::NonSpecific,
        }
    }
    fn full(&self) -> String {
        match self {
            T::Local(s) => format!("!{s}"),
            T::Yaml(s) => format!("tag:yaml.org,2002:{s}"),
            T::Verbatim(s) => s.clone(),
            T::NonSpecific => "!".into(),
        }
    }
}

struct Gen<'r> {
    r: &'r mut Rng,
    defined: Vec<&'static str>,
    nodes: usize,
}

impl Gen<'_> {
    fn props(&mut self) -> (Option<&'static str>, Option<T>) {
        let anchor = (self.r.below(5) == 0).then(|| *self.r.pick(ANCHORS));
        let tag = match self.r.below(10) {
            0 => Some(T::Local((*self.r.pick(TAG_TEXT)).into())),
            1 => Some(T::Yaml("str".into())),
            // Brackets are only valid around an IP literal host (RFC 3986).
            2 => Some(T::Verbatim(format!(
                "tag:example.com,2026:{}",
                self.r.pick(TAG_TEXT).replace(['[', ']'], "")
            ))),
            3 => Some(T::NonSpecific),
            _ => None,
        };
        (anchor, tag)
    }

    fn node(&mut self, e: &mut Emitter<String>, ev: &mut Vec<Value>, depth: usize) {
        self.nodes += 1;
        let kind = if depth > 4 || self.nodes > 60 {
            self.r.below(3)
        } else {
            self.r.below(6)
        };
        let (anchor, tag) = self.props();
        let tag_json = tag.as_ref().map(T::full);
        let style = [
            CollectionStyle::Any,
            CollectionStyle::Block,
            CollectionStyle::Flow,
        ][self.r.below(3)];
        match kind {
            0 | 1 => {
                let t = text(self.r);
                let st = [
                    ScalarStyle::Any,
                    ScalarStyle::Plain,
                    ScalarStyle::SingleQuoted,
                    ScalarStyle::DoubleQuoted,
                    ScalarStyle::Literal,
                    ScalarStyle::Folded,
                ][self.r.below(6)];
                let mut s = Scalar::str(&t).style(st);
                if let Some(a) = anchor {
                    s = s.anchor(a);
                }
                if let Some(tg) = &tag {
                    s = s.tag(tg.tag());
                }
                e.emit(s).expect("emits");
                ev.push(json!(["Scalar", anchor, tag_json, t]));
                if let Some(a) = anchor {
                    self.defined.push(a);
                }
            }
            2 if !self.defined.is_empty() => {
                let a = *self.r.pick(&self.defined);
                e.emit(Event::Alias(a)).expect("emits");
                ev.push(json!(["Alias", a]));
            }
            2 => {
                e.emit(Scalar::str("x")).expect("emits");
                ev.push(json!(["Scalar", null, null, "x"]));
            }
            3 | 4 => {
                let mut c = Collection::new().style(style);
                if let Some(a) = anchor {
                    c = c.anchor(a);
                }
                if let Some(tg) = &tag {
                    c = c.tag(tg.tag());
                }
                e.emit(Event::SequenceStart(c)).expect("emits");
                ev.push(json!(["SequenceStart", anchor, tag_json]));
                if let Some(a) = anchor {
                    self.defined.push(a);
                }
                for _ in 0..self.r.below(4) {
                    self.node(e, ev, depth + 1);
                }
                e.emit(Event::SequenceEnd).expect("emits");
                ev.push(json!(["SequenceEnd"]));
            }
            _ => {
                let mut c = Collection::new().style(style);
                if let Some(a) = anchor {
                    c = c.anchor(a);
                }
                if let Some(tg) = &tag {
                    c = c.tag(tg.tag());
                }
                e.emit(Event::MappingStart(c)).expect("emits");
                ev.push(json!(["MappingStart", anchor, tag_json]));
                if let Some(a) = anchor {
                    self.defined.push(a);
                }
                for _ in 0..self.r.below(4) {
                    self.node(e, ev, depth + 1);
                    self.node(e, ev, depth + 1);
                }
                e.emit(Event::MappingEnd).expect("emits");
                ev.push(json!(["MappingEnd"]));
            }
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let count: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(3000);
    let seed: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(1202);
    let mut r = Rng(seed | 1);
    let mut out = Vec::new();
    for _ in 0..count {
        let opts = Options::YAML_1_1_SAFE
            .indent(1 + r.below(5))
            .line_width([None, Some(20), Some(80)][r.below(3)])
            .flow_level([None, Some(0), Some(1), Some(2)][r.below(4)])
            .explicit_start(r.below(3) == 0)
            .explicit_end(r.below(3) == 0)
            .version_directive(r.below(6) == 0)
            // Random keys repeat; the check compares events, not mappings.
            .unique_keys(false);
        let mut e = Emitter::with_options(String::new(), opts);
        let mut ev = Vec::new();
        for _ in 0..1 + r.below(3) {
            e.emit(Event::DocumentStart).expect("emits");
            ev.push(json!(["DocumentStart"]));
            let mut g = Gen {
                r: &mut r,
                defined: Vec::new(),
                nodes: 0,
            };
            g.node(&mut e, &mut ev, 0);
            e.emit(Event::DocumentEnd).expect("emits");
            ev.push(json!(["DocumentEnd"]));
        }
        let yaml = e.finish().expect("emits");
        out.push(json!({"yaml": yaml, "events": ev}));
    }
    println!("{}", Value::Array(out));
}
