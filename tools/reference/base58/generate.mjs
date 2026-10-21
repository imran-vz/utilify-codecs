// Generates crates/utilify-base58/tests/fixtures/differential.json by running
// bs58, bs58check and base-x as black boxes (public API only) over a seeded,
// deterministic corpus of valid inputs.
//
//   cd tools/reference/base58 && npm ci && node generate.mjs [seed]
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import bs58 from "bs58";
import bs58check from "bs58check";
import basex from "base-x";

const here = dirname(fileURLToPath(import.meta.url));
const pkg = (name) =>
  JSON.parse(readFileSync(join(here, "node_modules", name, "package.json"), "utf8")).version;

const ripple = basex("rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz");
const flickr = basex("123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ");

const seed = Number(process.argv[2] ?? 58) >>> 0 || 1;
let x = seed;
const next = () => {
  x ^= x << 13; x >>>= 0;
  x ^= x >>> 17;
  x ^= x << 5; x >>>= 0;
  return x;
};

const lengths = [];
for (let i = 0; i < 400; i++) lengths.push(next() % 90);
lengths.push(255, 256, 257, 300, 700, 1500);

const cases = lengths.map((len) => {
  const zeros = next() % 4 === 0 ? next() % 5 : 0;
  const bytes = new Uint8Array(zeros + len);
  for (let i = zeros; i < bytes.length; i++) {
    // Bias towards 0x00 and 0xff to exercise carries.
    const r = next();
    bytes[i] = r % 7 === 0 ? 0 : r % 7 === 1 ? 0xff : r >>> 24;
  }
  return {
    hex: Buffer.from(bytes).toString("hex"),
    bitcoin: bs58.encode(bytes),
    ripple: ripple.encode(bytes),
    flickr: flickr.encode(bytes),
    check: bs58check.encode(bytes),
  };
});

const out = {
  source: `bs58 ${pkg("bs58")}, bs58check ${pkg("bs58check")}, base-x ${pkg("base-x")} (npm, MIT), run black-box by tools/reference/base58/generate.mjs`,
  seed,
  cases,
};
const path = join(here, "../../../crates/utilify-base58/tests/fixtures/differential.json");
writeFileSync(path, JSON.stringify(out, null, 1) + "\n");
console.log(`wrote ${cases.length} cases to ${path}`);
