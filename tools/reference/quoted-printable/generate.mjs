// Interoperability fixture for utilify-quoted-printable (black-box).
//
//   cd tools/reference && node quoted-printable/generate.mjs [seed]
//
// Builds a deterministic corpus of octet strings, encodes each with mimelib
// 0.3.1's encodeQuotedPrintable (charset ISO-8859-1, so string characters
// are octets), and records the encoded text together with mimelib's own
// decoding of it. mimelib's encoder output is valid RFC 2045 §6.7
// Quoted-Printable (uppercase escapes, CRLF line breaks, lines of at most 76
// characters, no trailing white space), so the crate's strict decoder must
// accept every case and produce the same octets. Only this spec-defined
// direction is recorded: mimelib's encoder makes different, equally valid
// choices (which characters to escape, where to break lines), so its output
// is not compared with the crate's encoder.
//
// Writes crates/utilify-quoted-printable/tests/fixtures/mimelib_encoded.json
// with `qp` (encoded text) and `octets` (decoded), both as hex.
import m from "mimelib";
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const outFile = join(here, "../../../crates/utilify-quoted-printable/tests/fixtures/mimelib_encoded.json");
const seed = Number(process.argv[2] ?? 2045) >>> 0;

// mulberry32
let state = seed;
function rand() {
  state = (state + 0x6d2b79f5) >>> 0;
  let t = state;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
const int = (lo, hi) => lo + Math.floor(rand() * (hi - lo + 1));
const pick = (a) => a[Math.floor(rand() * a.length)];
const latin1 = (codes) => String.fromCharCode(...codes);
const rep = (s, n) => s.repeat(n);

const corpus = [];
for (let b = 0; b < 256; b++) {
  const c = latin1([b]);
  corpus.push("a" + c + "a", "a" + c);
}
for (let k = 70; k <= 80; k++) {
  const a = rep("a", k);
  corpus.push(a, a + "\r\n" + rep("b", 80), a + " \r\nb", a + "=bbb", rep("\xc3\xa9", k));
}
const pools = [
  Array.from({ length: 256 }, (_, i) => latin1([i])),
  [..."aaaabbb   \t..,,!!??==__\"\"", "\r\n", "\xe9", "\x80", "\xc3\xa9", "\xe2\x82\xac"],
  [..."AZaz09 \t", "\r\n"],
];
for (let i = 0; i < 800; i++) {
  const pool = pick(pools);
  const n = pick([int(0, 30), int(0, 100), int(50, 200)]);
  const w = rand();
  let s = "";
  for (let k = 0; k < n; k++) s += rand() < w ? pick(pool) : pick([..."abcdefgh"]);
  corpus.push(s);
}

const hex = (s) => Buffer.from(s, "latin1").toString("hex");
const lines = corpus.map((s) => {
  const qp = m.encodeQuotedPrintable(s, false, "ISO-8859-1");
  const octets = m.decodeQuotedPrintable(qp, false, "ISO-8859-1");
  return `{"qp":"${hex(qp)}","octets":"${hex(octets)}"}`;
});
const header = `{"generator":"tools/reference/quoted-printable/generate.mjs","seed":${seed},` +
  `"reference":"mimelib 0.3.1 encodeQuotedPrintable / decodeQuotedPrintable (ISO-8859-1)",` +
  `"format":"qp/octets are hex","cases":[\n`;
writeFileSync(outFile, header + lines.join(",\n") + "\n]}\n");
console.log(`mimelib_encoded.json: ${lines.length} cases`);
