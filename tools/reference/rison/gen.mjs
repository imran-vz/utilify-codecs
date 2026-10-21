// Generates the differential fixtures for crates/utilify-rison: the npm
// `rison` 0.1.1 package (the original JavaScript implementation; run
// black-box, never read) over a corpus of Rison texts and JSON values.
//
//   node --no-warnings tools/reference/rison/gen.mjs [seed]
//
// Writes crates/utilify-rison/tests/fixtures/reference.json:
//   {
//     "seed": n, "reference": "...",
//     "decode": [ { "input": str,
//                   "decode" | "decode_object" | "decode_array": result } ],
//     "encode": [ { "json": str,
//                   "encode" | "encode_object" | "encode_array": result } ]
//   }
//   decode result: { "exact": tagged } | { "error": message }
//     `tagged` is JSON.stringify(v) with every number replaced by the string
//     "#" + String(n) ("#-0" for negative zero) and every string s by "$" + s,
//     so NaN, -0 and Infinity stay distinguishable.
//   encode result: { "output": str } | { "error": message }
//     `json` is JSON text, parsed with JSON.parse before encoding.
//
// The library accepts more than the specification's grammar, so the Rust
// test (tests/reference.rs) only compares where the input is valid Rison:
// texts the spec decoder accepts, and encoder output that is spec Rison.
//
// Deterministic for a given seed (default 1).
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import rison from "rison";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "../../../crates/utilify-rison/tests/fixtures");
const seed = Number(process.argv[2] ?? 1) >>> 0;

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

// The library reports parse errors on console.log as well as throwing.
const quiet = (f) => {
  const log = console.log;
  console.log = () => {};
  try {
    return f();
  } finally {
    console.log = log;
  }
};

function tagged(v) {
  return JSON.stringify(v, function (k, x) {
    if (typeof x === "number") return "#" + (Object.is(x, -0) ? "-0" : String(x));
    if (typeof x === "string") return "$" + x;
    return x;
  });
}

function runDecode(fn, input) {
  try {
    const v = quiet(() => rison[fn](input));
    return { exact: tagged(v) };
  } catch (e) {
    return { error: String(e.message ?? e) };
  }
}

function runEncode(fn, json) {
  try {
    const v = JSON.parse(json);
    const out = quiet(() => rison[fn](v));
    return { output: out };
  } catch (e) {
    return { error: String(e.message ?? e) };
  }
}

// ------------------------------------------------------------ string pools

const SYNTAX = ["(", ")", "!", "'", ":", ",", "!(", "!t", "!f", "!n", "!!", "!'", "-", ".", "e", "E", "0", "1", "9"];
const ASCII_PRINT = [];
for (let c = 0x20; c < 0x7f; c++) ASCII_PRINT.push(String.fromCharCode(c));
const CONTROL = ["\u0000", "\t", "\n", "\r", "\u0006", "\u001f", "\u007f"];
const UNICODE = ["é", "ü", "ß", " ", "ÿ", "Ω", "я", "中", "文", "௫", " ", "﻿", "￿", "😀", "𝄞"];

function randomChar() {
  const r = rand();
  if (r < 0.6) return pick(ASCII_PRINT);
  if (r < 0.7) return pick(CONTROL);
  return pick(UNICODE);
}

function randomString(maxLen) {
  const r = rand();
  if (r < 0.15) return pick(["", "a", "-", "0", "true", "t", "!", "'", "__proto__", "a b", "-h", "0a", ".", "~", "/x/y", "1e5", "-1", "e", "abc", "Abc_.~-/0"]);
  const n = int(maxLen + 1);
  let out = "";
  const idish = rand() < 0.4;
  for (let i = 0; i < n; i++) out += idish ? pick(["a", "b", "Z", "_", ".", "/", "~", "-", "1", "é", "中", ";", "&", "=", "+", "%", "?", "#"]) : randomChar();
  return out;
}

const NUMBERS = [0, -0, 1, -1, 0.5, -0.5, 1.5, 10, 100, 1e15, 1e16, 1e20, 1e21, 1e22, 1.5e300, 1e-6, 1e-7, 1.5e-7, 5e-324, -5e-324,
  1.7976931348623157e308, -1.7976931348623157e308, 2 ** 53, 2 ** 53 + 2, 123456789012345680000, 0.1, 0.2, 0.30000000000000004, 1 / 3, 435, 42, -3, 1e30, 1e-30];

function randomNumber() {
  const r = rand();
  if (r < 0.3) return pick(NUMBERS);
  if (r < 0.55) return int(2000) - 1000;
  if (r < 0.75) return (rand() - 0.5) * 10 ** (int(40) - 20);
  // random bit pattern (finite only)
  const buf = new DataView(new ArrayBuffer(8));
  for (;;) {
    buf.setUint32(0, Math.floor(rand() * 2 ** 32));
    buf.setUint32(4, Math.floor(rand() * 2 ** 32));
    const x = buf.getFloat64(0);
    if (Number.isFinite(x)) return x;
  }
}

function randomValue(depth) {
  const r = rand();
  if (depth <= 0 || r < 0.45) {
    const k = rand();
    if (k < 0.08) return null;
    if (k < 0.16) return rand() < 0.5;
    if (k < 0.5) return randomNumber();
    return randomString(8);
  }
  if (r < 0.72) {
    const n = int(5);
    return Array.from({ length: n }, () => randomValue(depth - 1));
  }
  const o = {};
  const n = int(5);
  for (let i = 0; i < n; i++) {
    const key = rand() < 0.2 ? String(int(20)) : randomString(6);
    if (key === "__proto__") continue; // JSON object literals can't set it; see json text below
    o[key] = randomValue(depth - 1);
  }
  return o;
}

// JSON text: mostly JSON.stringify, sometimes pretty, with
// `\uXXXX` escapes (lone surrogates), "__proto__" keys or out-of-range numbers.
function randomJsonText() {
  const r = rand();
  if (r < 0.04) return pick(['"\\ud800"', '["a\\udc00b"]', '{"\\ud83d":1}', "1e400", "[-1e400, 1e-400]", '{"__proto__":1,"a":2}', '{"a":1,"__proto__":{"b":2}}', '"__proto__"']);
  const v = randomValue(int(5));
  const text = JSON.stringify(v, null, rand() < 0.2 ? 2 : undefined);
  return text;
}

// ------------------------------------------------------------ decode corpus

const decodeInputs = new Set();
const addD = (x) => decodeInputs.add(x);

// Examples from the Rison specification page.
for (const x of [
  "(a:0,b:1)", "(a:0,b:foo,c:'23skidoo')", "!t", "!f", "!n", "''", "0", "1.5", "-3", "1e30", "1e-30", "a", "'0a'", "'abc def'",
  "()", "(a:0)", "(id:!n,type:/common/document)", "!()", "!(!t,!f,!n,'')", "'-h'", "a-z", "'wow!!'", "domain.com",
  "'user@domain.com'", "'US $10'", "'can!'t'", "'Control-F: \u0006'", "'Unicode: ௫'",
  "(any:json,yes:!t)", "ints:435,supportsObjects:!t", "A,B,(supportsObjects:!t)", "q:'*',start:10,count:10", "item1,item2,item3",
]) addD(x);

// Hand-picked edge cases.
for (const x of [
  "", " ", "(a:1) ", " (a:1)", "( a:1)", "(a: 1)", "(a:1)x", "1 2", "1x", "a b", "1e5", "1e+5", "1E5", "01", "00", "-", "-0", ".5", "1.",
  "1e", "1e-", "--1", "-a", "1-2", "1.2.3", "1e5e5", "1ee5", "1.e5", "-.5", "0x10", "'a!b'", "'a", "'a!'", "!", "!x", "!!", "!(", "!(1",
  "!(1,)", "!(,1)", "(a)", "(a:)", "(:1)", "(a:1,)", "(a:1,,b:2)", "('':1)", "(1:2)", "(a:1,a:2)", "(b:1,a:2,'10':3,'2':4)",
  "('__proto__':1)", "(__proto__:(a:1))", "(__proto__:!(1),a:2)", "(a:1,__proto__:2,b:3)", "(!(__proto__):1)", "(a:1)(b:2)",
  "abc;&=+%#?", "a'b", "é", "a!b", "!t!f", "!tx", "!(!t!f)", "(a:1b:2)", "!(1 2)", "'\u0000'", "1234567890123456789012345",
  "1e400", "-1e400", "1e-400", "9007199254740993", "0.1e1", "- 1", "!n1", "(!t:1)", "(!n:1)", "(!f:1)", "((a:1):2)", "(!(1,2):3)",
  "(!(1,!n,!(2,3)):3)", "(1.50:2)", "(-0:1)", "(1e400:1)", "(1e:1)", "(!():1)", "(()):1)", "(é:ü)", "'😀'", "😀", "\ud83d",
  "(a:(b:(c:!(!(1)))))", "!(!n,-1,'')", "(-:1)", "a:1)", ":", "1,", ",1", "(a:1),!()", "a\tb", "a\nb", "\"x\"", "a\"b",
  "(a:1,b:2)", "a:1,b", "a:1,", "!(1,2)", "1,2)", "1,!(2", "'!''", "'!!'", "'''", "'!(1)'", "(a:'x)')", "!('',!(''))",
  "+1", "+", "%20", "~a", "_", "/", ".a.b", "a.", "a-", "a/b/c", "1e5-3", "1e-5-", "-e5", "-.", ".-", "1E", "-1.5e-3",
]) addD(x);

// Number-shaped strings: all short strings over the number alphabet.
{
  const A = ["0", "1", "5", "-", ".", "e", "E"];
  const all = [];
  const rec = (p) => {
    if (p.length >= 1) all.push(p);
    if (p.length < 4) for (const a of A) rec(p + a);
  };
  rec("");
  for (const x of all) addD(x);
  for (let i = 0; i < 300; i++) {
    let x = "";
    const n = 1 + int(10);
    for (let j = 0; j < n; j++) x += pick(A);
    addD(x);
    addD("!(" + x + ")");
  }
}

// Valid Rison from encoding random values, plus O- and A-Rison bodies.
for (let i = 0; i < 1500; i++) {
  const v = randomValue(int(5));
  try {
    const r = quiet(() => rison.encode(v));
    addD(r);
    if (r.startsWith("(") && r.endsWith(")")) addD(r.slice(1, -1));
    if (r.startsWith("!(") && r.endsWith(")")) addD(r.slice(2, -1));
  } catch {}
}

// Mutations of valid inputs.
{
  const base = [...decodeInputs].filter((x) => x.length > 2);
  for (let i = 0; i < 2500; i++) {
    let x = pick(base);
    const m = 1 + int(3);
    for (let j = 0; j < m; j++) {
      const p = int(x.length + 1);
      const k = rand();
      const ins = rand() < 0.7 ? pick(SYNTAX) : randomChar();
      if (k < 0.4) x = x.slice(0, p) + ins + x.slice(p);
      else if (k < 0.7) x = x.slice(0, p) + x.slice(p + 1);
      else x = x.slice(0, p) + ins + x.slice(p + ins.length);
    }
    addD(x);
  }
}

// Random syntax soup.
for (let i = 0; i < 800; i++) {
  let x = "";
  const n = int(12);
  for (let j = 0; j < n; j++) x += rand() < 0.6 ? pick(SYNTAX) : pick(["a", "b", "é", " ", "x1", "_", ".", "/", "~", ";"]);
  addD(x);
}

// Nesting.
for (const d of [1, 2, 10, 100]) {
  addD("!(".repeat(d) + ")".repeat(d));
  addD("(a:".repeat(d) + "1" + ")".repeat(d));
}

const decodeCases = [...decodeInputs].map((input) => ({
  input,
  decode: runDecode("decode", input),
  decode_object: runDecode("decode_object", input),
  decode_array: runDecode("decode_array", input),
}));

// ------------------------------------------------------------ encode corpus

const encodeTexts = new Set();
for (const x of [
  '{"any":"json","yes":true}', '["A","B",{"supportsObjects":true}]', '{"supportsObjects":true,"ints":435}',
  '{"q":"*","start":10,"count":10}', '["item1","item2","item3"]', "{}", "[]", "null", "true", "false", '""', "0", "-0", "1e21",
  "1e-7", "1.5e300", "5e-324", '"a b"', '"-h"', '"0a"', '"wow!"', '"can\'t"', '"domain.com"', '"user@domain.com"', '"US $10"',
  '"Control-F: \\u0006"', '"Unicode: \\u0beb"', '{"b":1,"a":2,"10":3,"2":4}', '{"a":[],"b":{}}', '[[[]]]', '{"":1}',
  '{"a b":1,"":2,"0":3,"-x":4}', '{"b":1,"a":2,"é":3,"😀":4,"\\uffff":5,"10":6,"9":7}', '"a,b,c"', '"a:b:c"', '"a b c"',
  '"a,b:c@d$e/f g"', '"x,y,z?"', '"((a))"', '[1,2,3,4]', '{"a":"x y","b":[1,2,3],"c":"é/?#&=+"}', '"%"', '"%2C"', '"%2C,"',
  '"\\u0000"', '"\\u007f"', '"\\u0080"', '"\\u07ff"', '"\\u0800"', '"😀,😀"', '" "', '"  "', '",,"', '"::"', '"@@"', '"$$"', '"//"',
]) encodeTexts.add(x);
for (let i = 0; i < 3500; i++) encodeTexts.add(randomJsonText());
for (let i = 0; i < 500; i++) encodeTexts.add(JSON.stringify(randomString(12)));
for (let i = 0; i < 300; i++) encodeTexts.add(JSON.stringify(randomNumber()));

const encodeCases = [...encodeTexts].map((json) => ({
  json,
  encode: runEncode("encode", json),
  encode_object: runEncode("encode_object", json),
  encode_array: runEncode("encode_array", json),
}));

mkdirSync(outDir, { recursive: true });
const doc = {
  seed,
  reference:
    "npm rison 0.1.1 (encode, encode_object, encode_array, decode, decode_object, decode_array) on Node.js " +
    process.version +
    "; black-box",
  decode: decodeCases,
  encode: encodeCases,
};
writeFileSync(join(outDir, "reference.json"), JSON.stringify(doc));
process.stdout.write(`decode cases: ${decodeCases.length}, encode cases: ${encodeCases.length}\n`);
