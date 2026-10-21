"""Event-level interoperability check of utilify-yaml-emit's event API with
PyYAML and ruamel.yaml: every stream written by `examples/emit_events.rs`
must parse back to the same events (anchors by name, aliases, tags with
`%`-escapes decoded as UTF-8, scalar text), and every untagged plain scalar
must resolve to a string under YAML 1.1 rules.

    python3 -m venv /tmp/yaml-venv
    /tmp/yaml-venv/bin/pip install pyyaml==6.0.3 ruamel.yaml==0.19.1
    cargo run -p utilify-yaml-emit --example emit_events -- 3000 1202 > /tmp/events.json
    /tmp/yaml-venv/bin/python -I tools/yaml-emit/verify_events.py /tmp/events.json
"""

import json
import sys
import warnings

import yaml
from ruamel.yaml import YAML
from ruamel.yaml import events as rev

warnings.simplefilter("ignore")


def from_pyyaml(text):
    resolver = yaml.resolver.Resolver()
    out = []
    for e in yaml.parse(text):
        if isinstance(e, yaml.DocumentStartEvent):
            out.append(["DocumentStart"])
        elif isinstance(e, yaml.DocumentEndEvent):
            out.append(["DocumentEnd"])
        elif isinstance(e, yaml.SequenceStartEvent):
            out.append(["SequenceStart", e.anchor, e.tag])
        elif isinstance(e, yaml.SequenceEndEvent):
            out.append(["SequenceEnd"])
        elif isinstance(e, yaml.MappingStartEvent):
            out.append(["MappingStart", e.anchor, e.tag])
        elif isinstance(e, yaml.MappingEndEvent):
            out.append(["MappingEnd"])
        elif isinstance(e, yaml.AliasEvent):
            out.append(["Alias", e.anchor])
        elif isinstance(e, yaml.ScalarEvent):
            tag = e.tag
            if tag is None:
                if e.style is None:  # plain: must resolve to a string
                    resolved = resolver.resolve(yaml.ScalarNode, e.value, (True, False))
                    if resolved != "tag:yaml.org,2002:str":
                        tag = "RESOLVED " + resolved
            out.append(["Scalar", e.anchor, tag, e.value])
    return out


def from_ruamel(text):
    y = YAML(typ="safe", pure=True)
    resolver = yaml.resolver.Resolver()  # YAML 1.1 implicit types
    out = []
    for e in y.parse(text):
        name = type(e).__name__
        if name == "DocumentStartEvent":
            out.append(["DocumentStart"])
        elif name == "DocumentEndEvent":
            out.append(["DocumentEnd"])
        elif name in ("SequenceStartEvent", "MappingStartEvent"):
            tag = e.ctag if hasattr(e, "ctag") else e.tag
            tag = None if tag is None else str(tag)
            out.append([name.replace("Event", ""), e.anchor, tag])
        elif name in ("SequenceEndEvent", "MappingEndEvent"):
            out.append([name.replace("Event", "")])
        elif name == "AliasEvent":
            out.append(["Alias", e.anchor])
        elif name == "ScalarEvent":
            tag = e.ctag if hasattr(e, "ctag") else e.tag
            tag = None if tag is None else str(tag)
            if tag is None and e.style is None:
                resolved = resolver.resolve(yaml.ScalarNode, e.value, (True, False))
                if resolved != "tag:yaml.org,2002:str":
                    tag = "RESOLVED " + str(resolved)
            out.append(["Scalar", e.anchor, tag, e.value])
    return out


def main():
    records = json.load(open(sys.argv[1], encoding="utf-8"))
    failures = []
    counts = {"pyyaml": 0, "ruamel": 0}
    skipped = 0
    for r in records:
        for name, parse in (("pyyaml", from_pyyaml), ("ruamel", from_ruamel)):
            # ruamel.yaml 0.19.1 cannot decode `%25` (a literal `%`) in a tag
            # (ValueError, or a wrong character); PyYAML can.
            if name == "ruamel" and "%25" in r["yaml"]:
                skipped += 1
                continue
            counts[name] += 1
            try:
                got, err = parse(r["yaml"]), None
            except Exception as e:  # noqa: BLE001 - any parser error is a failure
                got, err = None, f"{type(e).__name__}: {e}"
            if err is not None or got != r["events"]:
                failures.append({"parser": name, "yaml": r["yaml"], "error": err, "want": r["events"], "got": got})
    for k, n in counts.items():
        print(f"{k}: {n} streams")
    print(f"ruamel skipped (tags with a literal %): {skipped}")
    print(f"failures: {len(failures)}")
    for f in failures[:10]:
        print(json.dumps(f, ensure_ascii=False)[:2000])
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
