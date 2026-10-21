// Download (or verify) every source listed in sources.mjs into ./cache/.
//   node fetch.mjs            download missing files, verify all against sources.lock.json
//   node fetch.mjs --relock   rewrite sources.lock.json from the cache
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { SOURCES } from "./sources.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const cache = join(here, "cache");
const lockPath = join(here, "sources.lock.json");
const relock = process.argv.includes("--relock");
const lock = existsSync(lockPath) && !relock ? JSON.parse(readFileSync(lockPath, "utf8")) : {};
const sha = (b) => createHash("sha256").update(b).digest("hex");

let failed = false;
for (const s of SOURCES) {
  const path = join(cache, s.file);
  if (!existsSync(path)) {
    const res = await fetch(s.url, { headers: { "User-Agent": "utilify-assess" } });
    if (!res.ok) {
      console.error(`FAIL ${res.status} ${s.url}`);
      failed = true;
      continue;
    }
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, Buffer.from(await res.arrayBuffer()));
    console.error(`got  ${s.file}`);
  }
  const digest = sha(readFileSync(path));
  if (lock[s.file] && lock[s.file].sha256 !== digest) {
    console.error(`MISMATCH ${s.file}: lock ${lock[s.file].sha256} cache ${digest}`);
    failed = true;
  }
  lock[s.file] = { url: s.url, license: s.license, sha256: digest };
}
if (failed) process.exit(1);
const sorted = Object.fromEntries(Object.keys(lock).sort().map((k) => [k, lock[k]]));
writeFileSync(lockPath, JSON.stringify(sorted, null, 1) + "\n");
console.error(`${Object.keys(sorted).length} sources ok`);
