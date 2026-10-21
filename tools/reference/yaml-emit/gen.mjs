// Input corpus for crates/utilify-yaml-emit's round-trip tests: JSON values
// that exercise scalar style decisions (type-like strings, indicators,
// white space, line breaks, long text, Unicode, lone surrogates), keys in
// different contexts, deep wrapping and random documents. Only inputs are
// recorded; the tests write each value as YAML and read it back with an
// independent parser (and `verify.mjs` with js-yaml's loader).
//
//   node --no-warnings tools/reference/yaml-emit/gen.mjs [seed]
//
// Writes crates/utilify-yaml-emit/tests/fixtures/corpus.json
//   { seed, cases: [{ json }] }
//
// `json` is the value as JSON text, parsed on the Rust side with
// `utilify_js_json` in JSON.parse mode (so `1e999` is Infinity). It differs
// from JSON.stringify only in writing negative zero as `-0`.
//
// Deterministic for a given seed (default 1202).
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "../../../crates/utilify-yaml-emit/tests/fixtures");
mkdirSync(outDir, { recursive: true });
const seed = Number(process.argv[2] ?? 1202) >>> 0;

// mulberry32
let s = seed;
function rand() {
  s = (s + 0x6d2b79f5) >>> 0;
  let t = s;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
const int = (n) => Math.floor(rand() * n);
const pick = (a) => a[int(a.length)];
const chance = (p) => rand() < p;
const fromPool = (pool, n) => Array.from({ length: n }, () => pick(pool)).join("");

// ------------------------------------------------------------ JSON text

function toJson(v) {
  if (typeof v === "number") {
    if (Object.is(v, -0)) return "-0";
    if (v === Infinity) return "1e999";
    if (v === -Infinity) return "-1e999";
    return JSON.stringify(v);
  }
  if (Array.isArray(v)) return "[" + v.map(toJson).join(",") + "]";
  if (v !== null && typeof v === "object")
    return "{" + Object.entries(v).map(([k, x]) => JSON.stringify(k) + ":" + toJson(x)).join(",") + "}";
  return JSON.stringify(v);
}

// ------------------------------------------------------------ strings

const EDGE = [
  "", "a", "~", "-", "--", "---", "----", "...", "....", "--- a", "... a", "---a", "...a", " ---", "a ---",
  "?", "? a", "?a", ":", ": a", ":a", "a:", "a: b", "a:b", "a :b", "a::", "::", "a:\tb", "#", "#a", "a#", "a #", "a #b", "a#b",
  "&", "&a", "*", "*a", "!", "!a", "!!str", "|", "|-", ">", ">-", "'", "''", "'a'", "\"", "\"a\"", "%", "%YAML", "@", "@a", "`", "`a",
  "[", "]", "{", "}", ",", "[a", "a]", "{a", "a}", ",a", "a,", "a,b", "a, b", "[a]", "{a: b}", "a[b]", "a{b}",
  "- a", "-a", "- ", "-\t", "? ", "?\t", " ", "  ", "\t", "\n", "\r", "\r\n", " \n", "\n ", "a ", " a", " a ", "a  b", "a\tb", "a \tb",
  "a\nb", "a\n", "a\n\n", "a\n\n\n", "\na", "\n\na", "\na\n", " a\nb", "a\n b", "a\n\n b", "a \nb", "a\n \nb", "a\n ", " \na",
  "\n a", "\n\n a\nb", "a\r\nb", "a\rb", "a\u0085b", "a\u2028b", "a\u2029b",
  "null", "Null", "NULL", "nULL", "nulL", "~a", "true", "True", "TRUE", "tRUE", "false", "False", "FALSE", "fALSE",
  "yes", "Yes", "YES", "yES", "no", "No", "NO", "nO", "on", "On", "ON", "oN", "off", "Off", "OFF", "oFF",
  "y", "Y", "n", "N", "t", "f", "T", "F", "ye", "yess", "noo", "o", "of",
  "0", "00", "000", "01", "07", "08", "09", "0777", "0o17", "0o8", "0O17", "0x1F", "0X1F", "0xg", "0x", "0o", "0b", "0b101", "0b2",
  "+0", "-0", "+1", "-1", "1", "12", "1_000", "_1", "1_", "1__0", "0_7", "0b1_0", "0x_1", "1,000", "1 000",
  "1:20", "1:20:30", "1:60", "1:5", "-1:20", "+1:20", "0:20", "01:20", "1:20.5", "1:20:30.15", "190:20:30.15", "1_0:20", "1:2:3:4:5",
  "1.", ".5", "0.", ".", "..", "1.2.3", "1..2", "._", "._1", "1._", "1_.5", "1.5_", "-.5", "+.5", "+1.", "1.e5", "1.e+5", "1.e-5",
  "1e3", "1e+3", "1e-3", "1E3", "-1e3", "1.5e3", ".5e3", "e3", "1e", "12e", "1e3.5", "1ee3", "1e+", "6.8523015e+5", "685.230_15e+03",
  "685_230.15", "1_e3", "1e_3", "0x1.5", "1.0", "0.0", "-0.0", "+0.0", "00.5", "01.5",
  ".inf", ".Inf", ".INF", ".iNF", "-.inf", "+.inf", "-.Inf", "+.INF", "inf", "-inf", "Infinity", "-Infinity", "INF",
  ".nan", ".NaN", ".NAN", ".nAn", "-.nan", "+.nan", "nan", "NaN",
  "2001-12-14", "2001-12-1", "2001-1-14", "2001-12-14t21:59:43.10-05:00", "2001-12-14T21:59:43.10Z", "2001-12-14 21:59:43.10 -5",
  "2001-12-15 2:59:43.10", "2002-12-14", "2001-12-14T21:59:43", "2001-12-14T21:59", "2001-12-14 21:59:43.10 Z", "2001-12-14t21:59:43.10+05",
  "2001-12-14x", "20011214", "2001-13-45", "999-12-14", "12001-12-14", "2001-12-14T", "2001-12-14 ", "2001-12-14\t21:59:43",
  "=", "==", "<<", "<", "<<<", "a=", "=a",
  "é", "😀", "é #", "a\u3000b", "a\u2003 b", "a \u2003", "\u00a0", "a\u00a0", "\ufeff", "a\ufeff", "\ufffe", "\uffff", "\ufffd",
  "\ud800", "\udfff", "\udc00x", "x\ud800", "\ud83d\ude00", "\ue000", "\u200b", "\u061c", "a\u0000b", "\u0001", "\u007f", "\u0080", "\u009f",
  "\u001b", "\u0007", "\u0008", "\u000b", "\u000c", "\u000e", "\x85", "\u2028", "\u2029",
];
EDGE.push(
  "1e308", "1e309", "-1e309", "1e400", "1.e+400", "1_0.e+400", "9".repeat(308), "9".repeat(309), "-" + "9".repeat(400),
  "0x" + "f".repeat(255), "0x" + "f".repeat(256), "0b" + "1".repeat(1023), "0b" + "1".repeat(1024), "0" + "7".repeat(341),
  "0" + "7".repeat(342), "0o" + "7".repeat(341), "0o" + "7".repeat(342), "9".repeat(309) + ":59", "1.7976931348623157e308",
  "1.7976931348623159e308", "2001-02-29", "2000-02-29", "1900-02-29", "2001-04-31", "2001-12-14 23:59:60",
  "2001-12-14T21:59:43+24", "2001-12-14T21:59:43+23:59", "2001-12-14T21:59:43 Z", "2001-12-14T21:59:43.Z",
  "a\u1680b", "\u1680", "\u2000", "\u200a", "\u202f", "\u205f", "\u3000", " \u3000", "\u3000a", "\u200b",
);
for (let c = 0; c < 0x80; c++) EDGE.push(String.fromCharCode(c), "a" + String.fromCharCode(c), String.fromCharCode(c) + "a", "a" + String.fromCharCode(c) + "b", "a " + String.fromCharCode(c) + " b");

const WORDS = ["null", "Null", "NULL", "true", "True", "TRUE", "false", "False", "FALSE", "yes", "Yes", "YES", "no", "No", "NO",
  "on", "On", "ON", "off", "Off", "OFF", "y", "Y", "n", "N", "~", ".inf", ".nan", ".NaN", ".Inf", ".INF", ".NAN", "<<", "="];
const NUMERIC = "0123456789+-._:eExXoObBaAfFiInNtT ,";
const NUMERIC_CORE = "0123456789+-._:eE";
const STAMP_BASE = ["2001-12-14t21:59:43.10-05:00", "2001-12-14 21:59:43.10 -5", "2001-12-14", "2001-12-15T02:59:43.1Z", "2002-1-2 3:04:05"];
const INDICATORS = "-?:,[]{}#&*!|>'\"%@` ab\t";
const WS = "ab \n";
const UNICODE = ["\u1680", "\u2000", "\u202f", "\u205f", "é", "ß", "😀", "\u0085", "\u00a0", "\u2028", "\u2029", "\ufeff", "\ufffe", "\uffff", "\ud800", "\udc00", "\u0000",
  "\u0001", "\u001f", "\u007f", "\u009f", "\t", "\r", "\n", " ", "a", "z", "\u3000", "\ue000", "\ufffd", "\u{10ffff}", "\u{1f600}", "日本"];
const PRINTABLE = Array.from({ length: 95 }, (_, i) => String.fromCharCode(32 + i));

function mutate(str, n) {
  let a = [...str];
  for (let i = 0; i < n; i++) {
    const at = int(a.length + 1);
    switch (int(4)) {
      case 0: a.splice(at, 1); break;
      case 1: a.splice(at, 0, pick(NUMERIC)); break;
      case 2: if (at < a.length) a[at] = pick(NUMERIC); break;
      case 3: if (at < a.length) a[at] = chance(0.5) ? a[at].toUpperCase() : a[at].toLowerCase(); break;
    }
  }
  return a.join("");
}

function longText() {
  const parts = [];
  const target = 30 + int(400);
  let len = 0;
  const lead = chance(0.15);
  if (lead) parts.push(" ".repeat(1 + int(3)));
  while (len < target) {
    let w;
    switch (int(10)) {
      case 0: w = "x".repeat(1 + int(120)); break;
      case 1: w = pick(["#", ":", "- ", "yes", "'", "\"", "é", "😀", "\t", "a:", "#b"]); break;
      default: w = fromPool("abcdefghijklmnopqrstuvwxyz", 1 + int(10));
    }
    parts.push(w);
    len += w.length;
    const r = int(30);
    let sep;
    if (r < 22) sep = " ";
    else if (r < 24) sep = "  ";
    else if (r < 26) sep = "\n";
    else if (r < 27) sep = "\n\n";
    else if (r < 28) sep = "\n" + " ".repeat(1 + int(3));
    else if (r < 29) sep = " \n";
    else sep = "\n\n\n";
    parts.push(sep);
    len += sep.length;
  }
  let out = parts.join("");
  switch (int(5)) {
    case 0: out = out.replace(/\s+$/, ""); break;
    case 1: out = out.replace(/\s+$/, "") + "\n"; break;
    case 2: out = out.replace(/\s+$/, "") + "\n".repeat(2 + int(3)); break;
  }
  return out;
}

function randomString() {
  switch (int(14)) {
    case 0: return pick(EDGE);
    case 1: return fromPool(NUMERIC, 1 + int(8));
    case 2: return fromPool(NUMERIC_CORE, 1 + int(8));
    case 3: return mutate(pick(STAMP_BASE), 1 + int(3));
    case 4: return mutate(pick(WORDS), int(3));
    case 5: return fromPool(INDICATORS.split(""), 1 + int(6));
    case 6: return fromPool(WS.split(""), 1 + int(10));
    case 7: return longText();
    case 8: return fromPool(UNICODE, 1 + int(6));
    case 9: return fromPool(PRINTABLE, 1 + int(20));
    case 10: return pick(EDGE) + pick(EDGE);
    case 11: return mutate(pick(EDGE), 1 + int(2));
    case 12: return fromPool(["a", " ", "\n", "b", "  ", "x".repeat(40), "\n "], 1 + int(12));
    default: return fromPool("abc xyz".split(""), 1 + int(15));
  }
}

function shortKeyString() {
  return chance(0.6) ? fromPool("abcdefghij".split(""), 1 + int(6)) : randomString().slice(0, 1 + int(40));
}

// ------------------------------------------------------------ numbers

const f64 = new Float64Array(1);
const u32 = new Uint32Array(f64.buffer);
function randomNumber() {
  switch (int(10)) {
    case 0: u32[0] = int(2 ** 32); u32[1] = int(2 ** 32); return Number.isFinite(f64[0]) ? f64[0] : 0;
    case 1: return int(2000) - 1000;
    case 2: return (rand() - 0.5) * 10 ** (int(50) - 25);
    case 3: return pick([0, -0, 1e21, 1e-7, 1e-6, 999999999999999900000, 123e-20, 5e-324, -5e-324, 1.7976931348623157e308,
      2 ** 53, 2 ** 53 + 2, 0.1, 0.30000000000000004, 1 / 3, Infinity, -Infinity, 1e100, -1e21, 100, 1e16]);
    case 4: return Number(`${int(10)}e${int(700) - 350}`);
    case 5: return int(2 ** 53) * (chance(0.5) ? 1 : -1);
    case 6: return 10 ** (int(60) - 30);
    default: return Number((rand() * 1000).toFixed(int(6)));
  }
}

// ------------------------------------------------------------ documents

function randomValue(depth) {
  const r = int(depth <= 0 ? 6 : 10);
  if (r === 0) return null;
  if (r === 1) return chance(0.5);
  if (r === 2) return randomNumber();
  if (r < 6) return randomString();
  if (r < 8) return Array.from({ length: int(6) }, () => randomValue(depth - 1));
  const o = {};
  for (let i = int(6); i > 0; i--) o[shortKeyString()] = randomValue(depth - 1);
  return o;
}

function wrapDeep(v, depth) {
  for (let i = 0; i < depth; i++) v = chance(0.5) ? { [shortKeyString()]: v } : chance(0.5) ? [v] : [1, v];
  return v;
}

function longKey() {
  const n = 1000 + int(40);
  const unit = pick(["k", "é", "😀", "'", "\t", "#", "k k"]);
  let k = unit.repeat(Math.ceil(n / unit.length)).slice(0, n);
  if (chance(0.3)) k = pick(["#", " ", "'", "\t"]) + k;
  return k.replace(/[\ud800-\udbff]$/, "x");
}

function inContext(str) {
  if (chance(0.03)) str = longKey();
  switch (int(7)) {
    case 0: return str;
    case 1: return { k: str };
    case 2: return [str];
    case 3: return { [str]: 1 };
    case 4: return { [str]: [1, { a: str }] };
    case 5: return wrapDeep(str, 1 + int(30));
    default: return wrapDeep({ [str]: str }, 1 + int(12));
  }
}

// ------------------------------------------------------------ run

const cases = [];
const seen = new Set();
const add = (v) => {
  const json = toJson(v);
  if (seen.has(json)) return;
  seen.add(json);
  cases.push({ json });
};
for (const str of EDGE) for (const ctx of [(x) => x, (x) => ({ k: x }), (x) => [x], (x) => ({ [x]: 1 })]) add(ctx(str));
while (cases.length < 9000) add(inContext(randomString()));
while (cases.length < 15000) add(chance(0.7) ? randomValue(1 + int(6)) : inContext(randomString()));

writeFileSync(join(outDir, "corpus.json"), JSON.stringify({ seed, cases }, null, 0) + "\n");
console.log(`corpus ${cases.length}`);
