// Generates crates/utilify-base45/tests/fixtures/differential.json by running
// the `base45` npm package (black box) over seeded random inputs.
//
// Usage: node gen.mjs <path to node_modules/base45> <output.json> [seed]
// Install the oracle in its own directory first:
//   npm install --ignore-scripts base45@2.0.1
import { createRequire } from "node:module";
import { writeFileSync } from "node:fs";
import path from "node:path";

const [modPath, outPath, seedArg] = process.argv.slice(2);
if (!modPath || !outPath) {
  console.error("usage: node gen.mjs <base45 module dir> <out.json> [seed]");
  process.exit(2);
}
const require = createRequire(import.meta.url);
const base45 = require(path.resolve(modPath));
const pkg = require(path.join(path.resolve(modPath), "package.json"));

let seed = Number(seedArg ?? 45) >>> 0;
function rand() {
  // mulberry32
  seed = (seed + 0x6d2b79f5) >>> 0;
  let t = seed;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}

const inputs = [];
for (let len = 0; len <= 40; len++) inputs.push(len);
for (let i = 0; i < 200; i++) inputs.push(Math.floor(rand() * 300));
inputs.push(1000, 1001, 4096);

const cases = inputs.map((len) => {
  const bytes = Buffer.alloc(len);
  const mode = Math.floor(rand() * 4);
  for (let i = 0; i < len; i++) {
    bytes[i] =
      mode === 0 ? Math.floor(rand() * 256) :
      mode === 1 ? 0xff :
      mode === 2 ? 0 :
      0x20 + Math.floor(rand() * 95);
  }
  const encoded = base45.encode(bytes);
  const decoded = Buffer.from(base45.decode(encoded));
  return {
    hex: bytes.toString("hex"),
    encoded,
    decoded_hex: decoded.toString("hex"),
  };
});

const out = {
  generator: "tools/reference/utilify-base45/gen.mjs",
  oracle: `${pkg.name}@${pkg.version} (npm, ${pkg.license} licence; outputs only)`,
  seed: Number(seedArg ?? 45),
  cases,
};
writeFileSync(outPath, JSON.stringify(out, null, 1) + "\n");
console.log(`wrote ${cases.length} cases to ${outPath}`);
