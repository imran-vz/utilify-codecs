// Black-box fixture generator for utilify-js-json.
//
// Runs the reference implementation (the JavaScript engine running this
// script: JSON.parse, JSON.stringify, Number.prototype.toString, String())
// over a generated corpus and records what it does.
//
// Usage: node generate.mjs [seed]   (default seed 20261020)
// Writes crates/utilify-js-json/tests/fixtures/{parse,stringify,numbers,number_tokens}.json
//
// Value transport format ("typed tree") used in the fixtures, so values with
// NaN / Infinity / -0 / lone surrogates / duplicate keys survive:
//   ["z"] null · ["b", bool] · ["n", "<16 hex digits: IEEE 754 bits>"] ·
//   ["s", string] · ["a", [items]] · ["o", [[key, value], ...]] (insertion order)
import { writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const seed = Number(process.argv[2] ?? 20261020) >>> 0;
const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "..", "..", "..", "crates", "utilify-js-json", "tests", "fixtures");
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
const int = (n) => Math.floor(rand() * n);
const pick = (a) => a[int(a.length)];
const chance = (p) => rand() < p;

const f64 = new Float64Array(1);
const u32 = new Uint32Array(f64.buffer);
function bitsHex(n) {
  f64[0] = n;
  return u32[1].toString(16).padStart(8, "0") + u32[0].toString(16).padStart(8, "0");
}
function randomBitsDouble() {
  u32[1] = int(2 ** 32);
  u32[0] = int(2 ** 32);
  return f64[0];
}

// ---------- numbers ----------
function randomNumber() {
  switch (int(12)) {
    case 0: return randomBitsDouble();
    case 1: return int(1000) - 500;
    case 2: return (rand() - 0.5) * 10 ** (int(40) - 20);
    case 3: return pick([0, -0, NaN, Infinity, -Infinity, 1e21, 1e-7, 1e-6, 999999999999999900000, 1e21 - 65536, 123e-20, 5e-324, -5e-324, 1.7976931348623157e308, 2 ** 53, 2 ** 53 + 2, -(2 ** 31), 2 ** 32, 0.1, 0.2, 0.30000000000000004, 1 / 3]);
    case 4: return Number((rand() * 10).toFixed(int(18)));
    case 5: return Number(`${int(10)}e${int(700) - 350}`);
    case 6: return int(2 ** 53) * (chance(0.5) ? 1 : -1);
    case 7: return 10 ** (int(60) - 30);
    case 8: return int(1e6) / 10 ** int(12);
    case 9: return Number(`${int(1e9)}.${int(1e9)}e${int(60) - 30}`);
    case 10: return Number.MIN_VALUE * int(1000);
    default: return rand() * 2 ** int(64);
  }
}

// ---------- strings ----------
const interestingUnits = [0x00, 0x01, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x1f, 0x20, 0x22, 0x2f, 0x5c, 0x7f, 0x80, 0xa0, 0xe9, 0x2028, 0x2029, 0xfeff, 0xfffd, 0xffff, 0xd800, 0xdbff, 0xdc00, 0xdfff];
function randomString(maxLen = 12) {
  const n = int(maxLen + 1);
  let s = "";
  for (let i = 0; i < n; i++) {
    switch (int(8)) {
      case 0: s += String.fromCharCode(pick(interestingUnits)); break;
      case 1: s += String.fromCodePoint(0x10000 + int(0x100000)); break; // pair
      case 2: s += String.fromCharCode(int(0x10000)); break; // any unit (maybe lone)
      case 3: s += String.fromCharCode(int(0x20)); break;
      default: s += String.fromCharCode(0x20 + int(0x5f));
    }
  }
  return s;
}
const keyPool = ["a", "b", "c", "0", "1", "2", "10", "01", "-1", "1.5", "4294967294", "4294967295", "4294967296", "9007199254740993", "", "__proto__", "constructor", "toString", "length", " 1", "1 ", "+1", "1e3", "NaN", "Infinity", "-0", "007", "\ud800", "\u{1F600}"];
function randomKey() {
  return chance(0.6) ? pick(keyPool) : chance(0.5) ? String(int(100)) : randomString(4);
}

// typed tree value
function randomValue(depth = 0) {
  const r = int(depth > 4 ? 5 : 8);
  switch (r) {
    case 0: return ["z"];
    case 1: return ["b", chance(0.5)];
    case 2: case 3: return ["n", bitsHex(randomNumber())];
    case 4: return ["s", randomString()];
    case 5: case 6: {
      const n = int(5);
      const items = [];
      for (let i = 0; i < n; i++) items.push(randomValue(depth + 1));
      return ["a", items];
    }
    default: {
      const n = int(6);
      const members = [];
      for (let i = 0; i < n; i++) members.push([randomKey(), randomValue(depth + 1)]);
      return ["o", members];
    }
  }
}
function toJs(t) {
  switch (t[0]) {
    case "z": return null;
    case "b": return t[1];
    case "n": {
      u32[1] = parseInt(t[1].slice(0, 8), 16);
      u32[0] = parseInt(t[1].slice(8), 16);
      return f64[0];
    }
    case "s": return t[1];
    case "a": return t[1].map(toJs);
    case "o": {
      const o = {};
      for (const [k, v] of t[1]) {
        // define, not assign, so "__proto__" becomes an own property like JSON.parse makes it
        Object.defineProperty(o, k, { value: toJs(v), enumerable: true, writable: true, configurable: true });
      }
      return o;
    }
  }
}
function fromJs(v) {
  if (v === null) return ["z"];
  if (typeof v === "boolean") return ["b", v];
  if (typeof v === "number") return ["n", bitsHex(v)];
  if (typeof v === "string") return ["s", v];
  if (Array.isArray(v)) return ["a", v.map(fromJs)];
  return ["o", Object.keys(v).map((k) => [k, fromJs(v[k])])];
}

// ---------- JSON text corpus ----------
const ws = () => (chance(0.7) ? "" : pick([" ", "\t", "\n", "\r", "\r\n", "  ", " \n "]));
function numberText() {
  switch (int(8)) {
    case 0: return String(int(1000));
    case 1: return "-" + String(int(1000));
    case 2: return `${int(100)}.${int(1000)}`;
    case 3: return `${chance(0.5) ? "-" : ""}${int(10)}${chance(0.5) ? "." + int(100) : ""}${pick(["e", "E"])}${pick(["", "+", "-"])}${int(400)}`;
    case 4: return "1" + "0".repeat(int(30)) + (chance(0.5) ? "." + "9".repeat(int(30)) : "");
    case 5: return pick(["0", "-0", "0.0", "-0.0", "1e309", "-1e309", "1e-400", "123456789012345678901234567890", "0.1e1", "1E+2", "9007199254740993", "2.2250738585072011e-308", "4.9e-324", "1.7976931348623158e308"]);
    case 6: return String(randomNumber()).replace("Infinity", "1e999").replace("NaN", "0");
    default: return `0.${"0".repeat(int(10))}${int(1e6)}`;
  }
}
function escapeText(s) {
  // JSON-escape with random escape choices
  let out = "";
  for (const ch of s.split("")) {
    const c = ch.charCodeAt(0);
    if (ch === '"' || ch === "\\") out += "\\" + ch;
    else if (c < 0x20) out += pick([`\\u${c.toString(16).padStart(4, "0")}`, ({ 8: "\\b", 9: "\\t", 10: "\\n", 12: "\\f", 13: "\\r" })[c] ?? `\\u00${c.toString(16).padStart(2, "0").toUpperCase()}`]);
    else if (chance(0.1)) out += "\\u" + c.toString(16).padStart(4, "0")[chance(0.5) ? "toUpperCase" : "toLowerCase"]();
    else if (ch === "/" && chance(0.5)) out += "\\/";
    else out += ch;
  }
  return '"' + out + '"';
}
function textOf(t, depth = 0) {
  switch (t[0]) {
    case "z": return "null";
    case "b": return String(t[1]);
    case "n": return chance(0.5) ? numberText() : String(toJs(t)).replace(/Infinity|NaN/, "1");
    case "s": return escapeText(t[1]);
    case "a": return "[" + ws() + t[1].map((v) => ws() + textOf(v, depth + 1) + ws()).join(",") + ws() + "]";
    case "o": return "{" + ws() + t[1].map(([k, v]) => ws() + escapeText(k) + ws() + ":" + ws() + textOf(v, depth + 1) + ws()).join(",") + ws() + "}";
  }
}
const mutationAlphabet = ['[', ']', '{', '}', '"', ',', ':', '\\', '-', '+', '.', 'e', 'E', '0', '1', '9', ' ', '\t', '\n', '\r', 't', 'r', 'u', 'e', 'f', 'n', 'l', 'a', 'x', '/', "'", '\u0000', '\u001f', '\u00e9', '\u2028', '\ufeff', '\ud800', '\udc00', '\u{1F600}', 'I', 'N', 'u'];
function mutate(s) {
  const n = 1 + int(3);
  for (let k = 0; k < n; k++) {
    const p = int(s.length + 1);
    switch (int(6)) {
      case 0: s = s.slice(0, p) + s.slice(p + 1); break;
      case 1: s = s.slice(0, p) + pick(mutationAlphabet) + s.slice(p); break;
      case 2: s = s.slice(0, p) + pick(mutationAlphabet) + s.slice(p + 1); break;
      case 3: s = s.slice(0, p); break;
      case 4: { const q = int(s.length + 1); s = s.slice(0, p) + s.slice(Math.min(p, q), Math.max(p, q)) + s.slice(p); break; }
      default: s = s.slice(0, p) + pick(["true", "false", "null", "[", "]", "{}", '"\\u', "1e", "-", "0", "01", ',"', '":', "Infinity", "undefined"]) + s.slice(p);
    }
  }
  return s;
}

const handPicked = [
  "", " ", "\t\n\r ", "a", "[", "]", "{", "}", "[1", "[1,", "[1,]", "[,]", "[1 2]", "{\"a\"", "{\"a\":", "{\"a\":1", "{\"a\":1,", "{\"a\":1,}", "{a:1}", "{'a':1}", "{\"a\" 1}", "{\"a\":1 \"b\":2}", "{,}", "{\"a\":1,,}", "[1,,2]",
  "\"abc", "\"a\\x\"", "\"a\\u12\"", "\"a\\u12g4\"", "\"\\", "\"\\u", "\"\\u0", "\"\\u004", "\"\\u0041", "\"\u0001\"", "\"\t\"", "\"\n\"", "\"\u007f\"", "\"\u2028\u2029\"",
  "-", "-a", "--1", "-01", "01", "00", "-00", "1.", "1.a", "1.e5", "1e", "1e+", "1e-", "1E", "1e5.5", "0.0.0", "1e1e1", "0x10", ".5", "+1", "1 2", "[-]", "[01]", "{\"a\":01}", "{\"a\":-}", "{\"a\":1e+}", "[1e]",
  "tru", "trux", "nul", "nulll", "falsy", "True", "NULL", "Infinity", "-Infinity", "NaN", "-NaN", "undefined", "[object Object]", "[object Array]", "Infinity ", " Infinity", "[Infinity]", "[NaN]", "NaN ",
  "\ufeff1", "\ufeff[]", "\u00a0 1", "\u2028 1", "1\u00a0", "[1,\u2028 2]", "\u00e9", "[\u00e9]", "[\u{1F600}]", "[1,\u{1F600}]", "\"\u{1F600}", "\"\u{1F600}\u{1F600}\u0001\"", "\ud800", "\"\ud800\"", "\"\udc00\ud800\"", "[\"\ud800\", 1 2]",
  "[\n1,\n2,\nx]", "[1,\r2,\r\n3,\n4 5]", "[1,\r\r\n\n 3 4]", "\"a\nb\"", "[1,\r\n x",
  "null", "true", "false", "0", "-0", "1e400", "-1e400", "1e-400", "-1e-400", "123456789012345678901234567890", "[]", "{}", "[[]]", "{\"\":\"\"}", "{\"a\":1,\"a\":2}", "{\"b\":1,\"a\":2,\"b\":3}", "{\"1\":1,\"0\":0,\"a\":2,\"-1\":3,\"4294967295\":4,\"4294967294\":5}", "{\"__proto__\":1}", "{\"__proto__\":{\"a\":1}}",
  "\"\\ud800\"", "\"\\\u00ff\"", "\"\\\u0100\"", "\"\\\u4e00\"", "\"\\\u{1F600}\"", "\"\\\ufeff\"", "\"\\\u2028\"", "\"\\\ud800\"", "\"\\\u00e9\"", "\"\\u00\u4e00\"", "t\"", "n-", "f1", "[t-]", "nx", "n\"a\"", "tr\u4e00", "n\u0100", "\"\u2028\" x", "\"\u2028\u2029\\n\" x", "[\"\r\"]", "{\"a\":\"\u0085\" 1}", "\"\\udc00\\ud800\"", "\"\\uD83D\\uDE00\"", "\"\\/\"", "\"\\b\\f\\n\\r\\t\\\"\\\\\"",
  "[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,x,1,2,3,4,5,6,7,8,9,10,11,12,13]", "[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,x]", "x\"abcdefghijklmnopqrstuvwxyz0123456789\"", "\"abcdefghijklmnopqrstuvwxyz0123456789\" x",
];
for (let n = 15; n <= 26; n++) for (const p of [0, 1, 9, 10, 11, n - 11, n - 10, n - 9, n - 2, n - 1]) {
  if (p < 0 || p >= n) continue;
  const a = Array.from({ length: n }, () => " ");
  a[p] = "x";
  handPicked.push(a.join(""));
  const b = ("[" + "1,".repeat(n)).slice(0, n).split("");
  if (p > 0) { b[p] = "x"; handPicked.push(b.join("")); }
}

const parseInputs = new Set(handPicked);
let guard = 0;
while (parseInputs.size < 10000 && guard++ < 200000) {
  const doc = textOf(randomValue());
  const k = int(10);
  if (k < 3) parseInputs.add(ws() + doc + ws());
  else if (k < 9) parseInputs.add(mutate(doc));
  else parseInputs.add(mutate(mutate(doc)));
}
// Long inputs around the snippet window and with many lines.
for (let i = 0; i < 200; i++) {
  const items = Array.from({ length: 5 + int(40) }, () => textOf(randomValue(3)));
  parseInputs.add(mutate("[" + items.join(chance(0.5) ? ",\n" : ",") + "]"));
}

const parseCases = [];
for (const input of parseInputs) {
  try {
    const v = JSON.parse(input);
    parseCases.push({ input, value: fromJs(v) });
  } catch (e) {
    if (!(e instanceof SyntaxError)) throw e;
    parseCases.push({ input, error: e.message });
  }
}

// ---------- stringify ----------
const indents = [
  ["n", bitsHex(0)], ["n", bitsHex(1)], ["n", bitsHex(2)], ["n", bitsHex(4)], ["n", bitsHex(10)], ["n", bitsHex(11)], ["n", bitsHex(-1)], ["n", bitsHex(2.7)], ["n", bitsHex(0.9)], ["n", bitsHex(NaN)], ["n", bitsHex(Infinity)], ["n", bitsHex(-Infinity)],
  ["s", ""], ["s", "\t"], ["s", "--"], ["s", "abcdefghijkl"], ["s", "123456789\u{1F600}"], ["s", "\ud800"], ["s", " \n"],
];
function indentJs(t) { return t[0] === "n" ? toJs(t) : t[1]; }
const stringifyCases = [];
const stringifyValues = [
  ["z"], ["b", true], ["n", bitsHex(-0)], ["n", bitsHex(NaN)], ["n", bitsHex(-Infinity)], ["s", "\ud800\udc00\udc00\ud800"], ["s", "\u0000\u001f\u007f\u2028\b\f\n\r\t\"\\/"], ["a", []], ["o", []], ["a", [["a", []], ["o", []]]],
  ["o", [["b", ["z"]], ["1", ["z"]], ["a", ["z"]], ["0", ["z"]], ["b", ["n", bitsHex(1)]], ["4294967295", ["z"]], ["4294967294", ["z"]], ["01", ["z"]]]],
];
while (stringifyValues.length < 2500) stringifyValues.push(randomValue());
for (const t of stringifyValues) {
  const v = toJs(t);
  const indent = pick(indents);
  stringifyCases.push({
    value: t,
    compact: JSON.stringify(v),
    indent,
    pretty: JSON.stringify(v, null, indentJs(indent)),
    // null when String(v) throws (an own non-function "toString" key)
    to_string: (() => { try { return String(v); } catch { return null; } })(),
  });
}

// ---------- numbers ----------
const numberCases = [];
const numSet = new Set();
for (const n of [0, -0, NaN, Infinity, -Infinity, 1, -1, 0.1, 1e21, 1e-7, 1e-6, 1.5e-7, 1e20, 123456789012345680000, 5e-324, 1.7976931348623157e308, 2 ** 53, 2 ** 64, 0.000001, 1e300, 4.35, 0.5, 100, 1e15, 1e16, 999999999999999, 9999999999999998, 1e15 + 0.5]) numSet.add(bitsHex(n));
while (numSet.size < 6000) numSet.add(bitsHex(randomNumber()));
for (const h of numSet) numberCases.push({ bits: h, string: String(toJs(["n", h])) });

// ---------- number tokens with long zero runs ----------
// Each token is stored as "parts": strings are literal text, a number n
// stands for n "0" characters, so megabyte-long tokens stay small here.
const tokenCases = [];
const expand = (parts) => parts.map((p) => (typeof p === "number" ? "0".repeat(p) : p)).join("");
const digitsOf = (n) => Array.from({ length: n }, () => String(int(10))).join("");
const bigRun = () => pick([0, 1, 7, 400, 4000, 65535, 65536, 70000, 100000, 655359, 655360, 700000, 1000000]);
const handTokens = [
  ["1", 1000000, "e-1000001"], ["0.", 999999, "1e1000000"], ["1", 69999, "e-700000"], ["0.", 655359, "1e655360"],
  ["-1", 655359, "e-655360"], ["1.", 1000300, "5e-1000000"], ["1", 1000000, "e-999700"], ["-1", 1000000, "e-999000"],
  ["-0.", 1000000, "1e-999000"], ["9007199254740993", 3000, "e-3000"], ["9007199254740993.", 2000, "1"],
  ["1.7976931348623157", 700000, "e308"], ["1.7976931348623159", 700000, "e308"], ["2.4703282292062328", 700000, "e-324"],
  ["0.", 700000, "24703282292062327e" + (700000 - 323)], ["0.", 700000, "24703282292062328e" + (700000 - 323)],
];
for (const parts of handTokens) tokenCases.push({ parts });
for (let i = 0; i < 160; i++) {
  const sign = chance(0.3) ? "-" : "";
  const intZeros = bigRun();
  const fracLead = bigRun();
  const fracTrail = chance(0.5) ? bigRun() : 0;
  const head = chance(0.3) ? "0" : String(1 + int(9)) + digitsOf(int(25));
  const frac = chance(0.7) ? digitsOf(1 + int(25)) : "";
  const intLen = head === "0" ? -fracLead : head.length + intZeros;
  const target = pick([int(660) - 340, 308, 309, -307, -308, -323, -324, -325, 0, 1]);
  const exp = target - intLen;
  const parts = [sign, head];
  if (head !== "0") parts.push(intZeros);
  if (frac || fracTrail) parts.push(".", fracLead, frac || "0", fracTrail);
  parts.push(pick(["e", "E"]) + (exp < 0 ? "-" + -exp : pick(["", "+"]) + exp));
  tokenCases.push({ parts });
}
for (const c of tokenCases) c.value = bitsHex(JSON.parse(expand(c.parts)));

const header = (what) => ({
  generator: "tools/reference/js-json/generate.mjs",
  seed,
  reference: `Node.js ${process.version} (V8 ${process.versions.v8}): ${what}`,
});
writeFileSync(join(outDir, "parse.json"), JSON.stringify({ ...header("JSON.parse(input): value as typed tree, or SyntaxError message"), cases: parseCases }, null, 0));
writeFileSync(join(outDir, "stringify.json"), JSON.stringify({ ...header("JSON.stringify(v), JSON.stringify(v, null, indent), String(v)"), cases: stringifyCases }, null, 0));
writeFileSync(join(outDir, "numbers.json"), JSON.stringify({ ...header("Number.prototype.toString()"), cases: numberCases }, null, 0));
writeFileSync(join(outDir, "number_tokens.json"), JSON.stringify({ ...header("JSON.parse(token) for long number tokens; parts: strings literal, numbers = that many \"0\"s"), cases: tokenCases }, null, 0));
console.log(`number tokens: ${tokenCases.length}`);
console.log(`parse: ${parseCases.length} (${parseCases.filter((c) => c.error).length} errors), stringify: ${stringifyCases.length}, numbers: ${numberCases.length}`);
