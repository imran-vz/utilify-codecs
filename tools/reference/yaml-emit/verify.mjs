// Interoperability check of utilify-yaml-emit's output with a second
// loader, js-yaml 5.4.1 `load`: every document must load back to the value
// it was written from, under the YAML 1.2 core schema and, for the YAML
// 1.1-safe presets, also under js-yaml's YAML 1.1 schema.
//
//   cargo run -p utilify-yaml-emit --example emit_corpus -- \
//     crates/utilify-yaml-emit/tests/fixtures/corpus.json > /tmp/emitted.json
//   node --no-warnings tools/reference/yaml-emit/verify.mjs /tmp/emitted.json
//
// Values are compared as JSON.parse produces them; `-0` is kept apart from
// `0`, which JSON.stringify would lose.
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { CORE_SCHEMA, YAML11_SCHEMA, load } from "js-yaml";

const records = JSON.parse(readFileSync(process.argv[2], "utf8"));
const counts = {};
const failures = [];
for (const r of records) {
  const expected = JSON.parse(r.json);
  const schemas = r.preset.startsWith("YAML_1_1_SAFE") ? [["core", CORE_SCHEMA], ["yaml11", YAML11_SCHEMA]] : [["core", CORE_SCHEMA]];
  for (const [name, schema] of schemas) {
    const key = `${r.preset}/${name}`;
    counts[key] = (counts[key] ?? 0) + 1;
    let got, error;
    try {
      got = load(r.yaml, { schema });
    } catch (e) {
      error = e.reason ?? String(e);
    }
    if (error !== undefined || !isDeepStrictEqual(got, expected)) failures.push({ key, json: r.json, yaml: r.yaml, error, got });
  }
}
console.log(Object.entries(counts).map(([k, n]) => `${k}: ${n}`).join("\n"));
console.log(`failures: ${failures.length}`);
for (const f of failures.slice(0, 15)) console.log(JSON.stringify(f));
process.exitCode = failures.length ? 1 : 0;
