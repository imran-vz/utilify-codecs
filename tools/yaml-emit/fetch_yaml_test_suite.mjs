// Fetches the YAML test suite (https://github.com/yaml/yaml-test-suite, MIT
// licence, Copyright (c) 2016-2020 Ingy döt Net) data release and records
// the JSON form (`in.json`) of every test that has one, for
// crates/utilify-yaml-emit/tests/yaml_test_suite.rs: the emitter writes each
// value as YAML and the test checks that a YAML parser reads it back.
//
//   node tools/yaml-emit/fetch_yaml_test_suite.mjs
//
// Writes crates/utilify-yaml-emit/tests/fixtures/yaml_test_suite.json and
// yaml_test_suite.LICENSE. Needs `curl` and `tar`. The archive is extracted
// into a fresh temporary directory and only read as data.
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const TAG = "data-2022-01-17";
const URL = `https://github.com/yaml/yaml-test-suite/archive/refs/tags/${TAG}.tar.gz`;
const LICENSE_URL = "https://raw.githubusercontent.com/yaml/yaml-test-suite/main/License";
const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "../../crates/utilify-yaml-emit/tests/fixtures");

// Splits concatenated JSON texts (multi-document tests) into values.
function splitJson(text) {
  const docs = [];
  let depth = 0, inStr = false, esc = false, start = -1;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (start < 0) {
      if (/\s/.test(c)) continue;
      start = i;
    }
    if (inStr) {
      if (esc) esc = false;
      else if (c === "\\") esc = true;
      else if (c === '"') inStr = false;
    } else if (c === '"') inStr = true;
    else if (c === "[" || c === "{") depth++;
    else if (c === "]" || c === "}") depth--;
    const next = text[i + 1];
    // A top-level value ends at a closing bracket or quote, or before space.
    if (depth === 0 && !inStr && (next === undefined || /\s/.test(next) || "]}\"".includes(c))) {
      docs.push(JSON.parse(text.slice(start, i + 1)));
      start = -1;
    }
  }
  return docs;
}

const tmp = mkdtempSync(join(tmpdir(), "yts-"));
try {
  const archive = join(tmp, "data.tar.gz");
  execFileSync("curl", ["-sSfL", "-o", archive, URL]);
  const license = execFileSync("curl", ["-sSfL", LICENSE_URL], { encoding: "utf8" });
  execFileSync("tar", ["xzf", archive, "-C", tmp]);
  const root = join(tmp, `yaml-test-suite-${TAG}`);
  const cases = [];
  const visit = (dir, id) => {
    const json = join(dir, "in.json");
    if (existsSync(json)) {
      const name = existsSync(join(dir, "===")) ? readFileSync(join(dir, "==="), "utf8").trim() : "";
      splitJson(readFileSync(json, "utf8")).forEach((v, doc) => cases.push({ id, doc, name, json: JSON.stringify(v) }));
    }
    for (const e of readdirSync(dir, { withFileTypes: true }))
      if (e.isDirectory()) visit(join(dir, e.name), `${id}/${e.name}`);
  };
  for (const e of readdirSync(root, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1)))
    if (e.isDirectory()) visit(join(root, e.name), e.name);
  writeFileSync(
    join(outDir, "yaml_test_suite.json"),
    JSON.stringify({ source: URL, license: "MIT (see yaml_test_suite.LICENSE)", cases }, null, 0) + "\n",
  );
  writeFileSync(join(outDir, "yaml_test_suite.LICENSE"), license);
  console.log(`${cases.length} JSON documents`);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
