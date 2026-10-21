"""Differential fixture for utilify-csv: random valid RFC 4180 documents,
parsed by CPython's `csv` module (black box, `strict=True`), stored as
`crates/utilify-csv/tests/fixtures/python-csv.json`.

Usage: python3 -I tools/reference/csv/python_csv.py [seed] [count]

Deterministic for a given seed. Every document is RFC 4180 §2: CRLF
between records (the final one optional), commas, fields quoted when they
hold a comma, quote, CR or LF (and sometimes when they do not), quotes
doubled, no control characters but CR/LF inside quotes, equal field
counts. A lone empty field is quoted (Python reads an empty line as no
fields; RFC 4180's ABNF reads it as one empty field, which is what the
crate does: that difference is by the spec and is not generated).
"""

import csv
import io
import json
import os
import random
import sys

ALPHABET = ["a", "b", "z", " ", "1", ",", '"', "\r\n", "\n", "\r", "é", "😀", "~", "'", ";"]


def field(rng):
    n = rng.randrange(0, 6)
    return "".join(rng.choice(ALPHABET) for _ in range(n))


def encode(f, rng, only):
    needs = any(c in f for c in ',"\r\n') or (only and f == "")
    if needs or rng.random() < 0.2:
        return '"' + f.replace('"', '""') + '"'
    return f


def document(rng):
    cols = rng.randrange(1, 5)
    rows = [[field(rng) for _ in range(cols)] for _ in range(rng.randrange(1, 6))]
    text = "\r\n".join(",".join(encode(f, rng, cols == 1) for f in r) for r in rows)
    if rng.random() < 0.5:
        text += "\r\n"
    return text


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 4180
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 2000
    rng = random.Random(seed)
    cases = []
    for _ in range(count):
        text = document(rng)
        records = list(csv.reader(io.StringIO(text, newline=""), strict=True))
        cases.append({"csv": text, "records": records})
    out = {
        "source": "CPython csv module (Python %s), seed %d" % (sys.version.split()[0], seed),
        "license": "generated data; CPython is used as a black-box oracle only",
        "cases": cases,
    }
    here = os.path.dirname(os.path.abspath(__file__))
    path = os.path.join(here, "..", "..", "..", "crates", "utilify-csv", "tests", "fixtures", "python-csv.json")
    with open(path, "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=0)
        f.write("\n")
    print("wrote %d cases to %s" % (count, os.path.normpath(path)))


if __name__ == "__main__":
    main()
