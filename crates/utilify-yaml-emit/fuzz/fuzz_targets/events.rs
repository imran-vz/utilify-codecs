//! Arbitrary event sequences: the emitter never panics, whatever the order
//! of events, and well-formed streams (built from the same bytes) read
//! back through saphyr-parser as the same nodes, anchors and tags.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_yaml_emit::{
    Chomping, Collection, CollectionStyle, Emitter, Event, Options, Scalar, ScalarStyle,
    ScalarValue, StyleMode, Tag,
};

#[path = "input.rs"]
#[allow(dead_code)]
mod input;
#[path = "../../tests/model/mod.rs"]
#[allow(dead_code)]
mod model;

const TEXTS: &[&str] = &[
    "",
    "a",
    "null",
    "true",
    "1",
    "0x1F",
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
    "\u{85}",
    "'q'",
    "\"d\"",
    "yes",
    "1:2",
    "word word word word word word word word word word word word word word word word",
];
// Names valid under both schemas (`Yaml11Safe` allows only `[A-Za-z0-9_-]`).
const NAMES: &[&str] = &["a", "b", "x-y", "1"];

fn style(b: u8) -> ScalarStyle {
    [
        ScalarStyle::Any,
        ScalarStyle::Plain,
        ScalarStyle::SingleQuoted,
        ScalarStyle::DoubleQuoted,
        ScalarStyle::Literal,
        ScalarStyle::Folded,
    ][usize::from(b % 6)]
}

fn mode(b: u8) -> StyleMode {
    [StyleMode::Prefer, StyleMode::Require, StyleMode::Trusted][usize::from(b % 3)]
}

fn chomping(b: u8) -> Chomping {
    [
        Chomping::Auto,
        Chomping::Strip,
        Chomping::Clip,
        Chomping::Keep,
    ][usize::from(b % 4)]
}

fn cstyle(b: u8) -> CollectionStyle {
    [
        CollectionStyle::Any,
        CollectionStyle::Block,
        CollectionStyle::Flow,
    ][usize::from(b % 3)]
}

fn tag(b: u8) -> Option<Tag<'static>> {
    match b % 8 {
        0 => Some(Tag::Local("t")),
        1 => Some(Tag::Yaml("str")),
        2 => Some(Tag::Verbatim("tag:x,2026:y")),
        3 => Some(Tag::NonSpecific),
        4 => Some(Tag::Local("a b{")),
        _ => None,
    }
}

/// Any event at all, from two bytes.
fn raw_event(a: u8, b: u8) -> Event<'static> {
    let text = TEXTS[usize::from(b) % TEXTS.len()];
    let mut c = Collection::new().style(cstyle(b));
    if let Some(t) = tag(b >> 2) {
        c = c.tag(t);
    }
    if b & 0x80 != 0 {
        c = c.anchor(NAMES[usize::from(b) % NAMES.len()]);
    }
    match a % 10 {
        0 => Event::DocumentStart,
        1 => Event::DocumentEnd,
        2 => Event::SequenceStart(c),
        3 => Event::SequenceEnd,
        4 => Event::MappingStart(c),
        5 => Event::MappingEnd,
        6 => Event::Alias(NAMES[usize::from(b) % NAMES.len()]),
        7 => Event::Scalar(
            Scalar::new(ScalarValue::Int(i128::from(b) - 100))
                .style(style(b >> 3))
                .style_mode(mode(b >> 6)),
        ),
        _ => {
            let mut s = Scalar::str(text)
                .style(style(a >> 4))
                .style_mode(mode(b >> 1))
                .chomping(chomping(b >> 5));
            if let Some(t) = tag(a >> 1) {
                s = s.tag(t);
            }
            Event::Scalar(s)
        }
    }
}

/// A scalar's text: one of `TEXTS`, or now and then a long one (written in
/// several steps by the async emitter).
fn text_for(b: u8, a: u8) -> String {
    match (a, b % 4) {
        (0, 0) => "lorem ipsum \u{1}dolor\n".repeat(800 + usize::from(b)),
        (0, 1) => "x ".repeat(8_300 + usize::from(b)),
        _ => TEXTS[usize::from(b) % TEXTS.len()].into(),
    }
}

/// A well-formed tree from the bytes.
fn tree(data: &mut &[u8], depth: usize, defined: &mut Vec<String>) -> model::Node {
    let take = |d: &mut &[u8]| -> u8 {
        match d.split_first() {
            Some((&x, rest)) => {
                *d = rest;
                x
            }
            None => 0,
        }
    };
    let a = take(data);
    let b = take(data);
    let anchor = (b & 0x80 != 0).then(|| NAMES[usize::from(b) % NAMES.len()].to_string());
    let tag_m = |x: u8| match x % 8 {
        0 => Some(model::TagM::Local("t".into())),
        1 => Some(model::TagM::Yaml("str".into())),
        2 => Some(model::TagM::Verbatim("tag:x,2026:y".into())),
        3 => Some(model::TagM::NonSpecific),
        _ => None,
    };
    let kind = if depth > 6 || data.is_empty() {
        a % 3
    } else {
        a % 6
    };
    let node = match kind {
        0 | 1 => model::Node::Scalar {
            v: model::Sv::Str(text_for(b, a)),
            anchor: anchor.clone(),
            tag: tag_m(a >> 3),
            style: style(a >> 5),
        },
        2 => {
            let name = NAMES[usize::from(b) % NAMES.len()];
            if defined.iter().any(|d| d == name) {
                model::Node::Alias(name.into())
            } else {
                model::Node::Scalar {
                    v: model::Sv::Int(i128::from(b)),
                    anchor: None,
                    tag: None,
                    style: ScalarStyle::Any,
                }
            }
        }
        3 | 4 => {
            if let Some(a) = &anchor {
                defined.push(a.clone());
            }
            let n = usize::from(b % 4);
            let items = (0..n).map(|_| tree(data, depth + 1, defined)).collect();
            return model::Node::Seq {
                items,
                anchor,
                tag: tag_m(a >> 3),
                style: cstyle(a >> 5),
            };
        }
        _ => {
            if let Some(a) = &anchor {
                defined.push(a.clone());
            }
            let n = usize::from(b % 4);
            let entries = (0..n)
                .map(|_| {
                    let k = tree(data, depth + 1, defined);
                    (k, tree(data, depth + 1, defined))
                })
                .collect();
            return model::Node::Map {
                entries,
                anchor,
                tag: tag_m(a >> 3),
                style: cstyle(a >> 5),
            };
        }
    };
    if let model::Node::Scalar {
        anchor: Some(a), ..
    } = &node
    {
        defined.push(a.clone());
    }
    node
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }
    let opts: Options = input::options(&data[..2])
        .explicit_start(data[2] & 1 != 0)
        .explicit_end(data[2] & 2 != 0)
        .version_directive(data[2] & 4 != 0)
        .lone_surrogates(utilify_yaml_emit::LoneSurrogates::Reject)
        .unique_keys(data[2] & 16 != 0);
    let body = &data[3..];
    if data[2] & 8 != 0 {
        // Arbitrary order: no panic.
        let mut e = Emitter::with_options(String::new(), opts);
        for pair in body.chunks(2) {
            let _ = e.emit(raw_event(pair[0], *pair.get(1).unwrap_or(&0)));
        }
        let _ = e.finish();
        return;
    }
    let mut rest = body;
    let mut docs = Vec::new();
    while !rest.is_empty() && docs.len() < 3 {
        docs.push(tree(&mut rest, 0, &mut Vec::new()));
    }
    let yaml = match model::emit_docs(&docs, opts) {
        Ok(y) => y,
        // Random keys may repeat; that is the only error allowed here.
        Err(e)
            if opts.get_unique_keys()
                && e.kind() == &utilify_yaml_emit::ErrorKind::DuplicateKey =>
        {
            return;
        }
        Err(e) => panic!("well-formed events: {e}"),
    };
    // The async emitter (piece-wise strings, budgeted polls) writes the
    // same bytes.
    let async_yaml = {
        let mut out = Vec::new();
        let mut e = utilify_yaml_emit::futures_io::Emitter::with_options(&mut out, opts);
        let mut events = Vec::new();
        for d in &docs {
            events.push(Event::DocumentStart);
            flatten(d, &mut events);
            events.push(Event::DocumentEnd);
        }
        for ev in &events {
            block(e.emit(ev.clone())).expect("async emits");
        }
        block(e.finish()).expect("async finishes");
        drop(e);
        String::from_utf8(out).expect("UTF-8")
    };
    assert_eq!(async_yaml, yaml);
    let (back, _) = model::parse(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"));
    let want = model::canon_docs(&docs);
    assert_eq!(back.len(), want.len(), "{yaml}");
    for (w, b) in want.iter().zip(&back) {
        assert!(model::same(w, b), "{w:?}\n{yaml}\n{b:?}");
    }
});

/// Polls a future to completion with a no-op waker.
fn block<F: std::future::Future>(f: F) -> F::Output {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut f = std::pin::pin!(f);
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

/// The events of a model node, in order.
fn flatten<'a>(n: &'a model::Node, out: &mut Vec<Event<'a>>) {
    match n {
        model::Node::Scalar {
            v,
            anchor,
            tag,
            style,
        } => {
            let value = match v {
                model::Sv::Null => ScalarValue::Null,
                model::Sv::Bool(b) => ScalarValue::Bool(*b),
                model::Sv::Int(i) => ScalarValue::Int(*i),
                model::Sv::Float(f) => ScalarValue::Float(*f),
                model::Sv::Str(s) => ScalarValue::Str(s),
            };
            let mut s = Scalar::new(value).style(*style);
            if let Some(a) = anchor {
                s = s.anchor(a);
            }
            if let Some(t) = tag {
                s = s.tag(t.as_tag());
            }
            out.push(Event::Scalar(s));
        }
        model::Node::Seq {
            items,
            anchor,
            tag,
            style,
        } => {
            out.push(Event::SequenceStart(coll(anchor, tag, *style)));
            for i in items {
                flatten(i, out);
            }
            out.push(Event::SequenceEnd);
        }
        model::Node::Map {
            entries,
            anchor,
            tag,
            style,
        } => {
            out.push(Event::MappingStart(coll(anchor, tag, *style)));
            for (k, v) in entries {
                flatten(k, out);
                flatten(v, out);
            }
            out.push(Event::MappingEnd);
        }
        model::Node::Alias(a) => out.push(Event::Alias(a)),
    }
}

fn coll<'a>(
    anchor: &'a Option<String>,
    tag: &'a Option<model::TagM>,
    style: CollectionStyle,
) -> Collection<'a> {
    let mut c = Collection::new().style(style);
    if let Some(a) = anchor {
        c = c.anchor(a);
    }
    if let Some(t) = tag {
        c = c.tag(t.as_tag());
    }
    c
}
