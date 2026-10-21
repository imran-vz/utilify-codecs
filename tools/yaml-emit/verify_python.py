"""Interoperability check of utilify-yaml-emit's output with two Python
loaders, PyYAML and ruamel.yaml: every document must load back to the value
it was written from.

Checked loaders (tested with PyYAML 6.0.3 and ruamel.yaml 0.19.1):

* YAML_1_1_SAFE presets, typed: PyYAML `safe_load` (YAML 1.1), ruamel.yaml's
  safe loader (its default, nominally YAML 1.2) and ruamel.yaml with a
  `%YAML 1.1` directive. Types, strings, numbers and key order must match.
* YAML_1_2 presets (core-schema quoting), structure only: PyYAML's
  `BaseLoader` and ruamel.yaml's `base` loader, which read every scalar as
  a string. Arrays, objects, key order and the text of every string must
  match; non-string scalars may read as any text. A typed check would be
  wrong here: both loaders resolve types the core schema does not have
  (`1_000`, `2001-12-14`, `=`, `<<`, and PyYAML `yes`, `0777`), which core
  output deliberately leaves plain.

    python3 -m venv /tmp/yaml-venv
    /tmp/yaml-venv/bin/pip install pyyaml==6.0.3 ruamel.yaml==0.19.1
    cargo run -p utilify-yaml-emit --example emit_corpus -- \
      crates/utilify-yaml-emit/tests/fixtures/corpus.json > /tmp/emitted.json
    /tmp/yaml-venv/bin/python -I tools/yaml-emit/verify_python.py /tmp/emitted.json

Values are compared strictly: same types (bool is not a number, all numbers
compare as doubles, so `1` and `1.0` are equal), same strings, same key
order, `-0` kept apart from `0`, NaN equal to NaN. Values holding lone
surrogates are skipped: Python loaders produce Unicode strings and reject
`\\uD800`-style escapes, as the README states.
"""

import json
import math
import sys
import warnings

import yaml
from ruamel.yaml import YAML

sys.setrecursionlimit(100_000)
# ruamel.yaml warns about (and still loads) YAML 1.1 floats without a dot.
warnings.simplefilter("ignore")


def same(a, b):
    if isinstance(a, bool) or isinstance(b, bool):
        return type(a) is type(b) and a == b
    if a is None or b is None:
        return a is None and b is None
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        x, y = float(a), float(b)
        if math.isnan(x) or math.isnan(y):
            return math.isnan(x) and math.isnan(y)
        return x == y and math.copysign(1, x) == math.copysign(1, y)
    if isinstance(a, str) and isinstance(b, str):
        return a == b
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    if isinstance(a, dict) and isinstance(b, dict):
        return list(a.keys()) == list(b.keys()) and all(same(a[k], b[k]) for k in a)
    return False


def same_structure(expected, got):
    """`got` comes from a loader that reads every scalar as a string."""
    if isinstance(expected, str):
        return isinstance(got, str) and expected == got
    if isinstance(expected, list):
        return isinstance(got, list) and len(expected) == len(got) and all(same_structure(x, y) for x, y in zip(expected, got))
    if isinstance(expected, dict):
        return (
            isinstance(got, dict)
            and list(expected.keys()) == list(got.keys())
            and all(same_structure(expected[k], got[k]) for k in expected)
        )
    return isinstance(got, str)


def well_formed(v):
    if isinstance(v, str):
        try:
            v.encode("utf-8")
            return True
        except UnicodeEncodeError:
            return False
    if isinstance(v, list):
        return all(well_formed(x) for x in v)
    if isinstance(v, dict):
        return all(well_formed(k) and well_formed(x) for k, x in v.items())
    return True


def plain(v):
    """ruamel's safe loader returns plain dicts and lists already; this
    keeps the comparison independent of that."""
    if isinstance(v, dict):
        return {k: plain(x) for k, x in v.items()}
    if isinstance(v, list):
        return [plain(x) for x in v]
    return v


def ruamel():
    # A fresh instance per document: an instance that has read a `%YAML 1.1`
    # document keeps using YAML 1.1 rules for later ones.
    return YAML(typ="safe", pure=True)


def load_pyyaml(text):
    return yaml.safe_load(text)


def load_ruamel_12(text):
    return plain(ruamel().load(text))


def load_ruamel_11(text):
    return plain(ruamel().load("%YAML 1.1\n---\n" + text))


def load_pyyaml_base(text):
    return yaml.load(text, Loader=yaml.BaseLoader)


def load_ruamel_base(text):
    return plain(YAML(typ="base").load(text))


def main():
    records = json.load(open(sys.argv[1], encoding="utf-8"))
    counts, skipped, failures = {}, 0, []
    for r in records:
        expected = json.loads(r["json"], parse_int=float)
        if not well_formed(expected):
            skipped += 1
            continue
        if r["preset"].startswith("YAML_1_1_SAFE"):
            loaders = [("pyyaml", load_pyyaml), ("ruamel", load_ruamel_12), ("ruamel-1.1", load_ruamel_11)]
            check = same
        else:
            loaders = [("pyyaml-base", load_pyyaml_base), ("ruamel-base", load_ruamel_base)]
            check = same_structure
        for name, load in loaders:
            key = f"{r['preset']}/{name}"
            counts[key] = counts.get(key, 0) + 1
            try:
                got, error = load(r["yaml"]), None
            except Exception as e:  # noqa: BLE001 - any loader error is a failure
                got, error = None, f"{type(e).__name__}: {e}"
            if error is not None or not check(expected, got):
                failures.append({"key": key, "json": r["json"], "yaml": r["yaml"], "error": error, "got": repr(got)[:300]})
    for k, n in counts.items():
        print(f"{k}: {n}")
    print(f"skipped (lone surrogates): {skipped}")
    print(f"failures: {len(failures)}")
    for f in failures[:20]:
        print(json.dumps(f, ensure_ascii=False)[:1500])
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
