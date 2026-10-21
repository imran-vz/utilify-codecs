// Fetches the third-party data used by utilify-html-entities and stores it
// under crates/utilify-html-entities/tests/fixtures/:
//
//   whatwg/entities.json     WHATWG HTML Standard, section 13.5 "Named character
//                            references" (https://html.spec.whatwg.org/entities.json).
//                            Licensed CC BY 4.0, (c) WHATWG (Apple, Google, Mozilla, Microsoft).
//   whatwg/source.json       URL, Last-Modified, ETag and SHA-256 of the copy above.
//   w3c/*.ent                The HTML 4.01 entity sets (W3C, with the ISO 8879 notice
//                            they carry). Only their names are used: as the preferred
//                            names when encoding.
//   html5lib/*.test          html5lib-tests tokenizer cases for character references,
//                            pinned to a commit. MIT licence (html5lib/LICENSE).
//
// Usage: node tools/html-entities/fetch.mjs
// Afterwards run tools/html-entities/generate.mjs.
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const fixtures = join(here, "../../crates/utilify-html-entities/tests/fixtures");
const ENTITIES_URL = "https://html.spec.whatwg.org/entities.json";
const HTML5LIB_COMMIT = "c777c408b61078ea2eb4acefc2535f54dbc8b28a";
const HTML4_FILES = ["HTMLlat1.ent", "HTMLsymbol.ent", "HTMLspecial.ent"];
const HTML5LIB_FILES = ["namedEntities.test", "numericEntities.test", "entities.test"];

async function get(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
  return { body: Buffer.from(await res.arrayBuffer()), headers: res.headers };
}

mkdirSync(join(fixtures, "whatwg"), { recursive: true });
mkdirSync(join(fixtures, "html5lib"), { recursive: true });
mkdirSync(join(fixtures, "w3c"), { recursive: true });

for (const f of HTML4_FILES) {
  const { body } = await get(`https://www.w3.org/TR/html4/${f}`);
  writeFileSync(join(fixtures, "w3c", f), body);
}

const ent = await get(ENTITIES_URL);
JSON.parse(ent.body.toString("utf8")); // must be valid JSON
writeFileSync(join(fixtures, "whatwg/entities.json"), ent.body);
const source = {
  url: ENTITIES_URL,
  lastModified: ent.headers.get("last-modified"),
  etag: ent.headers.get("etag"),
  sha256: createHash("sha256").update(ent.body).digest("hex"),
  license: "CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/), Copyright WHATWG (Apple, Google, Mozilla, Microsoft)",
};
writeFileSync(join(fixtures, "whatwg/source.json"), JSON.stringify(source, null, 2) + "\n");

const base = `https://raw.githubusercontent.com/html5lib/html5lib-tests/${HTML5LIB_COMMIT}`;
for (const f of HTML5LIB_FILES) {
  const { body } = await get(`${base}/tokenizer/${f}`);
  writeFileSync(join(fixtures, "html5lib", f), body);
}
const lic = await get(`${base}/LICENSE`);
writeFileSync(join(fixtures, "html5lib/LICENSE"), lic.body);
writeFileSync(
  join(fixtures, "html5lib/SOURCE"),
  `html5lib-tests, https://github.com/html5lib/html5lib-tests\ncommit ${HTML5LIB_COMMIT}\nfiles: ${HTML5LIB_FILES.map((f) => "tokenizer/" + f).join(", ")}\nlicense: MIT (see LICENSE in this directory)\n`,
);
console.log("fetched", source);
