// Black-box differential fixtures for utilify-avro, from avsc.
//
// Generates random schemas (seeded), lets avsc (`Type.random`, with
// Math.random replaced by the same seeded generator) pick valid values,
// and records avsc's binary encoding and its JSON encoding
// (`Type#toString`, unions wrapped as in the specification's JSON
// encoding). The replay test decodes the binary and compares the result
// with the JSON.
//
// Usage: node generate.mjs [seed] [cases]   (defaults 20261020, 300)
// Writes crates/utilify-avro/tests/fixtures/avsc/differential.json
import { writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const seed = Number(process.argv[2] ?? 20261020) >>> 0;
const cases = Number(process.argv[3] ?? 300);
const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "..", "..", "..", "crates", "utilify-avro", "tests", "fixtures", "avsc");
mkdirSync(outDir, { recursive: true });

// mulberry32
let state = seed;
function rand() {
  state = (state + 0x6d2b79f5) >>> 0;
  let t = state;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
// avsc seeds its value generator from Math.random when it loads, so
// replace Math.random first and import avsc afterwards.
Math.random = rand;
const avro = (await import("avsc")).default;
const int = (n) => Math.floor(rand() * n);
const pick = (a) => a[int(a.length)];

const PRIMITIVES = ["null", "boolean", "int", "long", "float", "double", "bytes", "string"];

function genSchema() {
  let names = 0;
  const defined = []; // named types usable by reference
  const gen = (depth) => {
    const r = rand();
    if (depth >= 3 || r < 0.35) {
      if (defined.length && rand() < 0.15) return pick(defined);
      return pick(PRIMITIVES);
    }
    if (r < 0.45) {
      const name = `E${names++}`;
      defined.push(name);
      const n = 1 + int(4);
      return { type: "enum", name, symbols: Array.from({ length: n }, (_, i) => `S${i}`) };
    }
    if (r < 0.52) {
      const name = `F${names++}`;
      defined.push(name);
      return { type: "fixed", name, size: int(5) };
    }
    if (r < 0.62) return { type: "array", items: gen(depth + 1) };
    if (r < 0.72) return { type: "map", values: gen(depth + 1) };
    if (r < 0.85) {
      // A union of distinct kinds (no nested unions).
      const seen = new Set();
      const branches = [];
      for (let i = 0, n = 1 + int(4); i < n; i++) {
        let b = gen(depth + 1);
        if (Array.isArray(b)) continue;
        const key = typeof b === "string" ? b : b.name ?? b.type;
        if (seen.has(key)) continue;
        seen.add(key);
        branches.push(b);
      }
      return branches.length ? branches : ["null"];
    }
    const name = `R${names++}`;
    const fields = [];
    for (let i = 0, n = int(4); i < n; i++) fields.push({ name: `f${i}`, type: gen(depth + 1) });
    const rec = { type: "record", name, fields };
    defined.push(name); // usable after its definition
    return rec;
  };
  return gen(0);
}


// Evolves a writer schema into a reader schema the specification's
// resolution rules accept: promotions, record fields dropped, added (with
// defaults), reordered and renamed (with aliases), enum symbols added and
// reordered (with a default). Named types are evolved once, at their
// definition; references keep their names.
function evolve(schema) {
  const go = (s, inUnion) => {
    if (typeof s === "string") {
      if (inUnion) return s;
      const promote = {
        int: ["int", "long", "float", "double"],
        long: ["long", "float", "double"],
        float: ["float", "double"],
        // bytes -> string is valid only for UTF-8 data; random bytes are not.
        string: ["string", "bytes"],
      }[s];
      return promote ? pick(promote) : s;
    }
    if (Array.isArray(s)) return s.map((b) => go(b, true));
    switch (s.type) {
      case "array":
        return { type: "array", items: go(s.items, false) };
      case "map":
        return { type: "map", values: go(s.values, false) };
      case "enum": {
        const symbols = [...s.symbols, "EXTRA"];
        if (rand() < 0.5) symbols.reverse();
        return { type: "enum", name: s.name, symbols, default: "EXTRA" };
      }
      case "fixed":
        return s;
      case "record": {
        let fields = [];
        for (const f of s.fields) {
          if (rand() < 0.2) continue; // dropped: the writer's value is skipped
          const t = go(f.type, false);
          if (rand() < 0.2) fields.push({ name: `${f.name}_new`, aliases: [f.name], type: t });
          else fields.push({ name: f.name, type: t });
        }
        if (rand() < 0.5) fields.push({ name: "added_int", type: "int", default: 7 });
        if (rand() < 0.3) fields.push({ name: "added_str", type: ["null", "string"], default: null });
        if (rand() < 0.5) fields.reverse();
        return { type: "record", name: s.name, fields };
      }
      default:
        return s;
    }
  };
  return go(schema, false);
}

const out = [];
const resolutions = [];
while (out.length < cases) {
  const schema = genSchema();
  let type;
  try {
    type = avro.Type.forSchema(schema, { wrapUnions: true });
  } catch {
    continue; // a generated reference before its definition
  }
  const value = type.random();
  const binary = type.toBuffer(value);
  out.push({
    schema: JSON.stringify(schema),
    binary: binary.toString("hex"),
    json: type.toString(value),
  });
  const readerSchema = evolve(schema);
  let reader;
  let resolved;
  try {
    reader = avro.Type.forSchema(readerSchema, { wrapUnions: true });
    resolved = reader.fromBuffer(binary, reader.createResolver(type));
  } catch {
    continue; // avsc rejects the pair; the replay checks only accepted pairs
  }
  resolutions.push({
    writer: JSON.stringify(schema),
    reader: JSON.stringify(readerSchema),
    binary: binary.toString("hex"),
    json: reader.toString(resolved),
  });
}
const file = join(outDir, "differential.json");
writeFileSync(
  file,
  JSON.stringify(
    { generator: "tools/reference/avro/generate.mjs", reference: "avsc 5.7.9", seed, cases: out, resolutions },
    null,
    0,
  ) + "\n",
);
console.log(`wrote ${out.length} cases and ${resolutions.length} resolutions to ${file}`);
