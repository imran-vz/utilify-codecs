"""Differential fixture for utilify-base92.

Runs the base92 author's Python package (`base92` 2.0.0 from PyPI, MIT,
https://github.com/thenoviceoof/base92) as a black box over a seeded corpus
of byte strings and records its encodings. Only valid input is recorded:
the crate's strict decoder must invert every entry, and its encoder must
reproduce it exactly.

Usage (from any directory outside the venv):
    python3 -m venv /tmp/b92venv && /tmp/b92venv/bin/pip install base92==2.0.0
    /tmp/b92venv/bin/python -I gen.py [seed] > ../../../crates/utilify-base92/tests/fixtures/oracle.json
"""

import json
import random
import sys

import base92

VERSION = "2.0.0"


def corpus(rng):
    yield b""
    for n in range(1, 70):
        for fill in (0x00, 0xFF, 0xA5):
            yield bytes([fill]) * n
    yield b"hello world"
    yield bytes([0x61, 0xF2, 0x05, 0x99, 0x42])
    yield bytes(range(256))
    for _ in range(600):
        n = rng.choice([rng.randrange(1, 40), rng.randrange(1, 300)])
        yield bytes(rng.randrange(256) for _ in range(n))


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 92
    rng = random.Random(seed)
    cases = []
    for data in corpus(rng):
        text = base92.encode(data)
        if base92.decode(text) != data:
            raise SystemExit("oracle does not round-trip %r" % data)
        cases.append({"hex": data.hex(), "base92": text.decode("ascii")})
    json.dump(
        {
            "generator": "tools/reference/utilify-base92/gen.py",
            "oracle": "base92 %s (PyPI, MIT, thenoviceoof)" % VERSION,
            "seed": seed,
            "cases": cases,
        },
        sys.stdout,
        indent=1,
    )
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
