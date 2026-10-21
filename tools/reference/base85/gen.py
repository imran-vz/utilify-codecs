#!/usr/bin/env python3
"""Differential fixtures for utilify-base85 from CPython's `base64` module.

CPython's a85encode / b85encode / z85encode are used black-box as an
independent implementation (their source is not consulted). Deterministic:
the corpus comes from a seeded PRNG.

Usage: python3 -I gen.py [seed] > ../../../crates/utilify-base85/tests/fixtures/python-base64.json
"""

import base64
import json
import platform
import random
import sys


def corpus(rng):
    out = [b"", b"\0", b"\0\0\0\0", b"    ", b"\xff\xff\xff\xff", b"Hello World!"]
    for _ in range(150):
        n = rng.randrange(0, 90)
        mode = rng.randrange(4)
        if mode == 0:
            data = bytes(rng.randrange(256) for _ in range(n))
        else:
            groups = []
            for _ in range(n // 4 + 1):
                kind = rng.randrange(4)
                if kind == 0:
                    groups.append(b"\0\0\0\0")
                elif kind == 1 and mode != 3:
                    groups.append(b"    ")
                else:
                    groups.append(bytes(rng.randrange(256) for _ in range(4)))
            data = b"".join(groups)[: n]
        out.append(data)
    return out


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 85
    rng = random.Random(seed)
    cases = []
    for data in corpus(rng):
        enc = {
            "ascii85": base64.a85encode(data).decode(),
            "adobe": base64.a85encode(data, adobe=True).decode(),
            "btoa": base64.a85encode(data, foldspaces=True).decode(),
            "rfc1924": base64.b85encode(data).decode(),
            "z85_padded": base64.z85encode(data).decode(),
        }
        for w in (1, 2, 3, 5, 10, 80):
            enc[f"ascii85_wrap{w}"] = base64.a85encode(data, wrapcol=w).decode()
            enc[f"adobe_wrap{w}"] = base64.a85encode(data, wrapcol=w, adobe=True).decode()
        cases.append({"data": data.hex(), "encoded": enc})
    doc = {
        "source": f"CPython {platform.python_version()} base64 module (PSF License), black-box",
        "seed": seed,
        "cases": cases,
    }
    json.dump(doc, sys.stdout, indent=0, sort_keys=True)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
