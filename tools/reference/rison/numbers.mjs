// Generates crates/utilify-rison/tests/fixtures/numbers.json: JavaScript's
// String(x) for doubles, to check the crate's float formatting
// (ECMA-262 Number::toString) black-box against Node.js.
//
//   node --no-warnings tools/reference/rison/numbers.mjs [seed]
//
// Cases: every bit pattern in number-ties.txt (doubles where the shortest
// digits need JavaScript's tie-breaking; found by a one-off 1M-value
// differential) and 5000 seeded random doubles (uniform bit patterns and
// integer-valued ones). Output: { "seed", "reference", "cases": [[hex, text]] }.
// Deterministic for a given seed (default 1).
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const seed = BigInt(Number(process.argv[2] ?? 1) >>> 0);
let s = seed;
function next() {
  s = (s * 6364136223846793005n + 1442695040888963407n) & 0xffffffffffffffffn;
  return s;
}
const view = new DataView(new ArrayBuffer(8));
function fromBits(bits) {
  view.setBigUint64(0, bits);
  return view.getFloat64(0);
}
function toBits(x) {
  view.setFloat64(0, x);
  return view.getBigUint64(0);
}
const hex = (b) => b.toString(16).padStart(16, "0");

const cases = [];
const ties = readFileSync(join(here, "number-ties.txt"), "utf8")
  .split("\n")
  .filter((l) => l && !l.startsWith("#"));
for (const h of ties) {
  cases.push([h, String(fromBits(BigInt("0x" + h)))]);
}
while (cases.length < ties.length + 5000) {
  let bits = next();
  if (cases.length % 2 === 0) {
    bits = toBits(Number(next() >> BigInt(4 + Number(next() % 20n))));
  }
  const x = fromBits(bits);
  if (Number.isFinite(x)) cases.push([hex(bits), String(x)]);
}
const out = {
  seed: Number(seed),
  reference: `Node.js ${process.version} String(x); black-box`,
  cases,
};
const target = join(here, "../../../crates/utilify-rison/tests/fixtures/numbers.json");
writeFileSync(target, JSON.stringify(out) + "\n");
console.log(`wrote ${cases.length} cases to ${target}`);
