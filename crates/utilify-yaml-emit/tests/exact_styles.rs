//! Exact scalar styles (`StyleMode::Require` / `StyleMode::Trusted`) and
//! chomping requests: spec vectors (YAML 1.2.2), every refusal reason, and
//! a property test that every accepted request re-parses (saphyr-parser)
//! with exactly the requested text, style and chomping.
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use saphyr_parser::{Event as PEvent, Parser, ScalarStyle as PStyle};
use utilify_yaml_emit::{
    Chomping, Collection, CollectionStyle, Emitter, ErrorKind, Event, Options, Scalar, ScalarStyle,
    ScalarValue, Schema, StyleMode, StyleRefusal, Tag,
};

const SEQ: Event<'static> = Event::SequenceStart(Collection::new());
const MAP: Event<'static> = Event::MappingStart(Collection::new());

fn req(text: &str, style: ScalarStyle) -> Scalar<'_> {
    Scalar::str(text)
        .style(style)
        .style_mode(StyleMode::Require)
}

fn trusted(text: &str) -> Scalar<'_> {
    Scalar::str(text)
        .style(ScalarStyle::Plain)
        .style_mode(StyleMode::Trusted)
}

fn emit_all(opts: Options, events: &[Event<'_>]) -> utilify_yaml_emit::Result<String> {
    let mut e = Emitter::with_options(String::new(), opts);
    for ev in events {
        e.emit(*ev)?;
    }
    e.finish()
}

fn ok(events: &[Event<'_>]) -> String {
    emit_all(Options::YAML_1_2, events).unwrap()
}

/// The scalars of a stream as saphyr-parser reads them: text, style, tag.
fn scalars(yaml: &str) -> Vec<(String, PStyle, Option<String>)> {
    let mut out = Vec::new();
    for ev in Parser::new_from_str(yaml) {
        let (ev, _) = ev.unwrap_or_else(|e| panic!("saphyr: {e}\n{yaml}"));
        if let PEvent::Scalar(text, style, _, tag) = ev {
            out.push((
                text.to_string(),
                style,
                tag.map(|t| format!("{}{}", t.handle, t.suffix)),
            ));
        }
    }
    out
}

fn refusal(opts: Options, events: &[Event<'_>]) -> StyleRefusal {
    match emit_all(opts, events).unwrap_err().kind() {
        ErrorKind::StyleNotAllowed { reason, .. } => *reason,
        other => panic!("{other:?}"),
    }
}

fn pstyle(s: ScalarStyle) -> PStyle {
    match s {
        ScalarStyle::Plain => PStyle::Plain,
        ScalarStyle::SingleQuoted => PStyle::SingleQuoted,
        ScalarStyle::DoubleQuoted => PStyle::DoubleQuoted,
        ScalarStyle::Literal => PStyle::Literal,
        ScalarStyle::Folded => PStyle::Folded,
        _ => unreachable!(),
    }
}

// ------------------------------------------------------------ spec vectors

/// YAML 1.2.2 Example 8.1 "Block Scalar Header" (comments omitted), with
/// indentation 1 as in the example.
#[test]
fn spec_example_8_1_block_scalar_headers() {
    let out = emit_all(
        Options::YAML_1_2.indent(1),
        &[
            SEQ,
            req("literal\n", ScalarStyle::Literal).into(),
            req(" folded\n", ScalarStyle::Folded).into(),
            req("keep\n\n", ScalarStyle::Literal)
                .chomping(Chomping::Keep)
                .into(),
            req(" strip", ScalarStyle::Folded)
                .chomping(Chomping::Strip)
                .into(),
            Event::SequenceEnd,
        ],
    )
    .unwrap();
    assert_eq!(
        out,
        "- |\n literal\n- >1\n  folded\n- |+\n keep\n\n- >1-\n  strip\n"
    );
    let got: Vec<_> = scalars(&out).into_iter().map(|s| s.0).collect();
    assert_eq!(got, ["literal\n", " folded\n", "keep\n\n", " strip"]);
}

/// YAML 1.2.2 Example 8.2 "Block Indentation Indicator", entries 1 and 3
/// (`|` auto-detected, `|1` explicit).
#[test]
fn spec_example_8_2_indentation_indicator() {
    let out = emit_all(
        Options::YAML_1_2.indent(1),
        &[
            SEQ,
            req("detected\n", ScalarStyle::Literal).into(),
            req(" explicit\n", ScalarStyle::Literal).into(),
            Event::SequenceEnd,
        ],
    )
    .unwrap();
    assert_eq!(out, "- |\n detected\n- |1\n  explicit\n");
    let got: Vec<_> = scalars(&out).into_iter().map(|s| s.0).collect();
    assert_eq!(got, ["detected\n", " explicit\n"]);
    // The indicator is the indentation width, nested or not.
    let out = ok(&[
        MAP,
        Scalar::str("a").into(),
        SEQ,
        req("  two\nlines", ScalarStyle::Literal).into(),
        Event::SequenceEnd,
        Event::MappingEnd,
    ]);
    assert_eq!(out, "a:\n  - |2-\n      two\n    lines\n");
    assert_eq!(scalars(&out)[1].0, "  two\nlines");
}

/// YAML 1.2.2 Example 8.4 "Chomping Final Line Break": the same text with
/// clip and keep, which only a chomping request can tell apart.
#[test]
fn spec_example_8_4_chomping_final_line_break() {
    let entry = |text, chomping| Event::from(req(text, ScalarStyle::Literal).chomping(chomping));
    let out = ok(&[
        MAP,
        Scalar::str("strip").into(),
        entry("text", Chomping::Strip),
        Scalar::str("clip").into(),
        entry("text\n", Chomping::Clip),
        Scalar::str("keep").into(),
        entry("text\n", Chomping::Keep),
        Event::MappingEnd,
    ]);
    // A document ending in a keep-chomped scalar is closed with `...`
    // (§9.1.2) so that nothing after it becomes its trailing lines.
    assert_eq!(
        out,
        "strip: |-\n  text\nclip: |\n  text\nkeep: |+\n  text\n...\n"
    );
    let got: Vec<_> = scalars(&out).into_iter().map(|s| s.0).collect();
    assert_eq!(got, ["strip", "text", "clip", "text\n", "keep", "text\n"]);
}

/// YAML 1.2.2 Examples 2.19 (integers) and 2.20 (floats), written as
/// trusted plain strings: byte for byte the spec text, read back as those
/// numbers under the core schema.
#[test]
fn spec_examples_2_19_and_2_20_trusted_plain_numbers() {
    let doc = |pairs: &[(&'static str, &'static str)]| {
        let mut events = vec![MAP];
        for (k, v) in pairs {
            events.push(Scalar::str(k).into());
            events.push(trusted(v).into());
        }
        events.push(Event::MappingEnd);
        ok(&events)
    };
    let ints = doc(&[
        ("canonical", "12345"),
        ("decimal", "+12345"),
        ("octal", "0o14"),
        ("hexadecimal", "0xC"),
    ]);
    assert_eq!(
        ints,
        "canonical: 12345\ndecimal: +12345\noctal: 0o14\nhexadecimal: 0xC\n"
    );
    let floats = doc(&[
        ("canonical", "1.23015e+3"),
        ("exponential", "12.3015e+02"),
        ("fixed", "1230.15"),
        ("negative infinity", "-.inf"),
        ("not a number", ".nan"),
    ]);
    assert_eq!(
        floats,
        "canonical: 1.23015e+3\nexponential: 12.3015e+02\nfixed: 1230.15\nnegative infinity: -.inf\nnot a number: .nan\n"
    );
    use saphyr::{LoadableYamlNode, Yaml};
    let y = Yaml::load_from_str(&ints).unwrap();
    assert_eq!(y[0]["octal"].as_integer(), Some(12));
    assert_eq!(y[0]["hexadecimal"].as_integer(), Some(12));
    let y = Yaml::load_from_str(&floats).unwrap();
    assert_eq!(y[0]["canonical"].as_floating_point(), Some(1230.15));
    assert!(y[0]["not a number"].as_floating_point().unwrap().is_nan());
}

// ------------------------------------------------------------ verbatim styles

#[test]
fn every_style_verbatim_for_keys_and_values() {
    let out = ok(&[
        MAP,
        req("plain key", ScalarStyle::Plain).into(),
        req("single", ScalarStyle::SingleQuoted).into(),
        req("single key", ScalarStyle::SingleQuoted).into(),
        req("double", ScalarStyle::DoubleQuoted).into(),
        req("double key", ScalarStyle::DoubleQuoted).into(),
        req("plain value", ScalarStyle::Plain).into(),
        req("lit", ScalarStyle::Plain).into(),
        req("one line", ScalarStyle::Literal).into(),
        req("fold", ScalarStyle::Plain).into(),
        req("a\nb\n", ScalarStyle::Folded).into(),
        Event::MappingEnd,
    ]);
    assert_eq!(
        out,
        "plain key: 'single'\n'single key': \"double\"\n\"double key\": plain value\nlit: |-\n  one line\nfold: >\n  a\n\n  b\n"
    );
    let got = scalars(&out);
    let want = [
        ("plain key", PStyle::Plain),
        ("single", PStyle::SingleQuoted),
        ("single key", PStyle::SingleQuoted),
        ("double", PStyle::DoubleQuoted),
        ("double key", PStyle::DoubleQuoted),
        ("plain value", PStyle::Plain),
        ("lit", PStyle::Plain),
        ("one line", PStyle::Literal),
        ("fold", PStyle::Plain),
        ("a\nb\n", PStyle::Folded),
    ];
    assert_eq!(got.len(), want.len());
    for ((text, style, _), (wt, ws)) in got.iter().zip(want) {
        assert_eq!((text.as_str(), *style), (wt, ws));
    }
}

#[test]
fn block_scalars_at_the_root() {
    for (event, want) in [
        (req("x\ny\n", ScalarStyle::Literal), "|\n  x\n  y\n"),
        (req("x y", ScalarStyle::Folded), ">-\n  x y\n"),
        (
            req("x\n", ScalarStyle::Literal).chomping(Chomping::Keep),
            "|+\n  x\n...\n",
        ),
    ] {
        let out = ok(&[event.into()]);
        assert_eq!(out, want);
        assert_eq!(scalars(&out)[0].0, event_text(&event));
    }
    // With explicit document markers and several documents.
    let out = emit_all(
        Options::YAML_1_2.explicit_start(true),
        &[
            req("a\n", ScalarStyle::Literal).into(),
            req("b\n\n", ScalarStyle::Folded).into(),
        ],
    )
    .unwrap();
    assert_eq!(out, "---\n|\n  a\n---\n>+\n  b\n\n...\n");
    let got: Vec<_> = scalars(&out).into_iter().map(|s| s.0).collect();
    assert_eq!(got, ["a\n", "b\n\n"]);
}

fn event_text<'a>(s: &Scalar<'a>) -> &'a str {
    match s.value {
        ScalarValue::Str(t) => t,
        _ => unreachable!(),
    }
}

#[test]
fn trusted_plain_writes_what_the_schema_would_resolve() {
    // Under the core schema `yes` and `2001-12-14` are strings already;
    // under `Yaml11Safe` they are quoted unless trusted.
    let y11 = Options::YAML_1_1_SAFE;
    for text in ["yes", "2001-12-14", "1:20", "<<", "=", "1_000"] {
        assert_eq!(
            emit_all(Options::YAML_1_2, &[req(text, ScalarStyle::Plain).into()]).unwrap(),
            format!("{text}\n")
        );
        assert_eq!(
            refusal(y11, &[req(text, ScalarStyle::Plain).into()]),
            StyleRefusal::Resolves,
            "{text}"
        );
        assert_eq!(
            emit_all(y11, &[trusted(text).into()]).unwrap(),
            format!("{text}\n")
        );
    }
    for text in ["true", "~", "null", "1.e+21", "0x1F", ".inf", "+12"] {
        assert_eq!(
            refusal(Options::YAML_1_2, &[req(text, ScalarStyle::Plain).into()]),
            StyleRefusal::Resolves,
            "{text}"
        );
        let out = ok(&[SEQ, trusted(text).into(), Event::SequenceEnd]);
        assert_eq!(out, format!("- {text}\n"));
    }
    // Keys too, and inside flow collections.
    let out = ok(&[
        Event::MappingStart(Collection::new().style(CollectionStyle::Flow)),
        trusted("1").into(),
        trusted("1.e+21").into(),
        Event::MappingEnd,
    ]);
    assert_eq!(out, "{1: 1.e+21}\n");
    use saphyr::{LoadableYamlNode, Yaml};
    let y = Yaml::load_from_str(&out).unwrap();
    assert_eq!(y[0][1].as_floating_point(), Some(1e21));
}

#[test]
fn explicit_tags_decide_the_type_of_plain_text() {
    // A tag other than `!` makes the schema irrelevant (§3.3.2, §6.8.1).
    let out = ok(&[req("1.e+21", ScalarStyle::Plain)
        .tag(Tag::Yaml("float"))
        .into()]);
    assert_eq!(out, "!!float 1.e+21\n");
    let out = ok(&[req("true", ScalarStyle::Plain).tag(Tag::Yaml("str")).into()]);
    assert_eq!(out, "!!str true\n");
    // `!` is still checked: YAML 1.1 loaders resolve `! true` as a boolean.
    assert_eq!(
        refusal(
            Options::YAML_1_2,
            &[req("true", ScalarStyle::Plain).tag(Tag::NonSpecific).into()]
        ),
        StyleRefusal::Resolves
    );
    // `Prefer` keeps its behaviour: tagged text is still quoted.
    let out = ok(&[Scalar::str("true")
        .style(ScalarStyle::Plain)
        .tag(Tag::Yaml("str"))
        .into()]);
    assert_eq!(out, "!!str 'true'\n");
}

#[test]
fn trusted_plain_keys_compare_by_their_resolved_value() {
    let dup = |events: &[Event<'_>]| {
        assert_eq!(
            emit_all(Options::YAML_1_2, events).unwrap_err().kind(),
            &ErrorKind::DuplicateKey
        );
    };
    let v = Scalar::null();
    dup(&[MAP, trusted("1").into(), v.into(), Scalar::int(1).into()]);
    dup(&[MAP, trusted("0x1").into(), v.into(), Scalar::int(1).into()]);
    dup(&[MAP, trusted("~").into(), v.into(), Scalar::null().into()]);
    dup(&[
        MAP,
        trusted("yes").into(),
        v.into(),
        Scalar::str("yes").into(),
    ]);
    dup(&[
        MAP,
        trusted("1.e+21").into(),
        v.into(),
        trusted("1e21").into(),
    ]);
    // Different values are different keys.
    let out = ok(&[
        MAP,
        trusted("1").into(),
        v.into(),
        Scalar::str("1").into(),
        v.into(),
        trusted("1.0").into(),
        v.into(),
        Event::MappingEnd,
    ]);
    assert_eq!(out, "1: null\n'1': null\n1.0: null\n");
}

#[test]
fn chomping_requests() {
    let lit = |text, c| req(text, ScalarStyle::Literal).chomping(c);
    for (scalar, header) in [
        (lit("x", Chomping::Strip), "|-"),
        (lit("x", Chomping::Auto), "|-"),
        (lit("x\n", Chomping::Clip), "|"),
        (lit("x\n", Chomping::Auto), "|"),
        (lit("x\n", Chomping::Keep), "|+"),
        (lit("x\n\n", Chomping::Keep), "|+"),
        (lit("x\n\n", Chomping::Auto), "|+"),
    ] {
        let out = ok(&[SEQ, scalar.into(), Event::SequenceEnd]);
        assert!(out.starts_with(&format!("- {header}\n")), "{out:?}");
        assert_eq!(scalars(&out)[0].0, event_text(&scalar));
    }
    for scalar in [
        lit("x\n", Chomping::Strip),
        lit("x", Chomping::Clip),
        lit("x\n\n", Chomping::Clip),
        lit("x", Chomping::Keep),
    ] {
        assert_eq!(
            refusal(Options::YAML_1_2, &[SEQ, scalar.into()]),
            StyleRefusal::Chomping
        );
        // `Prefer` falls back to the indicator the text needs.
        let mut s = scalar;
        s.style_mode = StyleMode::Prefer;
        let out = ok(&[SEQ, s.into(), Event::SequenceEnd]);
        assert_eq!(scalars(&out)[0].0, event_text(&scalar));
    }
    // Chomping applies to automatically chosen block scalars too, and is
    // ignored by other styles.
    let out = ok(&[
        SEQ,
        Scalar::str("a\nb\n").chomping(Chomping::Keep).into(),
        Scalar::str("a").chomping(Chomping::Keep).into(),
        Event::SequenceEnd,
    ]);
    assert_eq!(out, "- |+\n  a\n  b\n- a\n");
}

// ------------------------------------------------------------ refusals

#[test]
fn every_refusal_reason() {
    use StyleRefusal as R;
    let core = Options::YAML_1_2;
    let in_seq = |s: Scalar<'static>| vec![SEQ, s.into()];
    let flow = |s: Scalar<'static>| {
        vec![
            Event::SequenceStart(Collection::new().style(CollectionStyle::Flow)),
            s.into(),
        ]
    };
    let as_key = |s: Scalar<'static>| vec![MAP, s.into()];
    let cases: Vec<(Options, Vec<Event<'static>>, R)> = vec![
        (
            core,
            in_seq(req("a: b", ScalarStyle::Plain)),
            R::PlainSyntax,
        ),
        (core, in_seq(req("- a", ScalarStyle::Plain)), R::PlainSyntax),
        (core, in_seq(req("#x", ScalarStyle::Plain)), R::PlainSyntax),
        (
            core,
            in_seq(req("a #x", ScalarStyle::Plain)),
            R::PlainSyntax,
        ),
        (
            core,
            in_seq(req(" lead", ScalarStyle::Plain)),
            R::PlainSyntax,
        ),
        (
            core,
            in_seq(req("trail ", ScalarStyle::Plain)),
            R::PlainSyntax,
        ),
        (core, in_seq(req("", ScalarStyle::Plain)), R::PlainSyntax),
        (
            core,
            vec![req("---", ScalarStyle::Plain).into()],
            R::PlainSyntax,
        ),
        (core, flow(req("a,b", ScalarStyle::Plain)), R::PlainSyntax),
        (core, flow(req("a?b", ScalarStyle::Plain)), R::PlainSyntax),
        // Trusting the resolution does not relax the grammar.
        (core, in_seq(trusted("a: b")), R::PlainSyntax),
        (core, flow(trusted("[1]")), R::PlainSyntax),
        (core, in_seq(req("true", ScalarStyle::Plain)), R::Resolves),
        (core, as_key(req("null", ScalarStyle::Plain)), R::Resolves),
        (
            core,
            in_seq(req("a\tb", ScalarStyle::Plain)),
            R::NeedsEscape,
        ),
        (core, in_seq(trusted("a\u{1}")), R::NeedsEscape),
        (
            core,
            in_seq(req("a\tb", ScalarStyle::SingleQuoted)),
            R::NeedsEscape,
        ),
        (
            core,
            in_seq(req("a\tb\n", ScalarStyle::Literal)),
            R::NeedsEscape,
        ),
        (core, in_seq(req("a\nb", ScalarStyle::Plain)), R::LineBreak),
        (
            core,
            in_seq(req("a\nb", ScalarStyle::SingleQuoted)),
            R::LineBreak,
        ),
        (
            core,
            flow(req("a\n", ScalarStyle::Literal)),
            R::BlockContext,
        ),
        (
            core,
            as_key(req("a\n", ScalarStyle::Folded)),
            R::BlockContext,
        ),
        (core, in_seq(req("", ScalarStyle::Literal)), R::Empty),
        (core, in_seq(req("\n\n", ScalarStyle::Folded)), R::Empty),
        (
            core,
            vec![req(" lead\n", ScalarStyle::Literal).into()],
            R::RootIndentationIndicator,
        ),
        (
            core.indent(10),
            in_seq(req(" lead\n", ScalarStyle::Literal)),
            R::IndentationIndicatorRange,
        ),
        (
            core,
            in_seq(req("x", ScalarStyle::Literal).chomping(Chomping::Keep)),
            R::Chomping,
        ),
        (
            core,
            in_seq(
                Scalar::int(1)
                    .style(ScalarStyle::SingleQuoted)
                    .style_mode(StyleMode::Require),
            ),
            R::NotAString,
        ),
        (
            core,
            in_seq(
                Scalar::null()
                    .style(ScalarStyle::Literal)
                    .style_mode(StyleMode::Trusted),
            ),
            R::NotAString,
        ),
    ];
    for (opts, events, want) in cases {
        assert_eq!(refusal(opts, &events), want, "{events:?}");
        // Under `Prefer` the same events always succeed and read back.
        let relaxed: Vec<Event<'_>> = events
            .iter()
            .map(|e| match e {
                Event::Scalar(s) => {
                    let mut s = *s;
                    s.style_mode = StyleMode::Prefer;
                    Event::Scalar(s)
                }
                e => *e,
            })
            .collect();
        let mut e = Emitter::with_options(String::new(), opts);
        for ev in &relaxed {
            e.emit(*ev).unwrap();
        }
    }
}

#[test]
fn a_refused_event_writes_nothing_and_stops_the_emitter() {
    let mut e = Emitter::new(String::new());
    e.emit(SEQ).unwrap();
    e.emit(req("a", ScalarStyle::Plain)).unwrap();
    let err = e.emit(req("true", ScalarStyle::Plain)).unwrap_err();
    assert_eq!(
        err.to_string(),
        "style Plain not allowed: the plain text would resolve to a non-string"
    );
    assert_eq!(e.get_ref(), "- a\n");
    assert_eq!(e.emit(Event::SequenceEnd).unwrap_err(), err);
}

#[test]
fn non_strings_accept_plain_and_any() {
    let out = ok(&[
        SEQ,
        Scalar::int(1)
            .style(ScalarStyle::Plain)
            .style_mode(StyleMode::Require)
            .into(),
        Scalar::bool(true).style_mode(StyleMode::Trusted).into(),
        Event::SequenceEnd,
    ]);
    assert_eq!(out, "- 1\n- true\n");
}

// ------------------------------------------------------------ collections

/// Per-collection flow / block style and the indentation width already
/// exist (`Collection::style`, `Options::indent`, `Options::flow_level`).
#[test]
fn collection_styles_and_indentation() {
    let out = emit_all(
        Options::YAML_1_2.indent(4),
        &[
            MAP,
            Scalar::str("block").into(),
            Event::SequenceStart(Collection::new().style(CollectionStyle::Block)),
            Scalar::int(1).into(),
            Event::MappingStart(Collection::new()),
            Scalar::str("k").into(),
            req("v\n", ScalarStyle::Literal).into(),
            Event::MappingEnd,
            Event::SequenceEnd,
            Scalar::str("flow").into(),
            Event::MappingStart(Collection::new().style(CollectionStyle::Flow)),
            Scalar::str("a").into(),
            Event::SequenceStart(Collection::new().style(CollectionStyle::Block)),
            req("x", ScalarStyle::DoubleQuoted).into(),
            Event::SequenceEnd,
            Event::MappingEnd,
            Event::MappingEnd,
        ],
    )
    .unwrap();
    // A block request inside a flow collection is flow: block collections
    // cannot appear there (§7.4).
    assert_eq!(
        out,
        "block:\n    - 1\n    -   k: |\n            v\nflow: {a: [\"x\"]}\n"
    );
    let got: Vec<_> = scalars(&out).into_iter().map(|s| s.0).collect();
    assert_eq!(got, ["block", "1", "k", "v\n", "flow", "a", "x"]);
}

// ------------------------------------------------------------ properties

mod props {
    use super::*;
    use proptest::prelude::*;

    const PIECES: &[&str] = &[
        "a",
        "b c",
        " ",
        "  ",
        "\n",
        "\n\n",
        "-",
        "- ",
        ":",
        ": ",
        "#",
        " #",
        "?",
        ",",
        "[",
        "}",
        "'",
        "\"",
        "|",
        ">",
        "!",
        "&",
        "*",
        "%",
        "@",
        "`",
        "---",
        "...",
        "true",
        "1",
        "1.e+21",
        "0x1F",
        "yes",
        "~",
        "null",
        "\t",
        "\u{1}",
        "é",
        "word word word word word word word",
    ];

    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(PIECES), 0..8).prop_map(|v| v.concat())
    }

    fn style() -> impl Strategy<Value = ScalarStyle> {
        prop::sample::select(
            &[
                ScalarStyle::Plain,
                ScalarStyle::SingleQuoted,
                ScalarStyle::DoubleQuoted,
                ScalarStyle::Literal,
                ScalarStyle::Folded,
            ][..],
        )
    }

    fn chomping() -> impl Strategy<Value = Chomping> {
        prop::sample::select(
            &[
                Chomping::Auto,
                Chomping::Strip,
                Chomping::Clip,
                Chomping::Keep,
            ][..],
        )
    }

    /// Where the scalar goes: 0 root, 1 map key, 2 map value, 3 sequence
    /// item, 4 nested sequence item, 5 flow sequence item, 6 flow map key,
    /// 7 explicit document.
    fn wrap<'a>(place: u8, s: Scalar<'a>) -> Vec<Event<'a>> {
        let flow = Collection::new().style(CollectionStyle::Flow);
        let s = Event::Scalar(s);
        let k = Event::Scalar(Scalar::str("k"));
        let v = Event::Scalar(Scalar::str("v"));
        match place {
            0 => vec![s],
            1 => vec![MAP, s, v, Event::MappingEnd],
            2 => vec![MAP, k, s, Event::MappingEnd],
            3 => vec![SEQ, s, Event::SequenceEnd],
            4 => vec![
                MAP,
                k,
                SEQ,
                SEQ,
                s,
                Event::SequenceEnd,
                Event::SequenceEnd,
                Event::MappingEnd,
            ],
            5 => vec![Event::SequenceStart(flow), s, Event::SequenceEnd],
            6 => vec![Event::MappingStart(flow), s, v, Event::MappingEnd],
            _ => vec![Event::DocumentStart, s, Event::DocumentEnd, v],
        }
    }

    fn options() -> impl Strategy<Value = Options> {
        (1usize..12, prop::option::of(1usize..60), any::<bool>()).prop_map(
            |(indent, width, y11)| {
                Options::YAML_1_2
                    .indent(indent)
                    .line_width(width)
                    .schema(if y11 {
                        Schema::Yaml11Safe
                    } else {
                        Schema::Core
                    })
            },
        )
    }

    /// The chomping indicator of the first block scalar header in `yaml`.
    fn header_chomping(yaml: &str) -> Chomping {
        let at = yaml.find(['|', '>']).unwrap();
        let rest = yaml[at + 1..].trim_start_matches(|c: char| c.is_ascii_digit());
        match rest.as_bytes()[0] {
            b'-' => Chomping::Strip,
            b'+' => Chomping::Keep,
            _ => Chomping::Clip,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 6000, ..ProptestConfig::default() })]

        /// A strict request either fails with `StyleNotAllowed` (and then
        /// `Prefer` writes the same event losslessly), or the document
        /// re-parses with exactly the requested text, style and chomping.
        #[test]
        fn strict_requests_are_exact_or_refused(
            text in text(),
            style in style(),
            trust in any::<bool>(),
            chomp in chomping(),
            place in 0u8..8,
            opts in options(),
        ) {
            let mode = if trust { StyleMode::Trusted } else { StyleMode::Require };
            let s = Scalar::str(&text).style(style).style_mode(mode).chomping(chomp);
            match emit_all(opts, &wrap(place, s)) {
                Ok(yaml) => {
                    let got = scalars(&yaml);
                    let i = match place { 2 | 4 => 1, _ => 0 };
                    let (t, st, _) = &got[i];
                    prop_assert_eq!(t, &text, "{}", yaml);
                    prop_assert_eq!(*st, pstyle(style), "{}", yaml);
                    if matches!(style, ScalarStyle::Literal | ScalarStyle::Folded) && chomp != Chomping::Auto {
                        prop_assert_eq!(header_chomping(&yaml), chomp, "{}", yaml);
                    }
                }
                Err(e) => {
                    prop_assert!(matches!(e.kind(), ErrorKind::StyleNotAllowed { .. }), "{:?}", e);
                    let relaxed = Scalar::str(&text).style(style).chomping(chomp);
                    let yaml = emit_all(opts, &wrap(place, relaxed)).expect("Prefer never refuses");
                    let got = scalars(&yaml);
                    let i = match place { 2 | 4 => 1, _ => 0 };
                    prop_assert_eq!(&got[i].0, &text, "{}", yaml);
                }
            }
        }
    }
}
