//! The event API: node properties (§6.8.1 tags, §6.9 anchors, §7.1
//! aliases), complex keys (§7.4.1, §8.2.2), documents and streams (§9),
//! style requests, event-order errors, and round trips of random event
//! streams through an independent parser.
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod model;

use utilify_yaml_emit::{
    Collection, CollectionStyle, Emitter, ErrorKind, Event, Options, Scalar, ScalarStyle,
    ScalarValue, Tag,
};

fn run(opts: Options, events: &[Event<'_>]) -> Result<String, utilify_yaml_emit::Error> {
    let mut e = Emitter::with_options(String::new(), opts);
    for ev in events {
        e.emit(*ev)?;
    }
    e.finish()
}

fn ok(events: &[Event<'_>]) -> String {
    run(Options::YAML_1_2, events).unwrap()
}

const SEQ: Event<'static> = Event::SequenceStart(Collection::new());
const MAP: Event<'static> = Event::MappingStart(Collection::new());
const END_SEQ: Event<'static> = Event::SequenceEnd;
const END_MAP: Event<'static> = Event::MappingEnd;

fn st(s: &str) -> Event<'_> {
    Event::Scalar(Scalar::str(s))
}

fn round_trips(yaml: &str) -> Vec<model::Canon> {
    model::parse(yaml)
        .unwrap_or_else(|e| panic!("{e}\n{yaml}"))
        .0
}

#[test]
fn tags_6_8_1() {
    // Shorthand local (`!`), secondary (`!!`) and verbatim (`!<>`) forms;
    // characters outside ns-tag-char / ns-uri-char are percent-encoded.
    let out = ok(&[
        SEQ,
        Event::Scalar(Scalar::str("a").tag(Tag::Local("point"))),
        Event::Scalar(Scalar::str("a").tag(Tag::Local("a b!{c}%#"))),
        Event::Scalar(Scalar::str("aGk=").tag(Tag::Yaml("binary"))),
        Event::Scalar(Scalar::str("a").tag(Tag::Verbatim("tag:example.com,2026:x>y"))),
        Event::Scalar(Scalar::str("12").tag(Tag::NonSpecific)),
        Event::SequenceStart(
            Collection::new()
                .tag(Tag::Yaml("set"))
                .style(CollectionStyle::Flow),
        ),
        END_SEQ,
        Event::MappingStart(Collection::new().tag(Tag::Local("m"))),
        st("k"),
        st("v"),
        END_MAP,
        END_SEQ,
    ]);
    assert_eq!(
        out,
        "- !point a\n- !a%20b%21%7Bc%7D%25%23 a\n- !!binary aGk=\n- !<tag:example.com,2026:x%3Ey> a\n- ! '12'\n- !!set []\n- !m\n  k: v\n"
    );
    let docs = round_trips(&out);
    let model::Canon::Seq(items, ..) = &docs[0] else {
        panic!()
    };
    let tags: Vec<_> = items
        .iter()
        .map(|n| match n {
            model::Canon::Scalar(_, _, t)
            | model::Canon::Seq(_, _, t)
            | model::Canon::Map(_, _, t) => t.clone().unwrap(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        tags,
        [
            "!point",
            "!a b!{c}%#",
            "tag:yaml.org,2002:binary",
            "tag:example.com,2026:x>y",
            "!",
            "tag:yaml.org,2002:set",
            "!m"
        ]
    );
    for bad in [Tag::Local(""), Tag::Yaml(""), Tag::Verbatim("")] {
        let r = run(
            Options::YAML_1_2,
            &[Event::Scalar(Scalar::str("a").tag(bad))],
        );
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::InvalidTag);
    }
}

#[test]
fn anchors_and_aliases_6_9_and_7_1() {
    let out = ok(&[
        MAP,
        st("base"),
        Event::MappingStart(Collection::new().anchor("b")),
        st("x"),
        Event::Scalar(Scalar::int(1)),
        END_MAP,
        st("copy"),
        Event::Alias("b"),
        Event::Scalar(Scalar::str("key").anchor("k:1")),
        Event::Scalar(Scalar::null()),
        // An alias as a key needs a space before `:`, which an anchor
        // name may contain.
        Event::Alias("k:1"),
        st("again"),
        st("list"),
        Event::SequenceStart(Collection::new().anchor("l")),
        st("a"),
        END_SEQ,
        END_MAP,
    ]);
    assert_eq!(
        out,
        "base: &b\n  x: 1\ncopy: *b\n&k:1 key: null\n*k:1 : again\nlist: &l\n  - a\n"
    );
    round_trips(&out);
    let flow = run(
        Options::YAML_1_2.flow_level(Some(0)),
        &[
            MAP,
            Event::Scalar(Scalar::str("a").anchor("x")),
            Event::Alias("x"),
            Event::Alias("x"),
            Event::Scalar(Scalar::int(2)),
            END_MAP,
        ],
    )
    .unwrap();
    assert_eq!(flow, "{&x a: *x, *x : 2}\n");
    round_trips(&flow);
    // A compact nested collection cannot follow properties on the `- `
    // line, so it starts on the next one.
    let out = ok(&[
        SEQ,
        Event::SequenceStart(Collection::new().anchor("s")),
        st("a"),
        END_SEQ,
        Event::MappingStart(Collection::new().anchor("m")),
        st("k"),
        st("v"),
        END_MAP,
        END_SEQ,
    ]);
    assert_eq!(out, "- &s\n  - a\n- &m\n  k: v\n");
    round_trips(&out);
    // YAML 1.1 parsers (libyaml, PyYAML) accept only `[A-Za-z0-9_-]`.
    let y11 = Options::YAML_1_1_SAFE;
    for bad in ["x:y", "é", "a.b", "*"] {
        assert!(
            run(
                Options::YAML_1_2,
                &[Event::Scalar(Scalar::str("a").anchor(bad))]
            )
            .is_ok()
        );
        let r = run(y11, &[Event::Scalar(Scalar::str("a").anchor(bad))]);
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::InvalidAnchor, "{bad:?}");
    }
    assert!(run(y11, &[Event::Scalar(Scalar::str("a").anchor("A-z_9"))]).is_ok());
    for bad in ["", "a b", "a,b", "x[", "{", "a\u{85}", "\t"] {
        let r = run(
            Options::YAML_1_2,
            &[Event::Scalar(Scalar::str("a").anchor(bad))],
        );
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::InvalidAnchor, "{bad:?}");
        let r = run(Options::YAML_1_2, &[Event::Alias(bad)]);
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::InvalidAnchor, "{bad:?}");
    }
}

#[test]
fn complex_keys_7_4_1_and_8_2_2() {
    // Collections as keys are explicit `? ` entries.
    let events = [
        MAP,
        SEQ,
        Event::Scalar(Scalar::int(1)),
        Event::Scalar(Scalar::int(2)),
        END_SEQ,
        st("pair"),
        MAP,
        st("a"),
        st("b"),
        END_MAP,
        SEQ,
        st("x"),
        END_SEQ,
        SEQ,
        END_SEQ,
        st("empty"),
        Event::Scalar(Scalar::int(7)),
        Event::Scalar(Scalar::bool(true)),
        END_MAP,
    ];
    let out = ok(&events);
    assert_eq!(
        out,
        "? - 1\n  - 2\n: pair\n? a: b\n: - x\n? []\n: empty\n7: true\n"
    );
    round_trips(&out);
    let flow = run(Options::YAML_1_2.flow_level(Some(0)), &events).unwrap();
    assert_eq!(
        flow,
        "{? [1, 2]: pair, ? {a: b}: [x], ? []: empty, 7: true}\n"
    );
    round_trips(&flow);
    let mixed = run(Options::YAML_1_2.flow_level(Some(1)), &events).unwrap();
    assert_eq!(
        mixed,
        "? [1, 2]\n: pair\n? {a: b}\n: [x]\n? []\n: empty\n7: true\n"
    );
    round_trips(&mixed);
}

#[test]
fn documents_9_1_and_9_2() {
    // A node after a complete root starts the next document.
    assert_eq!(
        ok(&[st("a"), st("b"), SEQ, END_SEQ]),
        "a\n---\nb\n---\n[]\n"
    );
    // Explicit markers.
    let o = Options::YAML_1_2.explicit_start(true).explicit_end(true);
    assert_eq!(
        run(o, &[st("a"), st("b")]).unwrap(),
        "---\na\n...\n---\nb\n...\n"
    );
    // A `%YAML` directive needs `---`, and a document suffix before a
    // later directive document (§9.2).
    let o = Options::YAML_1_2.version_directive(true);
    assert_eq!(
        run(o, &[st("a"), st("b")]).unwrap(),
        "%YAML 1.2\n---\na\n...\n%YAML 1.2\n---\nb\n"
    );
    // An explicitly started document without a root is empty (null).
    assert_eq!(
        ok(&[Event::DocumentStart, Event::DocumentEnd, st("x")]),
        "---\n---\nx\n"
    );
    // Keep chomping takes the trailing line breaks, so `...` ends the
    // document.
    assert_eq!(ok(&[st("a\n\n"), st("b")]), "|+\n  a\n\n...\n---\nb\n");
    // A block collection root with properties goes on the `---` line.
    assert_eq!(
        ok(&[
            Event::MappingStart(Collection::new().tag(Tag::Local("cfg"))),
            st("a"),
            st("b"),
            END_MAP
        ]),
        "--- !cfg\na: b\n"
    );
    assert_eq!(
        ok(&[
            Event::SequenceStart(Collection::new().anchor("r").style(CollectionStyle::Flow)),
            st("a"),
            END_SEQ
        ]),
        "&r [a]\n"
    );
    for out in [
        "a\n---\nb\n---\n[]\n",
        "%YAML 1.2\n---\na\n...\n%YAML 1.2\n---\nb\n",
        "---\n---\nx\n",
        "|+\n  a\n\n...\n---\nb\n",
        "--- !cfg\na: b\n",
    ] {
        assert!(!round_trips(out).is_empty());
    }
    let (docs, _) = model::parse("|+\n  a\n\n...\n---\nb\n").unwrap();
    assert_eq!(
        docs[0],
        model::Canon::Scalar(model::Sv::Str("a\n\n".into()), None, None)
    );
}

#[test]
fn style_requests_are_honoured_when_lossless() {
    let req =
        |text: &'static str, style: ScalarStyle| Event::Scalar(Scalar::str(text).style(style));
    let out = ok(&[
        SEQ,
        req("plain", ScalarStyle::DoubleQuoted),
        req("true", ScalarStyle::Plain), // would read as a boolean
        req("two words", ScalarStyle::SingleQuoted),
        req("a\u{1}", ScalarStyle::SingleQuoted), // needs an escape
        req("one line", ScalarStyle::Literal),
        req("folded text", ScalarStyle::Folded),
        req("x\ny", ScalarStyle::Plain),
        Event::SequenceStart(Collection::new().style(CollectionStyle::Flow)),
        req("x\ny", ScalarStyle::Literal), // no block scalars in flow
        END_SEQ,
        END_SEQ,
    ]);
    assert_eq!(
        out,
        "- \"plain\"\n- 'true'\n- 'two words'\n- \"a\\x01\"\n- |-\n  one line\n- >-\n  folded text\n- |-\n  x\n  y\n- [\"x\\ny\"]\n"
    );
    round_trips(&out);
    // Block style inside a flow collection is not possible.
    let out = ok(&[
        Event::SequenceStart(Collection::new().style(CollectionStyle::Flow)),
        Event::SequenceStart(Collection::new().style(CollectionStyle::Block)),
        st("a"),
        END_SEQ,
        END_SEQ,
    ]);
    assert_eq!(out, "[[a]]\n");
    // Block style below the flow level.
    let out = run(
        Options::YAML_1_2.flow_level(Some(0)),
        &[
            Event::SequenceStart(Collection::new().style(CollectionStyle::Block)),
            st("a"),
            END_SEQ,
        ],
    )
    .unwrap();
    assert_eq!(out, "- a\n");
}

#[test]
fn scalar_values() {
    let out = ok(&[
        SEQ,
        Event::Scalar(Scalar::null()),
        Event::Scalar(Scalar::bool(false)),
        Event::Scalar(Scalar::int(-170141183460469231731687303715884105728)),
        Event::Scalar(Scalar::new(ScalarValue::UInt(u128::MAX))),
        Event::Scalar(Scalar::float(1.0)),
        Event::Scalar(Scalar::float(-0.0)),
        Event::Scalar(Scalar::float(1e300)),
        Event::Scalar(Scalar::new(ScalarValue::Float32(0.1))),
        Event::Scalar(Scalar::new(ScalarValue::Number(1.0))),
        Event::Scalar(Scalar::new(ScalarValue::Number(f64::NAN))),
        Event::Scalar(Scalar::new(ScalarValue::Utf16(&[0x61, 0xD800]))),
        END_SEQ,
    ]);
    assert_eq!(
        out,
        "- null\n- false\n- -170141183460469231731687303715884105728\n- 340282366920938463463374607431768211455\n- 1.0\n- -0.0\n- 1.0e+300\n- 0.1\n- 1\n- .nan\n- \"a\\uD800\"\n"
    );
    let r = run(
        Options::YAML_1_2.lone_surrogates(utilify_yaml_emit::LoneSurrogates::Reject),
        &[Event::Scalar(Scalar::new(ScalarValue::Utf16(&[0xDC00])))],
    );
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::LoneSurrogate { unit: 0xDC00 }
    );
}

#[test]
fn verbatim_tags_must_be_local_tags_or_uris() {
    // YAML 1.2.2 Example 6.25: `!<!>` and `!<$:?>` are invalid.
    // RFC 3986 `URI` on the written (escaped) form: brackets only around
    // an IP literal host.
    for bad in [
        "!",
        "$:?",
        "no-scheme",
        ":x",
        "1a:b",
        "a b:c",
        "https://[invalid",
        "tag:x,2026:[x]",
        "http://[1::2::3]/",
    ] {
        let r = run(
            Options::YAML_1_2,
            &[Event::Scalar(Scalar::str("x").tag(Tag::Verbatim(bad)))],
        );
        assert_eq!(r.unwrap_err().kind(), &ErrorKind::InvalidTag, "{bad:?}");
    }
    for good in [
        "!local",
        "tag:yaml.org,2002:str",
        "urn:x",
        "x+y.z-w:",
        "http://[::1]:80/a b?c#d",
        "tag:x,2026:é%",
    ] {
        let r = run(
            Options::YAML_1_2,
            &[Event::Scalar(Scalar::str("x").tag(Tag::Verbatim(good)))],
        );
        assert!(r.is_ok(), "{good:?}");
    }
}

#[test]
fn aliases_must_follow_their_anchor_in_the_same_document() {
    // §7.1: an alias refers to the most recent preceding anchor of its
    // document (regression: an alias to the previous document was written).
    let r = run(
        Options::YAML_1_2,
        &[
            Event::Scalar(Scalar::str("a").anchor("x")),
            Event::Alias("x"),
        ],
    );
    assert_eq!(r.unwrap_err().kind(), &ErrorKind::UndefinedAlias);
    let r = run(Options::YAML_1_2, &[SEQ, Event::Alias("y"), END_SEQ]);
    assert_eq!(r.unwrap_err().kind(), &ErrorKind::UndefinedAlias);
    // An alias inside the node it refers to (a recursive graph) is fine.
    assert_eq!(
        ok(&[
            Event::SequenceStart(Collection::new().anchor("r")),
            Event::Alias("r"),
            END_SEQ
        ]),
        "--- &r\n- *r\n"
    );
}

#[test]
fn duplicate_scalar_keys_are_rejected() {
    // §3.2.1.1: keys are unique, compared as a core-schema parser reads
    // them (regression: `{None: a, Some(()): b}` wrote two `null` keys).
    let dup: &[&[Event<'_>]] = &[
        &[
            MAP,
            Event::Scalar(Scalar::null()),
            st("a"),
            Event::Scalar(Scalar::null()),
            st("b"),
            END_MAP,
        ],
        &[MAP, st("k"), st("a"), st("k"), st("b"), END_MAP],
        &[
            MAP,
            Event::Scalar(Scalar::int(1)),
            st("a"),
            Event::Scalar(Scalar::new(ScalarValue::UInt(1))),
            st("b"),
            END_MAP,
        ],
        &[
            MAP,
            Event::Scalar(Scalar::new(ScalarValue::Number(2.0))),
            st("a"),
            Event::Scalar(Scalar::int(2)),
            st("b"),
            END_MAP,
        ],
        &[
            MAP,
            Event::Scalar(Scalar::float(0.0)),
            st("a"),
            Event::Scalar(Scalar::float(-0.0)),
            st("b"),
            END_MAP,
        ],
    ];
    for events in dup {
        let r = run(Options::YAML_1_2, events);
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::DuplicateKey,
            "{events:?}"
        );
        assert!(run(Options::YAML_1_2.unique_keys(false), events).is_ok());
    }
    // Different values, types or tags are different keys; nested mappings
    // have their own keys.
    let fine: &[Event<'_>] = &[
        MAP,
        st("1"),
        st("a"),
        Event::Scalar(Scalar::int(1)),
        st("a"),
        Event::Scalar(Scalar::float(1.0)),
        st("a"),
        Event::Scalar(Scalar::str("1").tag(Tag::Local("t"))),
        st("a"),
        Event::Scalar(Scalar::float(f64::NAN)),
        st("a"),
        st("m"),
        MAP,
        st("1"),
        st("b"),
        END_MAP,
        END_MAP,
    ];
    assert!(run(Options::YAML_1_2, fine).is_ok());
}

#[test]
fn duplicate_keys_compare_the_emitted_value_and_expanded_tag() {
    let pair = |a: Scalar<'static>, b: Scalar<'static>| {
        run(
            Options::YAML_1_2,
            &[
                MAP,
                Event::Scalar(a),
                st("x"),
                Event::Scalar(b),
                st("y"),
                END_MAP,
            ],
        )
    };
    let f32_01 = Scalar::new(ScalarValue::Float32(0.1));
    let dup = [
        // Both written `0.1`.
        (f32_01, Scalar::float(0.1)),
        // A string, `!!str`, `!<tag:yaml.org,2002:str>` and `!` are all
        // `tag:yaml.org,2002:str` (§3.2.1.3, §6.8.1).
        (Scalar::str("k"), Scalar::str("k").tag(Tag::Yaml("str"))),
        (
            Scalar::str("k"),
            Scalar::str("k").tag(Tag::Verbatim("tag:yaml.org,2002:str")),
        ),
        (Scalar::str("5"), Scalar::int(5).tag(Tag::NonSpecific)),
        (Scalar::int(5), Scalar::int(5).tag(Tag::Yaml("int"))),
        (
            Scalar::str("k").tag(Tag::Local("t")),
            Scalar::str("k").tag(Tag::Verbatim("!t")),
        ),
    ];
    for (a, b) in dup {
        assert_eq!(
            pair(a, b).unwrap_err().kind(),
            &ErrorKind::DuplicateKey,
            "{a:?} {b:?}"
        );
    }
    let distinct = [
        // `0.1` and `0.10000000149011612`.
        (f32_01, Scalar::float(f64::from(0.1_f32))),
        (Scalar::str("5"), Scalar::int(5)),
        (Scalar::int(1), Scalar::float(1.0)),
        (Scalar::str("k"), Scalar::str("k").tag(Tag::Local("t"))),
        (
            Scalar::new(ScalarValue::Utf16(&[0x61, 0xD800])),
            Scalar::str("a\u{fffd}"),
        ),
    ];
    for (a, b) in distinct {
        assert!(pair(a, b).is_ok(), "{a:?} {b:?}");
    }
}

#[test]
fn tracking_and_event_size_are_limited() {
    let keys: Vec<String> = (0..1000).map(|i| format!("key{i}")).collect();
    let mut events = vec![MAP];
    for k in &keys {
        events.push(st(k));
        events.push(Event::Scalar(Scalar::null()));
    }
    events.push(END_MAP);
    // About 40 bytes per key: 1000 keys need about 40 KB.
    let tight = Options::YAML_1_2.max_tracked(10_000);
    let r = run(tight, &events);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::TrackingLimitExceeded { limit: 10_000 }
    );
    assert!(run(tight.unique_keys(false), &events).is_ok());
    // Keys are released when their mapping ends.
    let mut many = vec![SEQ];
    for _ in 0..20 {
        many.extend_from_slice(&events);
    }
    many.push(END_SEQ);
    assert!(run(Options::YAML_1_2.max_tracked(60_000), &many).is_ok());
    // Anchors count until the document ends.
    let names: Vec<String> = (0..1000).map(|i| format!("a{i}")).collect();
    let mut anchored = vec![SEQ];
    for n in &names {
        anchored.push(Event::Scalar(Scalar::null().anchor(n)));
    }
    anchored.push(END_SEQ);
    let r = run(Options::YAML_1_2.max_tracked(10_000), &anchored);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::TrackingLimitExceeded { limit: 10_000 }
    );
    let mut docs = Vec::new();
    for n in &names {
        docs.push(Event::Scalar(Scalar::null().anchor(n)));
    }
    assert!(run(Options::YAML_1_2.max_tracked(10_000), &docs).is_ok());

    // Event size, checked before allocating.
    let big = "x".repeat(1001);
    let o = Options::YAML_1_2.max_event_len(1000);
    let r = run(o, &[Event::Scalar(Scalar::str(&big))]);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::EventTooLarge { limit: 1000 }
    );
    let r = run(
        o,
        &[Event::Scalar(Scalar::str(&big[..990]).anchor(&big[..11]))],
    );
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::EventTooLarge { limit: 1000 }
    );
    assert!(run(o, &[Event::Scalar(Scalar::str(&big[..1000]))]).is_ok());
    let r = run(
        o,
        &[Event::SequenceStart(
            Collection::new().tag(Tag::Local(&big)),
        )],
    );
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::EventTooLarge { limit: 1000 }
    );
}

#[cfg(feature = "std")]
#[test]
fn io_errors_keep_the_output_and_can_be_retried() {
    /// Accepts `budget` bytes, then fails until the budget is raised.
    struct Flaky {
        data: Vec<u8>,
        budget: usize,
    }
    impl std::io::Write for Flaky {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.budget == 0 {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            let n = b.len().min(self.budget);
            self.budget -= n;
            self.data.extend_from_slice(&b[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if self.budget == 0 {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            Ok(())
        }
    }
    let events = [
        MAP,
        st("alpha"),
        st("one two three"),
        st("beta"),
        st("x\ny\n"),
        END_MAP,
    ];
    let want = ok(&events);
    let mut e = Emitter::from_io(
        Flaky {
            data: Vec::new(),
            budget: 3,
        },
        Options::YAML_1_2,
    );
    let mut failures = 0;
    let mut refused = 0;
    let timed_out = std::io::ErrorKind::TimedOut;
    for ev in &events {
        loop {
            let before = e.events();
            match e.emit(*ev) {
                Ok(()) => break,
                Err(err) => {
                    failures += 1;
                    e.get_mut().get_mut().budget = 4;
                    // Kept output never exceeds one event's.
                    assert!(e.get_ref().pending().len() <= 64);
                    if e.events() > before {
                        // Taken: its unwritten output is kept.
                        assert_eq!(err.kind(), &ErrorKind::Io(timed_out));
                        break;
                    }
                    // Refused (earlier output still kept): emit it again.
                    assert_eq!(err.kind(), &ErrorKind::OutputPending(timed_out));
                    refused += 1;
                }
            }
        }
    }
    assert!(refused > 0);
    assert!(failures > 0);
    while e.flush().is_err() {
        e.get_mut().get_mut().budget = 4;
    }
    let out = e.finish().unwrap().into_inner();
    assert_eq!(String::from_utf8(out.data).unwrap(), want);
}

#[cfg(feature = "std")]
#[test]
fn a_failing_sink_keeps_at_most_one_event() {
    // Regression: every refused write left its event's output behind, so
    // sixteen 1 MiB scalars against a failing sink kept 16.7 MB.
    struct Down;
    impl std::io::Write for Down {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::TimedOut.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::TimedOut.into())
        }
    }
    let big = "x".repeat(1 << 20);
    let mut e = Emitter::from_io(Down, Options::YAML_1_2);
    e.emit(SEQ).unwrap(); // nothing to write yet
    let first = e.emit(st(&big)).unwrap_err();
    assert_eq!(first.kind(), &ErrorKind::Io(std::io::ErrorKind::TimedOut));
    for _ in 0..15 {
        let err = e.emit(st(&big)).unwrap_err();
        assert_eq!(
            err.kind(),
            &ErrorKind::OutputPending(std::io::ErrorKind::TimedOut)
        );
    }
    let kept = e.get_ref().pending().len();
    assert!(kept <= (1 << 20) + 64, "{kept}");
    assert_eq!(e.events(), 2);
}

#[test]
fn rendered_output_is_limited() {
    // A block scalar repeats its indentation on every line.
    let lines = "x\n".repeat(1000);
    let mut events = vec![SEQ; 50];
    events.push(st(&lines));
    events.extend(std::iter::repeat_n(END_SEQ, 50));
    let o = Options::YAML_1_2.max_rendered_len(50_000);
    let r = run(o, &events);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::RenderedTooLarge { limit: 50_000 }
    );
    assert!(run(Options::YAML_1_2, &events).is_ok());
    // Inline styles too (escapes).
    let ctl = "\u{1}".repeat(100);
    let r = run(Options::YAML_1_2.max_rendered_len(300), &[st(&ctl)]);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::RenderedTooLarge { limit: 300 }
    );
    assert!(run(Options::YAML_1_2.max_rendered_len(402), &[st(&ctl)]).is_ok());
}

#[test]
fn core_tagged_keys_compare_by_value() {
    let pair = |a: Scalar<'static>, b: Scalar<'static>| {
        run(
            Options::YAML_1_2,
            &[
                MAP,
                Event::Scalar(a),
                st("x"),
                Event::Scalar(b),
                st("y"),
                END_MAP,
            ],
        )
    };
    let dup = [
        (
            Scalar::float(0.1),
            Scalar::str("0.1").tag(Tag::Yaml("float")),
        ),
        (Scalar::int(1), Scalar::str("0x1").tag(Tag::Yaml("int"))),
        (
            Scalar::int(8),
            Scalar::str("0o10").tag(Tag::Verbatim("tag:yaml.org,2002:int")),
        ),
        (
            Scalar::bool(true),
            Scalar::str("TRUE").tag(Tag::Yaml("bool")),
        ),
        (Scalar::null(), Scalar::str("~").tag(Tag::Yaml("null"))),
        (Scalar::float(1.0), Scalar::int(1).tag(Tag::Yaml("float"))),
        (
            Scalar::str("+7").tag(Tag::Yaml("int")),
            Scalar::str("007").tag(Tag::Yaml("int")),
        ),
    ];
    for (a, b) in dup {
        assert_eq!(
            pair(a, b).unwrap_err().kind(),
            &ErrorKind::DuplicateKey,
            "{a:?} {b:?}"
        );
    }
    let distinct = [
        // Raw text must not collide with a canonical form.
        (
            Scalar::float(2.0),
            Scalar::str("4000000000000000").tag(Tag::Yaml("float")),
        ),
        // Tag and value are separate fields.
        (
            Scalar::str("z").tag(Tag::Local("x\u{0}y")),
            Scalar::str("y\u{0}z").tag(Tag::Local("x")),
        ),
        // Not a valid int: compared as text.
        (Scalar::str("0x").tag(Tag::Yaml("int")), Scalar::int(0)),
        (Scalar::str("1").tag(Tag::Local("int")), Scalar::int(1)),
    ];
    for (a, b) in distinct {
        assert!(pair(a, b).is_ok(), "{a:?} {b:?}");
    }
}

#[test]
fn event_order_errors() {
    let bad: &[&[Event<'_>]] = &[
        &[END_SEQ],
        &[END_MAP],
        &[SEQ, END_MAP],
        &[MAP, END_SEQ],
        &[MAP, st("k"), END_MAP],
        &[Event::DocumentEnd],
        &[SEQ, Event::DocumentEnd],
        &[SEQ, Event::DocumentStart],
        &[SEQ],
        &[MAP, st("k")],
    ];
    for events in bad {
        let r = run(Options::YAML_1_2, events);
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::UnexpectedEvent,
            "{events:?}"
        );
    }
    // The emitter is poisoned after an error.
    let mut e = Emitter::new(String::new());
    assert!(e.emit(END_SEQ).is_err());
    assert_eq!(
        e.emit(st("a")).unwrap_err().kind(),
        &ErrorKind::UnexpectedEvent
    );
    // Indentation is checked.
    let r = run(Options::YAML_1_2.indent(0), &[st("a")]);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::InvalidIndent { indent: 0 }
    );
}

#[test]
fn depth_limit_counts_every_collection() {
    let o = Options::YAML_1_2.max_depth(2);
    assert!(run(o, &[SEQ, SEQ, END_SEQ, END_SEQ]).is_ok());
    let r = run(o, &[SEQ, SEQ, SEQ]);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::DepthLimitExceeded { limit: 2 }
    );
    let r = run(Options::YAML_1_2.max_depth(0), &[MAP]);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::DepthLimitExceeded { limit: 0 }
    );
}

#[cfg(feature = "std")]
#[test]
fn io_sink_errors_keep_the_io_error() {
    struct Full;
    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut e = Emitter::from_io(Full, Options::YAML_1_2);
    let err = e.emit(st("a")).unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::Io(std::io::ErrorKind::StorageFull));
    assert!(err.is_io());
    let src = std::error::Error::source(&err).unwrap();
    assert_eq!(src.to_string(), "full");
    let io: std::io::Error = err.into();
    assert_eq!(io.kind(), std::io::ErrorKind::StorageFull);
}

#[test]
fn fmt_sink_errors_are_write_errors() {
    struct Bad;
    impl std::fmt::Write for Bad {
        fn write_str(&mut self, _: &str) -> std::fmt::Result {
            Err(std::fmt::Error)
        }
    }
    let mut e = Emitter::new(Bad);
    assert_eq!(e.emit(st("a")).unwrap_err().kind(), &ErrorKind::Write);
}

#[test]
fn errors_are_send_sync_clone_and_display() {
    fn assert_traits<T: Send + Sync + Clone + std::error::Error + 'static>() {}
    assert_traits::<utilify_yaml_emit::Error>();
    fn assert_send<T: Send + Sync>() {}
    assert_send::<Emitter<String>>();
    let e = run(Options::YAML_1_2.max_depth(0), &[SEQ]).unwrap_err();
    assert_eq!(e.to_string(), "value is nested more than 0 levels deep");
    let e = run(Options::YAML_1_2, &[END_SEQ]).unwrap_err();
    assert_eq!(e.to_string(), "unexpected event: sequence end");
}

mod props {
    use super::model::{self, Node, Sv, TagM};
    use proptest::prelude::*;
    use utilify_yaml_emit::{
        CollectionStyle, LoneSurrogates, Options, QuoteStyle, ScalarStyle, Schema,
    };

    const CHARS: &[char] = &[
        'a', 'b', 'Y', 'e', 'x', 'n', '0', '1', '7', ' ', ' ', '\n', '\n', '\t', '\r', '-', '?',
        ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '.',
        '_', '+', '~', '=', '<', '\\', 'é', '😀', '\u{85}', '\u{a0}', '\u{2028}', '\u{feff}',
        '\u{3000}', '\u{0}', '\u{1}', '\u{7f}',
    ];

    fn text() -> impl Strategy<Value = String> {
        prop_oneof![
            prop::collection::vec(prop::sample::select(CHARS), 0..10)
                .prop_map(|v| v.into_iter().collect()),
            prop::collection::vec(
                prop::sample::select(
                    &[
                        "word",
                        " ",
                        "\n",
                        "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
                        "- ",
                        "\n\n",
                        "  "
                    ][..]
                ),
                0..30
            )
            .prop_map(|v| v.concat()),
            prop::sample::select(
                &[
                    "null", "~", "true", "0x1F", "1e3", ".inf", "---", "...", "yes", "1:2"
                ][..]
            )
            .prop_map(String::from),
            any::<String>(),
        ]
    }

    fn scalar_style() -> impl Strategy<Value = ScalarStyle> {
        prop::sample::select(
            &[
                ScalarStyle::Any,
                ScalarStyle::Any,
                ScalarStyle::Plain,
                ScalarStyle::SingleQuoted,
                ScalarStyle::DoubleQuoted,
                ScalarStyle::Literal,
                ScalarStyle::Folded,
            ][..],
        )
    }

    fn coll_style() -> impl Strategy<Value = CollectionStyle> {
        prop::sample::select(
            &[
                CollectionStyle::Any,
                CollectionStyle::Any,
                CollectionStyle::Block,
                CollectionStyle::Flow,
            ][..],
        )
    }

    fn anchor() -> impl Strategy<Value = Option<String>> {
        prop::option::weighted(
            0.2,
            prop::sample::select(&["a", "b", "x-y", "1", "_"][..]).prop_map(String::from),
        )
    }

    fn tag() -> impl Strategy<Value = Option<TagM>> {
        prop::option::weighted(
            0.15,
            prop_oneof![
                Just(TagM::NonSpecific),
                // saphyr-parser 0.2 decodes `%XX` escapes of non-ASCII
                // tag characters wrongly (`%C3%A9` gives U+C3A9), so tag text
                // is ASCII here; the Python and JavaScript interop checks
                // cover the rest.
                text()
                    .prop_map(|s| s.chars().filter(char::is_ascii).collect::<String>())
                    .prop_filter("non-empty", |s| !s.is_empty())
                    .prop_map(TagM::Local),
                Just(TagM::Yaml("str".into())),
                Just(TagM::Verbatim("tag:example.com,2026:p".into())),
                Just(TagM::Local("x!y".into())),
            ],
        )
    }

    fn sv() -> impl Strategy<Value = Sv> {
        prop_oneof![
            Just(Sv::Null),
            any::<bool>().prop_map(Sv::Bool),
            any::<i64>().prop_map(|i| Sv::Int(i.into())),
            any::<f64>().prop_map(Sv::Float),
            text().prop_map(Sv::Str),
            text().prop_map(Sv::Str),
        ]
    }

    fn node() -> impl Strategy<Value = Node> {
        let leaf = prop_oneof![
            8 => (sv(), anchor(), tag(), scalar_style()).prop_map(|(v, anchor, tag, style)| {
                // Tags are only checked on strings (a tagged scalar's text
                // is reported raw).
                let tag = if matches!(v, Sv::Str(_)) { tag } else { None };
                Node::Scalar { v, anchor, tag, style }
            }),
            1 => prop::sample::select(&["a", "b", "x-y"][..]).prop_map(|a| Node::Alias(a.into())),
        ];
        leaf.prop_recursive(5, 48, 5, |inner| {
            prop_oneof![
                (
                    prop::collection::vec(inner.clone(), 0..5),
                    anchor(),
                    tag(),
                    coll_style()
                )
                    .prop_map(|(items, anchor, tag, style)| Node::Seq {
                        items,
                        anchor,
                        tag,
                        style
                    }),
                (
                    prop::collection::vec((inner.clone(), inner), 0..5),
                    anchor(),
                    tag(),
                    coll_style()
                )
                    .prop_map(|(entries, anchor, tag, style)| Node::Map {
                        entries,
                        anchor,
                        tag,
                        style
                    }),
            ]
        })
    }

    /// Replaces aliases to anchors not defined before them with scalars.
    fn fix_aliases(n: &mut Node, defined: &mut Vec<String>) {
        match n {
            Node::Alias(a) => {
                if !defined.contains(a) {
                    *n = model::s(a);
                }
            }
            Node::Scalar { anchor, .. } => defined.extend(anchor.clone()),
            Node::Seq { items, anchor, .. } => {
                defined.extend(anchor.clone());
                for i in items {
                    fix_aliases(i, defined);
                }
            }
            Node::Map {
                entries, anchor, ..
            } => {
                defined.extend(anchor.clone());
                for (k, v) in entries {
                    fix_aliases(k, defined);
                    fix_aliases(v, defined);
                }
            }
        }
    }

    fn docs() -> impl Strategy<Value = Vec<Node>> {
        prop::collection::vec(node(), 1..3).prop_map(|mut docs| {
            for d in &mut docs {
                fix_aliases(d, &mut Vec::new());
            }
            docs
        })
    }

    fn options() -> impl Strategy<Value = Options> {
        (
            1usize..12,
            prop::option::of(0usize..120),
            prop::option::of(0usize..4),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            (any::<bool>(), any::<bool>(), any::<bool>()),
        )
            .prop_map(
                |(indent, width, flow, y11, double, block, (start, end, directive))| {
                    Options::YAML_1_2
                        .indent(indent)
                        .line_width(width)
                        .flow_level(flow)
                        .schema(if y11 {
                            Schema::Yaml11Safe
                        } else {
                            Schema::Core
                        })
                        .quote_style(if double {
                            QuoteStyle::Double
                        } else {
                            QuoteStyle::Single
                        })
                        .block_scalars(block)
                        .explicit_start(start)
                        .explicit_end(end)
                        .version_directive(directive)
                        .lone_surrogates(LoneSurrogates::Reject)
                        // Random keys repeat; the parser compares events.
                        .unique_keys(false)
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 3000, ..ProptestConfig::default() })]

        /// Every event stream round-trips through saphyr-parser: same
        /// scalars (core schema types), collections, key order, anchors,
        /// aliases and tags.
        #[test]
        fn event_streams_round_trip(docs in docs(), opts in options()) {
            let yaml = model::emit_docs(&docs, opts).expect("emits");
            let (back, _) = model::parse(&yaml).map_err(|e| TestCaseError::fail(format!("{e}\n{yaml}")))?;
            let want = model::canon_docs(&docs);
            prop_assert_eq!(back.len(), want.len(), "{}", yaml);
            for (w, b) in want.iter().zip(&back) {
                prop_assert!(model::same(w, b), "{:?}\n{}\n{:?}", w, yaml, b);
            }
        }
    }
}
