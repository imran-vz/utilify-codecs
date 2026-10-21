"""Generate differential fixtures for utilify-cobs from the Python `cobs`
package (https://pypi.org/project/cobs/, MIT licence), used black-box.

Usage (in a virtualenv with `pip install cobs==1.2.2`):

    python -I generate.py [seed] > ../../../crates/utilify-cobs/tests/fixtures/python_cobs.json

The output records, for a deterministic corpus of byte strings, what
`cobs.cobs.encode` and `cobs.cobsr.encode` return. Only valid input is
recorded; the Rust test checks that utilify-cobs encodes to the same bytes
(or explains the difference) and decodes them back.
"""

import json
import random
import sys
from importlib.metadata import version

from cobs import cobs, cobsr


def corpus(rng):
    yield b""
    for b in (0x00, 0x01, 0x02, 0x7F, 0xFE, 0xFF):
        yield bytes([b])
    for n in (253, 254, 255, 256, 507, 508, 509, 762):
        yield bytes(rng.randint(1, 255) for _ in range(n))
        yield bytes(rng.randint(1, 255) for _ in range(n)) + b"\x00"
        yield b"\x00" + bytes(rng.randint(1, 255) for _ in range(n))
        yield bytes([0xFF]) * n
    for _ in range(400):
        n = rng.choice([rng.randint(0, 16), rng.randint(0, 300), rng.randint(240, 1100)])
        zero_share = rng.choice([0.0, 0.01, 0.1, 0.5, 0.9])
        out = bytearray()
        for _ in range(n):
            out.append(0 if rng.random() < zero_share else rng.randint(1, 255))
        yield bytes(out)
    for _ in range(100):
        n = rng.randint(0, 40)
        yield bytes(rng.choice([0x00, 0x01, 0xFE, 0xFF]) for _ in range(n))


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 1999
    rng = random.Random(seed)
    cases = []
    for raw in corpus(rng):
        cases.append(
            {
                "raw": raw.hex(),
                "cobs": cobs.encode(raw).hex(),
                "cobsr": cobsr.encode(raw).hex(),
            }
        )
    json.dump(
        {
            "source": "Python package cobs %s (MIT), black-box" % version("cobs"),
            "seed": seed,
            "cases": cases,
        },
        sys.stdout,
        indent=0,
    )
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
