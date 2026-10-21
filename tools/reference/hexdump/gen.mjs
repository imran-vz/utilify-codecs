// Reference-fixture generator for utilify-hexdump (black-box).
//
//   cd tools/reference && node hexdump/gen.mjs [seed]
//
// References, run as black boxes over a generated corpus: the system tools
// on macOS, /usr/bin/hexdump, /usr/bin/xxd and /usr/bin/od (run with
// LC_ALL=C; their output was checked to be locale-independent).
// Writes crates/utilify-hexdump/tests/fixtures/*.json. Deterministic for a
// given seed (default 1625). Only observable output is recorded; no source
// code of the references is consulted.
import { execFileSync, spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "..", "..", "..", "crates", "utilify-hexdump", "tests", "fixtures");
const seed = Number(process.argv[2] ?? 1625) >>> 0;

// xorshift32: deterministic PRNG.
let state = seed || 1;
function rnd() {
  state ^= state << 13; state >>>= 0;
  state ^= state >>> 17;
  state ^= state << 5; state >>>= 0;
  return state / 4294967296;
}
const int = (n) => Math.floor(rnd() * n);
const pick = (a) => a[int(a.length)];

const toHex = (b) => Buffer.from(b).toString("hex");

// ---------------------------------------------------------------- corpus
function randomBytes(n, flavour) {
  const out = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    switch (flavour) {
      case "ascii": out[i] = 0x20 + int(0x5f); break;
      case "text": out[i] = pick([0x0a, 0x20, 0x41 + int(26), 0x61 + int(26), 0x30 + int(10)]); break;
      case "high": out[i] = 0x80 + int(0x80); break;
      case "sparse": out[i] = rnd() < 0.8 ? 0 : int(256); break;
      case "small": out[i] = pick([0, 1, 0xff, 0x7f, 0x80, 0x20]); break;
      default: out[i] = int(256);
    }
  }
  return out;
}

// Inputs made of whole 16-byte lines that repeat, to exercise squeezing.
function lineRuns(width) {
  const lines = [];
  const count = 1 + int(9);
  const zero = new Uint8Array(width);
  const pool = [zero, randomBytes(width, "small"), randomBytes(width)];
  for (let i = 0; i < count; i++) {
    const l = pick(pool);
    const rep = 1 + int(5);
    for (let r = 0; r < rep; r++) lines.push(l);
  }
  let total = lines.reduce((a, l) => a + l.length, 0);
  const tail = pick([0, 0, 1, 3, width - 1]);
  const out = new Uint8Array(total + tail);
  let o = 0;
  for (const l of lines) { out.set(l, o); o += l.length; }
  out.set(pick([zero, randomBytes(width)]).subarray(0, tail), o);
  return out;
}

function byteCorpus(n) {
  const out = [];
  const all = new Uint8Array(256).map((_, i) => i);
  out.push(new Uint8Array(0), all, all.slice().reverse());
  for (const len of [1, 2, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 47, 48, 63, 64, 65, 255, 257]) {
    out.push(randomBytes(len));
    out.push(new Uint8Array(len));
  }
  out.push(new TextEncoder().encode("FreeBSD: The power to serve\n"));
  out.push(new TextEncoder().encode("Hello, world!\n"));
  while (out.length < n) {
    const r = rnd();
    if (r < 0.25) out.push(lineRuns(pick([16, 16, 16, 8, 12, 20])));
    else out.push(randomBytes(int(pick([20, 40, 80, 200, 600])), pick(["any", "ascii", "text", "high", "sparse", "small"])));
  }
  return out;
}

// ---------------------------------------------------------------- runners
function system(tool, args, input) {
  const r = spawnSync(tool, args, { input: Buffer.from(input), env: { ...process.env, LC_ALL: "C" }, maxBuffer: 1 << 26 });
  if (r.status !== 0) throw new Error(`${tool} ${args.join(" ")} failed: ${r.stderr}`);
  // All three tools print ASCII only (non-printing bytes become ".").
  const s = r.stdout.toString("latin1");
  if (/[^\x00-\x7f]/.test(s)) throw new Error(`${tool} printed non-ASCII`);
  return s;
}

function write(name, source, cases) {
  const doc = { source, seed, cases };
  writeFileSync(join(outDir, name), JSON.stringify(doc, null, 0).replace(/},{/g, "},\n{") + "\n");
  console.log(`${name}: ${cases.length} cases`);
}

function toolVersion(tool) {
  return `${tool} on macOS ${execFileSync("sw_vers", ["-productVersion"]).toString().trim()} (` +
    execFileSync("shasum", ["-a", "256", tool]).toString().split(" ")[0].slice(0, 16) + ")";
}

// ---------------------------------------------------------------- system tools
const corpus = byteCorpus(700);

{
  const cases = [];
  for (const b of corpus) {
    for (const args of [["-C"], ["-C", "-v"]]) {
      cases.push({ args, input: toHex(b), output: system("/usr/bin/hexdump", args, b) });
    }
  }
  write("system_hexdump.json", toolVersion("/usr/bin/hexdump") + "; hexdump -C [-v]", cases);
}

{
  const cases = [];
  const variants = [[], ["-u"], ["-a"], ["-d"], ["-u", "-a"]];
  for (const b of corpus) {
    const args = [...pick(variants)];
    if (rnd() < 0.5) args.push("-c", String(pick([1, 2, 3, 4, 5, 7, 8, 12, 16, 20, 24, 31, 32, 64, 1 + int(40)])));
    if (rnd() < 0.5) args.push("-g", String(pick([0, 1, 2, 3, 4, 5, 8, 16, 1 + int(10)])));
    cases.push({ args, input: toHex(b), output: system("/usr/bin/xxd", args, b) });
    if (rnd() < 0.3) cases.push({ args: [], input: toHex(b), output: system("/usr/bin/xxd", [], b) });
  }
  const xxdVer = spawnSync("/usr/bin/xxd", ["-v"]).stderr.toString().trim();
  write("system_xxd.json", `${toolVersion("/usr/bin/xxd")}, ${xxdVer}`, cases);
}

{
  const cases = [];
  for (const b of corpus) {
    const radix = pick(["x", "x", "x", "o", "d", "n"]);
    const args = ["-A", radix, "-t", "x1"];
    if (rnd() < 0.3) args.push("-v");
    cases.push({ args, input: toHex(b), output: system("/usr/bin/od", args, b) });
  }
  write("system_od.json", `${toolVersion("/usr/bin/od")} (BSD od)`, cases);
}
