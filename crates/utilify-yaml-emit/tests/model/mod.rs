//! A representation-graph model for the tests: nodes with anchors, tags
//! and requested styles, emitted through the `Emitter` and read back with
//! an independent YAML 1.2 parser (`saphyr-parser`, event level) whose
//! plain scalars are resolved here with the core schema (YAML 1.2.2
//! §10.3.2).
#![allow(dead_code, clippy::unwrap_used, clippy::panic)] // test code

use std::collections::HashMap;
use std::fmt::Write;

use saphyr_parser::{Event as PEvent, Parser, ScalarStyle as PStyle};
use utilify_yaml_emit::{
    Collection, CollectionStyle, Emitter, Event, Options, Scalar, ScalarStyle, ScalarValue, Tag,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Sv {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TagM {
    NonSpecific,
    Local(String),
    Yaml(String),
    Verbatim(String),
}

impl TagM {
    pub fn as_tag(&self) -> Tag<'_> {
        match self {
            TagM::NonSpecific => Tag::NonSpecific,
            TagM::Local(s) => Tag::Local(s),
            TagM::Yaml(s) => Tag::Yaml(s),
            TagM::Verbatim(s) => Tag::Verbatim(s),
        }
    }

    /// The tag as a parser reports it (handle + suffix, `%XX` decoded).
    pub fn full(&self) -> String {
        match self {
            TagM::NonSpecific => "!".into(),
            TagM::Local(s) => format!("!{s}"),
            TagM::Yaml(s) => format!("tag:yaml.org,2002:{s}"),
            TagM::Verbatim(s) => s.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Node {
    Scalar {
        v: Sv,
        anchor: Option<String>,
        tag: Option<TagM>,
        style: ScalarStyle,
    },
    Seq {
        items: Vec<Node>,
        anchor: Option<String>,
        tag: Option<TagM>,
        style: CollectionStyle,
    },
    Map {
        entries: Vec<(Node, Node)>,
        anchor: Option<String>,
        tag: Option<TagM>,
        style: CollectionStyle,
    },
    Alias(String),
}

pub fn s(text: &str) -> Node {
    Node::Scalar {
        v: Sv::Str(text.into()),
        anchor: None,
        tag: None,
        style: ScalarStyle::Any,
    }
}

/// Emits `n` as the next node.
pub fn emit<W: Write>(e: &mut Emitter<W>, n: &Node) -> utilify_yaml_emit::Result<()> {
    match n {
        Node::Scalar {
            v,
            anchor,
            tag,
            style,
        } => {
            let value = match v {
                Sv::Null => ScalarValue::Null,
                Sv::Bool(b) => ScalarValue::Bool(*b),
                Sv::Int(i) => ScalarValue::Int(*i),
                Sv::Float(f) => ScalarValue::Float(*f),
                Sv::Str(s) => ScalarValue::Str(s),
            };
            let mut sc = Scalar::new(value).style(*style);
            if let Some(a) = anchor {
                sc = sc.anchor(a);
            }
            if let Some(t) = tag {
                sc = sc.tag(t.as_tag());
            }
            e.emit(sc)
        }
        Node::Seq {
            items,
            anchor,
            tag,
            style,
        } => {
            e.emit(Event::SequenceStart(coll(anchor, tag, *style)))?;
            for i in items {
                emit(e, i)?;
            }
            e.emit(Event::SequenceEnd)
        }
        Node::Map {
            entries,
            anchor,
            tag,
            style,
        } => {
            e.emit(Event::MappingStart(coll(anchor, tag, *style)))?;
            for (k, v) in entries {
                emit(e, k)?;
                emit(e, v)?;
            }
            e.emit(Event::MappingEnd)
        }
        Node::Alias(a) => e.emit(Event::Alias(a)),
    }
}

fn coll<'a>(
    anchor: &'a Option<String>,
    tag: &'a Option<TagM>,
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

/// Emits documents with `opts`.
pub fn emit_docs(docs: &[Node], opts: Options) -> utilify_yaml_emit::Result<String> {
    let mut e = Emitter::with_options(String::new(), opts);
    for d in docs {
        e.emit(Event::DocumentStart)?;
        emit(&mut e, d)?;
        e.emit(Event::DocumentEnd)?;
    }
    e.finish()
}

// ------------------------------------------------------------ canonical form

/// A node with anchors replaced by the ordinal of the anchored node and
/// tags by their full form: what must survive a round trip.
#[derive(Clone, Debug, PartialEq)]
pub enum Canon {
    Scalar(Sv, Option<usize>, Option<String>),
    Seq(Vec<Canon>, Option<usize>, Option<String>),
    Map(Vec<(Canon, Canon)>, Option<usize>, Option<String>),
    Alias(usize),
}

fn same_sv(a: &Sv, b: &Sv) -> bool {
    match (a, b) {
        (Sv::Float(x), Sv::Float(y)) => {
            (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
        }
        _ => a == b,
    }
}

pub fn same(a: &Canon, b: &Canon) -> bool {
    match (a, b) {
        (Canon::Scalar(x, a1, t1), Canon::Scalar(y, a2, t2)) => {
            same_sv(x, y) && a1 == a2 && t1 == t2
        }
        (Canon::Seq(x, a1, t1), Canon::Seq(y, a2, t2)) => {
            a1 == a2 && t1 == t2 && x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Canon::Map(x, a1, t1), Canon::Map(y, a2, t2)) => {
            a1 == a2
                && t1 == t2
                && x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((k1, v1), (k2, v2))| same(k1, k2) && same(v1, v2))
        }
        (Canon::Alias(x), Canon::Alias(y)) => x == y,
        _ => false,
    }
}

/// Canonical form of the emitted model. Anchors are numbered per document.
pub fn canon(n: &Node, names: &mut HashMap<String, usize>, next: &mut usize) -> Canon {
    let mut anchor = |a: &Option<String>, names: &mut HashMap<String, usize>| {
        a.as_ref().map(|a| {
            let id = *next;
            *next += 1;
            names.insert(a.clone(), id);
            id
        })
    };
    match n {
        Node::Scalar {
            v, anchor: a, tag, ..
        } => {
            let id = anchor(a, names);
            Canon::Scalar(v.clone(), id, tag.as_ref().map(TagM::full))
        }
        Node::Seq {
            items,
            anchor: a,
            tag,
            ..
        } => {
            let id = anchor(a, names);
            let items = items.iter().map(|i| canon(i, names, next)).collect();
            Canon::Seq(items, id, tag.as_ref().map(TagM::full))
        }
        Node::Map {
            entries,
            anchor: a,
            tag,
            ..
        } => {
            let id = anchor(a, names);
            let entries = entries
                .iter()
                .map(|(k, v)| {
                    let k = canon(k, names, next);
                    (k, canon(v, names, next))
                })
                .collect();
            Canon::Map(entries, id, tag.as_ref().map(TagM::full))
        }
        Node::Alias(a) => Canon::Alias(*names.get(a).expect("alias to a defined anchor")),
    }
}

pub fn canon_docs(docs: &[Node]) -> Vec<Canon> {
    docs.iter()
        .map(|d| canon(d, &mut HashMap::new(), &mut 0))
        .collect()
}

// ------------------------------------------------------------ parsing back

/// Core schema resolution of a plain scalar (YAML 1.2.2 §10.3.2).
pub fn resolve_core(t: &str) -> Sv {
    match t {
        "" | "~" | "null" | "Null" | "NULL" => return Sv::Null,
        "true" | "True" | "TRUE" => return Sv::Bool(true),
        "false" | "False" | "FALSE" => return Sv::Bool(false),
        ".nan" | ".NaN" | ".NAN" => return Sv::Float(f64::NAN),
        _ => {}
    }
    let (sign, body) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    if matches!(body, ".inf" | ".Inf" | ".INF") {
        return Sv::Float(sign * f64::INFINITY);
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(o) = t.strip_prefix("0o") {
        if !o.is_empty() && o.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return Sv::Int(i128::from_str_radix(o, 8).unwrap_or(i128::MAX));
        }
    }
    if let Some(x) = t.strip_prefix("0x") {
        if !x.is_empty() && x.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Sv::Int(i128::from_str_radix(x, 16).unwrap_or(i128::MAX));
        }
    }
    if digits(body) {
        return Sv::Int(t.parse().unwrap_or(i128::MAX));
    }
    // [-+]? ( \. [0-9]+ | [0-9]+ ( \. [0-9]* )? ) ( [eE] [-+]? [0-9]+ )?
    let (mant, exp) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let mant_ok = match mant.split_once('.') {
        Some((a, b)) => (a.is_empty() && digits(b)) || (digits(a) && (b.is_empty() || digits(b))),
        None => digits(mant),
    };
    let exp_ok = exp.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)));
    if mant_ok && exp_ok {
        return Sv::Float(t.parse().unwrap_or(f64::NAN));
    }
    Sv::Str(t.into())
}

fn full_tag(t: &saphyr_parser::Tag) -> String {
    format!("{}{}", t.handle, t.suffix)
}

/// Parses a YAML stream into canonical documents, plus the style of every
/// scalar in order.
pub fn parse(yaml: &str) -> Result<(Vec<Canon>, Vec<PStyle>), String> {
    let mut docs = Vec::new();
    let mut styles = Vec::new();
    // Stack of open collections: (is_seq, items, anchor, tag).
    enum Open {
        Seq(Vec<Canon>, Option<usize>, Option<String>),
        Map(Vec<Canon>, Option<usize>, Option<String>),
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut ids: HashMap<usize, usize> = HashMap::new();
    let mut next = 0;
    fn anchor(id: usize, ids: &mut HashMap<usize, usize>, next: &mut usize) -> Option<usize> {
        (id != 0).then(|| {
            let n = *next;
            *next += 1;
            ids.insert(id, n);
            n
        })
    }
    let push = |stack: &mut Vec<Open>, docs: &mut Vec<Canon>, n: Canon| match stack.last_mut() {
        Some(Open::Seq(v, ..) | Open::Map(v, ..)) => v.push(n),
        None => docs.push(n),
    };
    for ev in Parser::new_from_str(yaml) {
        let (ev, _) = ev.map_err(|e| format!("saphyr: {e}"))?;
        match ev {
            PEvent::DocumentStart(_) => {
                ids.clear();
                next = 0;
            }
            PEvent::Scalar(text, style, id, tag) => {
                styles.push(style);
                let a = anchor(id, &mut ids, &mut next);
                let tag = tag.map(|t| full_tag(&t));
                let v = if tag.is_some() || style != PStyle::Plain {
                    Sv::Str(text.to_string())
                } else {
                    resolve_core(&text)
                };
                push(&mut stack, &mut docs, Canon::Scalar(v, a, tag));
            }
            PEvent::Alias(id) => {
                let n = *ids.get(&id).ok_or("unknown alias")?;
                push(&mut stack, &mut docs, Canon::Alias(n));
            }
            PEvent::SequenceStart(id, tag) => {
                let a = anchor(id, &mut ids, &mut next);
                stack.push(Open::Seq(Vec::new(), a, tag.map(|t| full_tag(&t))));
            }
            PEvent::MappingStart(id, tag) => {
                let a = anchor(id, &mut ids, &mut next);
                stack.push(Open::Map(Vec::new(), a, tag.map(|t| full_tag(&t))));
            }
            PEvent::SequenceEnd | PEvent::MappingEnd => {
                let n = match stack.pop().ok_or("unbalanced")? {
                    Open::Seq(v, a, t) => Canon::Seq(v, a, t),
                    Open::Map(v, a, t) => {
                        if v.len() % 2 != 0 {
                            return Err("odd mapping".into());
                        }
                        let mut it = v.into_iter();
                        let mut entries = Vec::new();
                        while let (Some(k), Some(v)) = (it.next(), it.next()) {
                            entries.push((k, v));
                        }
                        Canon::Map(entries, a, t)
                    }
                };
                push(&mut stack, &mut docs, n);
            }
            _ => {}
        }
    }
    Ok((docs, styles))
}
