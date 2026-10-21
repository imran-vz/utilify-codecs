// Differential fixtures for utilify-msgpack from @msgpack/msgpack (the
// msgpack organisation's JavaScript implementation, ISC licence), run
// black-box: random values are encoded by the reference, and the bytes are
// stored with a typed description of the value.
//
//   node tools/reference/msgpack/generate.mjs [seed] [count]
//
// Writes crates/utilify-msgpack/tests/fixtures/reference/msgpack-js.json.
import { encode, ExtData } from "@msgpack/msgpack";
import { writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const seed = Number(process.argv[2] ?? 1);
const count = Number(process.argv[3] ?? 600);

// xorshift32, deterministic for a seed.
let state = seed >>> 0 || 1;
function rnd() {
  state ^= state << 13; state >>>= 0;
  state ^= state >>> 17;
  state ^= state << 5; state >>>= 0;
  return state / 4294967296;
}
const int = (n) => Math.floor(rnd() * n);
const pick = (xs) => xs[int(xs.length)];
const hex = (u8) => Buffer.from(u8).toString("hex");

function bytes(n) {
  const b = new Uint8Array(n);
  for (let i = 0; i < n; i++) b[i] = int(256);
  return b;
}

function string() {
  const alphabet = ["a", "z", "0", " ", "é", "ß", "€", "中", "😀", "\u0000", "\n", "\u007f", " "];
  const len = pick([0, 1, 5, 31, 32, 40, 255, 256]);
  let s = "";
  while ([...s].length < len) s += pick(alphabet);
  return s;
}

function f64bits(x) {
  const b = new DataView(new ArrayBuffer(8));
  b.setFloat64(0, x);
  return hex(new Uint8Array(b.buffer));
}

// [jsValue, description]
function leaf() {
  switch (int(11)) {
    case 0: return [null, { t: "nil" }];
    case 1: { const b = rnd() < 0.5; return [b, { t: "bool", v: b }]; }
    case 2: {
      const n = pick([0, 1, 127, 128, 255, 256, 65535, 65536, 2 ** 32 - 1, 2 ** 32, 2 ** 53 - 1,
        -1, -32, -33, -128, -129, -32768, -32769, -(2 ** 31), -(2 ** 31) - 1, -(2 ** 53) + 1,
        int(1000) - 500, int(2 ** 31)]);
      // JS numbers are doubles: the reference writes those beyond 32 bits
      // as float 64, so integers that large are given as BigInt.
      const js = n >= -(2 ** 31) && n < 2 ** 32 ? n : BigInt(n);
      return [js, { t: "int", v: String(n) }];
    }
    case 3: {
      const n = pick([2n ** 63n - 1n, -(2n ** 63n), 2n ** 64n - 1n, 2n ** 60n + 7n, -(2n ** 40n)]);
      return [n, { t: "int", v: String(n) }];
    }
    case 4: {
      const x = pick([0.5, -1.25, 0.1, 1e300, -2.5e-300, Math.PI, 1 / 3, NaN, Infinity, -Infinity,
        rnd() * 1e6 + 0.5, 3.4028234663852886e38, 1.401298464324817e-45]);
      return [x, { t: "float", bits: f64bits(x) }];
    }
    case 5: { const s = string(); return [s, { t: "str", v: s }]; }
    case 6: {
      const b = bytes(pick([0, 1, 2, 255, 256, 300]));
      return [b, { t: "bin", v: hex(b) }];
    }
    case 7: {
      const type = pick([0, 1, 5, 127, -2, -128]);
      const b = bytes(pick([0, 1, 2, 3, 4, 8, 16, 17, 255, 256]));
      return [new ExtData(type, b), { t: "ext", type, v: hex(b) }];
    }
    case 8: case 9: {
      // Dates: millisecond precision, around and beyond 2^32 / 2^34 s.
      const ms = pick([0, 1000, 1514862245678, -1, -86400001, 2 ** 32 * 1000, 2 ** 34 * 1000 + 5,
        8.64e15, -8.64e15, int(2 ** 40)]);
      const d = new Date(ms);
      const s = Math.floor(ms / 1000);
      const ns = (ms - s * 1000) * 1e6;
      return [d, { t: "ts", s: String(s), ns }];
    }
    default: return [0, { t: "int", v: "0" }];
  }
}

function value(depth) {
  if (depth > 2 || rnd() < 0.6) return leaf();
  if (rnd() < 0.5) {
    const n = pick([0, 1, 3, 15, 16, 17]);
    const js = [], d = [];
    for (let i = 0; i < n; i++) { const [a, b] = value(depth + 1); js.push(a); d.push(b); }
    return [js, { t: "array", v: d }];
  }
  const n = pick([0, 1, 2, 15, 16]);
  const js = {}, d = [];
  for (let i = 0; i < n; i++) {
    const k = "k" + i + [...string()].slice(0, 3).join("");
    if (k in js) continue;
    const [a, b] = value(depth + 1);
    js[k] = a;
    d.push([{ t: "str", v: k }, b]);
  }
  return [js, { t: "map", v: d }];
}

const cases = [];
// 32-bit lengths, once each.
// (Arrays and maps of 16 and 17 items, below, use the 16-bit forms.)
for (const js of [bytes(65536), "x".repeat(65536), new ExtData(9, bytes(65536))]) {
  const desc = js instanceof Uint8Array ? { t: "bin", v: hex(js) }
    : typeof js === "string" ? { t: "str", v: js }
    : js instanceof ExtData ? { t: "ext", type: 9, v: hex(js.data) }
    : Array.isArray(js) ? { t: "array", v: js.map((n) => ({ t: "int", v: String(n) })) }
    : { t: "map", v: Object.entries(js).map(([k, n]) => [{ t: "str", v: k }, { t: "int", v: String(n) }]) };
  cases.push({ value: desc, msgpack: hex(encode(js, { useBigInt64: true })) });
}
for (let i = 0; i < count; i++) {
  const [js, desc] = value(0);
  cases.push({ value: desc, msgpack: hex(encode(js, { useBigInt64: true })) });
}

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "../../../crates/utilify-msgpack/tests/fixtures/reference/msgpack-js.json");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, JSON.stringify({
  generator: "tools/reference/msgpack/generate.mjs",
  reference: "@msgpack/msgpack 3.1.3 (ISC), encode(value, { useBigInt64: true })",
  seed, count, cases,
}, null, 0) + "\n");
console.log(`wrote ${cases.length} cases to ${out}`);
