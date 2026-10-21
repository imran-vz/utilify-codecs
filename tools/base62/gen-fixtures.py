"""Differential fixtures for utilify-base62, from Python's arbitrary-precision
integers (an implementation independent of the crate and of num-bigint).

    python3 -I tools/base62/gen-fixtures.py crates/utilify-base62/tests/fixtures

writes three files:

- `python_int.txt`: `<policy> <hex bytes or -> <base62 text or ->`, where
  policy is `preserve` (one zero symbol per leading zero byte), `integer`
  (the plain integer, leading zero bytes not represented; a non-empty input
  whose value is zero is written `0`, as GMP's `mpz_get_str` prints zero) or
  `fixed` (exactly w(n) symbols for n bytes, zero-padded), using the GMP
  alphabet.
- `python_uint.txt`: `<decimal value> <minimal text> <22-symbol text>` for
  integers up to 2**128 - 1.
- `widths.txt`: `<n> <w(n)>` with w(n) = min { w : 62**w >= 256**n }, exact
  integer arithmetic for n <= 3000, 400-digit decimal logarithms for a set
  of large n (including every convergent denominator of log_62(256) below
  2**64 and its neighbours, where n*K comes closest to an integer).

Deterministic (fixed seed).
"""
import random
import sys
from decimal import Decimal, getcontext
from pathlib import Path

ALPHABET = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"


def to_base62(n: int) -> str:
    if n == 0:
        return ""
    digits = []
    while n:
        n, r = divmod(n, 62)
        digits.append(ALPHABET[r])
    return "".join(reversed(digits))


def width(n: int) -> int:
    w = 0
    limit = 256**n
    power = 1
    while power < limit:
        power *= 62
        w += 1
    return w


def encode(data: bytes, policy: str) -> str:
    text = to_base62(int.from_bytes(data, "big"))
    if policy == "preserve":
        zeros = len(data) - len(data.lstrip(b"\0"))
        return "0" * zeros + text
    if policy == "fixed":
        return text.rjust(width(len(data)), "0")
    return text if text or not data else "0"


def main() -> None:
    out = Path(sys.argv[1])
    rng = random.Random(62)
    inputs = [b"", b"\0", b"\0\0\0", b"\x01", b"\xff", b"\0\xff", b"\xff" * 64]
    inputs += [b"\xff" * n for n in range(1, 33)]
    inputs += [bytes([0] * z) + rng.randbytes(n) for z in range(3) for n in range(1, 40)]
    inputs += [rng.randbytes(n) for n in (100, 257, 1000, 4096, 20000)]
    lines = []
    for data in inputs:
        for policy in ("preserve", "integer", "fixed"):
            text = encode(data, policy)
            lines.append(f"{policy} {data.hex() or '-'} {text or '-'}")
    (out / "python_int.txt").write_text("\n".join(lines) + "\n")

    values = [0, 1, 61, 62, 63, 3843, 3844, 2**32 - 1, 2**63, 2**64 - 1, 2**64, 2**127, 2**128 - 1]
    values += [62**k - 1 for k in range(1, 22)] + [62**k for k in range(1, 22)]
    values += [rng.getrandbits(rng.randint(1, 128)) for _ in range(300)]
    lines = [f"{v} {to_base62(v) or '0'} {to_base62(v).rjust(22, '0')}" for v in values]
    (out / "python_uint.txt").write_text("\n".join(lines) + "\n")

    lines = [f"{n} {width(n)}" for n in range(0, 3001)]
    getcontext().prec = 400
    k = Decimal(8) * Decimal(2).ln() / Decimal(62).ln()
    big = [10**6, 2**20, 2**31 - 1, 2**32, 10**12, 2**48 + 7, 10**15, 2**53 + 1, 10**18]
    big += [rng.randrange(2**20, 2**60) for _ in range(200)]
    big += [rng.randrange(2**60, 2**64) for _ in range(100)] + [2**64 - 1]
    # Every convergent denominator of K below 2**64 (the n for which n*K is
    # closest to an integer) and its neighbours.
    x, (p0, q0, p1, q1) = k, (0, 1, 1, 0)
    while True:
        a = int(x)
        p0, p1, q0, q1 = p1, a * p1 + p0, q1, a * q1 + q0
        if q1 >= 2**64:
            break
        big += [q for q in range(max(q1 - 3, 3001), q1 + 4) if q < 2**64]
        x = 1 / (x - a)
    for n in big:
        x = Decimal(n) * k
        assert x != x.to_integral_value()
        lines.append(f"{n} {int(x) + 1}")
    (out / "widths.txt").write_text("\n".join(lines) + "\n")


main()
