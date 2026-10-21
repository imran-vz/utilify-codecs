// Reference fixtures for utilify-rfc2047 (black-box cross-check of the
// strict decoder on valid input).
//
//   cd tools/reference && node rfc2047/generate.mjs [seed]
//
// Builds a deterministic corpus of valid unstructured header texts: plain
// ASCII text and RFC 2047 encoded-words (B and Q, random case, at most 75
// characters, separated by SPACE / TAB / CRLF SPACE) in 52 IANA charsets.
// Word octets come from iconv-lite (mimelib's charset library); only
// characters iconv-lite round-trips are used. The expected text is
// mimelib 0.3.1 `parseMimeWords` (which does not unfold, so the replay
// decodes with unfolding off). mimelib keeps the white space between
// adjacent words in different charsets, so the corpus never has those. Writes
// crates/utilify-rfc2047/tests/fixtures/mimelib_decode.json.
import iconv from "iconv-lite";
import m from "mimelib";
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const outFile = join(here, "../../../crates/utilify-rfc2047/tests/fixtures/mimelib_decode.json");
const seed = Number(process.argv[2] ?? 2047) >>> 0;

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

// Charset name as written in the word -> character pool.
const latin = [0x20, 0x7e, 0xa0, 0x24f];
const cyr = [0x400, 0x45f];
const greek = [0x370, 0x3ff];
const hebrew = [0x5d0, 0x5ea];
const arabic = [0x60c, 0x6ff];
const thai = [0xe01, 0xe5b];
const cjk = [0x4e00, 0x9fff];
const kana = [0x3041, 0x30ff];
const hangul = [0xac00, 0xd7a3];
const CHARSETS = {
  "UTF-8": [latin, cyr, cjk, [0x1f600, 0x1f64f]],
  "US-ASCII": [[0x20, 0x7e]],
  "ISO-8859-1": [latin], "ISO-8859-2": [latin], "ISO-8859-3": [latin], "ISO-8859-4": [latin],
  "ISO-8859-5": [latin, cyr], "ISO-8859-6": [latin, arabic], "ISO-8859-7": [latin, greek],
  "ISO-8859-8": [latin, hebrew], "ISO-8859-9": [latin], "ISO-8859-10": [latin], "ISO-8859-11": [latin, thai],
  "ISO-8859-13": [latin], "ISO-8859-14": [latin], "ISO-8859-15": [latin, [0x20ac, 0x20ac]], "ISO-8859-16": [latin],
  "windows-1250": [latin], "windows-1251": [latin, cyr], "windows-1252": [latin, [0x2010, 0x2030]],
  "windows-1253": [latin, greek], "windows-1254": [latin], "windows-1255": [latin, hebrew],
  "windows-1256": [latin, arabic], "windows-1257": [latin], "windows-1258": [latin], "windows-874": [latin, thai],
  "KOI8-R": [latin, cyr], "KOI8-U": [latin, cyr], "IBM866": [latin, cyr], "IBM437": [latin], "IBM850": [latin],
  "IBM852": [latin], "macintosh": [latin], "TIS-620": [latin, thai],
  "Shift_JIS": [latin, kana, cjk], "EUC-JP": [latin, kana, cjk], "GB2312": [latin, cjk], "GBK": [latin, cjk],
  "GB18030": [latin, cjk, hangul], "Big5": [latin, cjk], "EUC-KR": [latin, hangul], "KS_C_5601-1987": [latin, hangul],
  "UTF-16BE": [latin, cjk], "UTF-16LE": [latin, cjk], "UTF-7": [latin, cjk],
  "latin1": [latin], "l2": [latin], "csKOI8R": [latin, cyr], "cp936": [latin, cjk], "MS_Kanji": [latin, kana],
  "csShiftJIS": [latin, kana],
};

function randomChar(pools) {
  const [lo, hi] = pick(pools);
  return String.fromCodePoint(int(lo, hi));
}
// Where iconv-lite's table is a superset of the Windows code page the crate
// uses, keep to the common part: Big5 is HKSCS in iconv-lite (code page 950
// in the crate); Windows' EUC-JP (51932) has no JIS X 0212 (0x8F) plane.
const ALSO = { Big5: "cp950" };
function encodable(cs, ch) {
  if (ch === "\ufeff") return false;
  const bytes = iconv.encode(ch, cs);
  if (cs === "EUC-JP" && bytes[0] === 0x8f) return false;
  if (ALSO[cs] && iconv.decode(iconv.encode(ch, ALSO[cs]), ALSO[cs]) !== ch) return false;
  return iconv.decode(bytes, cs) === ch && (ch === "?" || !bytes.includes(0x3f) || cs.startsWith("UTF"));
}
function randomText(cs) {
  const pools = CHARSETS[cs];
  const n = pick([int(1, 4), int(1, 12), int(5, 30)]);
  let s = "";
  for (let tries = 0; s.length < n && tries < n * 20; tries++) {
    const ch = rand() < 0.4 ? String.fromCharCode(int(0x20, 0x7e)) : randomChar(pools);
    if (encodable(cs, ch)) s += ch;
  }
  return s || "a";
}

const SAFE = /[A-Za-z0-9!*+\-/]/;
function q(bytes) {
  let s = "";
  for (const b of bytes) {
    const c = String.fromCharCode(b);
    if (b === 0x20) s += "_";
    else if (b < 0x80 && SAFE.test(c) && rand() < 0.9) s += c;
    else s += "=" + b.toString(16).toUpperCase().padStart(2, "0");
  }
  return s;
}
const b64 = (bytes) => Buffer.from(bytes).toString("base64");
const cased = (s) => [...s].map((c) => (rand() < 0.3 ? (rand() < 0.5 ? c.toLowerCase() : c.toUpperCase()) : c)).join("");

// Encodes `text` as one or more words of at most 75 characters each,
// splitting between characters; returns the words.
function words(cs, text) {
  const enc = rand() < 0.5 ? "B" : "Q";
  const name = rand() < 0.3 ? cased(cs) : cs;
  const encName = rand() < 0.2 ? enc.toLowerCase() : enc;
  const wrap = (chars) => {
    const bytes = iconv.encode(chars, cs);
    return `=?${name}?${encName}?${enc === "B" ? b64(bytes) : q(bytes)}?=`;
  };
  const out = [];
  let cur = "";
  for (const ch of text) {
    if (cur && wrap(cur + ch).length > 75) {
      out.push(wrap(cur));
      cur = "";
    }
    cur += ch;
  }
  if (cur) out.push(wrap(cur));
  return out.filter((w) => w.length <= 75);
}

const plainWords = ["Re:", "Fwd:", "Hello", "world", "test", "a", "x-1", "100%", "(note)", "<a@b.c>", "foo,", "bar.", "?", "=", "_", "a=b"];
const seps = [" ", " ", " ", "  ", "\t", "\r\n ", "\r\n\t", " \r\n  "];

const cases = [];
const names = Object.keys(CHARSETS);
// Every charset with a few fixed texts first.
for (const cs of names) {
  for (let k = 0; k < 20; k++) {
    cases.push(words(cs, randomText(cs)).join(pick(seps)));
  }
}
for (let i = 0; i < 4000; i++) {
  const parts = [];
  const n = int(1, 6);
  // mimelib only joins adjacent words of the same charset (RFC 2047 §6.2
  // joins any), so words from different calls get plain text between them.
  let lastWasWord = false;
  for (let k = 0; k < n; k++) {
    if (rand() < 0.35 || lastWasWord) {
      parts.push(pick(plainWords));
      lastWasWord = false;
    } else {
      const cs = pick(names);
      parts.push(...words(cs, randomText(cs)));
      lastWasWord = true;
    }
  }
  let s = "";
  parts.forEach((p, k) => {
    if (k) s += pick(seps);
    s += p;
  });
  if (rand() < 0.2) s = pick(seps).trimEnd() + s;
  if (rand() < 0.2) s += " ";
  cases.push(s);
}

const unique = [...new Set(cases)];
const lines = unique.map((input) => JSON.stringify({ in: input, out: m.parseMimeWords(input) }));
const header =
  `{"generator":"tools/reference/rfc2047/generate.mjs","seed":${seed},` +
  `"reference":"mimelib 0.3.1 parseMimeWords (iconv-lite charsets)","format":"in/out are header text (UTF-8)","cases":[\n`;
writeFileSync(outFile, header + lines.join(",\n") + "\n]}\n");
console.log(`mimelib_decode.json: ${lines.length} cases`);
