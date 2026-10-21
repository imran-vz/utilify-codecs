// Reference-fixture generator for utilify-tlv (black-box).
//
//   cd tools/reference && node tlv/gen.mjs [seed]
//
// Reference: `openssl asn1parse -inform DER -i` (OpenSSL's BER parser, run
// as a black box; tested with OpenSSL 3.x/4.x). It decodes a generated
// corpus of valid BER-TLV in the ISO/IEC 7816-4 / EMV profile (definite
// lengths, application / context-specific / private tags of 1 to 3 bytes,
// short, long and non-minimal long lengths, nesting, several top-level
// objects) and its observable output is recorded: offset, depth, header
// length, length, form, class and tag number of every object.
//
// Universal-class tags are avoided because asn1parse interprets their
// contents. Writes crates/utilify-tlv/tests/fixtures/openssl_asn1parse.json.
// Deterministic for a given seed (default 7816).
import { execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "..", "..", "crates", "utilify-tlv", "tests", "fixtures", "openssl_asn1parse.json");
const seed = Number(process.argv[2] ?? 7816) >>> 0;

// xorshift32: deterministic PRNG.
let state = seed || 1;
function rnd() {
  state ^= state << 13; state >>>= 0;
  state ^= state >>> 17;
  state ^= state << 5; state >>>= 0;
  return state / 4294967296;
}
const int = (n) => Math.floor(rnd() * n);

function tagBytes(constructed) {
  const cls = 1 + int(3); // application, context-specific, private
  const first = (cls << 6) | (constructed ? 0x20 : 0);
  switch (int(4)) {
    case 0: return [first | int(31)]; // one byte, number 0..30
    case 1: return [first | 0x1f, 1 + int(30)]; // EMV-style 2-byte form of a small number
    case 2: return [first | 0x1f, 31 + int(97)]; // 2 bytes, number 31..127
    default: return [first | 0x1f, 0x81 + int(0x7f), int(0x80)]; // 3 bytes
  }
}

function lengthBytes(n) {
  const minimal = () => {
    if (n < 0x80) return [n];
    const b = [];
    for (let v = n; v > 0; v = Math.floor(v / 256)) b.unshift(v & 0xff);
    return [0x80 | b.length, ...b];
  };
  const m = minimal();
  if (int(4) === 0 && m.length < 4) {
    // Non-minimal long form (BER allows it, X.690 §8.1.3.5 NOTE 2).
    const pad = 1 + int(4 - m.length);
    const body = m.length === 1 ? [n] : m.slice(1);
    const bytes = [...Array(pad).fill(0).slice(0, Math.max(0, pad - 1)), ...body];
    return [0x80 | bytes.length, ...bytes];
  }
  return m;
}

function object(depth) {
  const constructed = depth < 4 && int(3) === 0;
  const tag = tagBytes(constructed);
  let value = [];
  if (constructed) {
    const k = int(4);
    for (let i = 0; i < k; i++) value.push(...object(depth + 1));
  } else {
    const n = int(8) === 0 ? 120 + int(400) : int(12);
    for (let i = 0; i < n; i++) value.push(int(256));
  }
  return [...tag, ...lengthBytes(value.length), ...value];
}

const re = /^\s*(\d+):d=(\d+)\s+hl=(\d+)\s+l=\s*(\d+)\s+(cons|prim):\s+(appl|cont|priv)\s*\[\s*(\d+)\s*\]/;
const classes = { appl: 1, cont: 2, priv: 3 };
const dir = mkdtempSync(join(tmpdir(), "tlv-ref-"));
const version = execFileSync("openssl", ["version"]).toString().trim();
const cases = [];
try {
  for (let c = 0; c < 300; c++) {
    const bytes = [];
    const k = 1 + int(3);
    for (let i = 0; i < k; i++) bytes.push(...object(0));
    const file = join(dir, "in.der");
    writeFileSync(file, Buffer.from(bytes));
    const text = execFileSync("openssl", ["asn1parse", "-inform", "DER", "-in", file, "-i"]).toString();
    const objects = [];
    for (const line of text.split("\n")) {
      if (!line.trim()) continue;
      const m = re.exec(line);
      if (!m) throw new Error(`unexpected asn1parse line: ${line}`);
      objects.push([+m[1], +m[2], +m[3], +m[4], m[5] === "cons", classes[m[6]], +m[7]]);
    }
    cases.push({ input: Buffer.from(bytes).toString("hex"), objects });
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
const fixture = {
  generator: "tools/reference/tlv/gen.mjs",
  reference: `${version}, asn1parse -inform DER -i (black box)`,
  seed,
  fields: ["offset", "depth", "header_len", "length", "constructed", "class", "number"],
  cases,
};
writeFileSync(out, JSON.stringify(fixture, null, 0) + "\n");
console.log(`wrote ${cases.length} cases to ${out}`);
