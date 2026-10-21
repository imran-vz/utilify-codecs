// Generates crates/utilify-rfc2047/src/charsets_generated.rs: the MIME
// charset names of the IANA "Character Sets" registry, mapped to the code
// page numbers of utilify-codecs' utilify-codepages crate.
//
//   node tools/rfc2047/generate-charsets.mjs          (uses the cached copy)
//   node tools/rfc2047/generate-charsets.mjs --fetch  (refreshes the cache)
//
// Source: https://www.iana.org/assignments/character-sets/character-sets-1.csv
// cached in tools/rfc2047/cache/. The registry is dedicated to the public
// domain by IANA and the IETF Trust (CC0 1.0; joint statement of
// 2021-11-10, https://www.iana.org/help/licensing-terms).
//
// The registry gives names and aliases only; which code page implements each
// registered charset is authored below (MAPPING), keyed by MIBenum.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const URL = "https://www.iana.org/assignments/character-sets/character-sets-1.csv";
const cacheFile = join(here, "cache/character-sets-1.csv");
const outFile = join(here, "../../crates/utilify-rfc2047/src/charsets_generated.rs");

if (process.argv.includes("--fetch")) {
  const res = await fetch(URL);
  if (!res.ok) throw new Error(`${URL}: ${res.status}`);
  writeFileSync(cacheFile, Buffer.from(await res.arrayBuffer()));
}
const raw = readFileSync(cacheFile);
const sha256 = createHash("sha256").update(raw).digest("hex");

// MIBenum -> [code page, kind]. kind: "" plain, "bom16"/"bom32" = RFC 2781
// byte order mark detection (big-endian without one), "ucs2" = UCS-2 (no
// surrogates, nothing above U+FFFF).
// Kinds "gb2312", "euckr", "big5", "sjis", "eucjp", "iso2022jp": strict
// decoding and encoding use the registered charset exactly (repertoire and,
// for the JIS charsets, the JIS X 0208/0212 mappings of tools/rfc2047/
// generate-jis.mjs); lenient decoding uses the listed Windows code page, as
// real-world (WHATWG) decoders do. See crates/utilify-rfc2047/src/narrow.rs.
const MAPPING = {
  3: [20127], // US-ASCII
  4: [28591], 5: [28592], 6: [28593], 7: [28594], 8: [28595], 9: [28596], 10: [28597], 11: [28598], 12: [28599],
  13: [28600], // ISO-8859-10
  109: [28603], 110: [28604], 111: [28605], 112: [28606], // ISO-8859-13..16
  2259: [28601], // TIS-620 (alias ISO-8859-11)
  81: [28596], 82: [28596], // ISO-8859-6-E / -I (same octets as ISO-8859-6)
  84: [28598], // ISO-8859-8-E (visual)
  85: [38598], // ISO-8859-8-I (logical)
  17: [932, "sjis"], // Shift_JIS (JIS X 0201 + JIS X 0208 within Windows-31J)
  2024: [932], // Windows-31J
  18: [51932, "eucjp"], // EUC-JP (JIS X 0208/0201/0212 within Windows' 51932)
  2108: [51932], // CP51932
  39: [50220, "iso2022jp"], // ISO-2022-JP (RFC 1468)
  2260: [50220], // CP50220
  36: [949, "euckr"], // KS_C_5601-1987 (KS X 1001 in the EUC-KR form; Microsoft uses the label for 949)
  38: [949, "euckr"], // EUC-KR (KS X 1001 within UHC)
  37: [50225], // ISO-2022-KR
  2025: [936, "gb2312"], // GB2312 (EUC-CN within GBK)
  113: [936], // GBK
  114: [54936], // GB18030
  2085: [52936], // HZ-GB-2312
  // ISO-2022-CN (104) and ISO-2022-CN-EXT (105) are not supported:
  // code page 50227 has GB 2312 only, not the CNS 11643 planes 1 and 2
  // that RFC 1922 §1.2 requires.
  2026: [950, "big5"], // Big5 (Big5-1984 within code page 950)
  106: [65001], // UTF-8
  1012: [65000], // UTF-7
  103: [65000], // UNICODE-1-1-UTF-7 (RFC 1642)
  1013: [1201], 1014: [1200], 1015: [1201, "bom16"], // UTF-16BE, UTF-16LE, UTF-16
  1018: [12001], 1019: [12000], 1017: [12001, "bom32"], // UTF-32BE, UTF-32LE, UTF-32
  1000: [1201, "ucs2"], // ISO-10646-UCS-2 (big-endian, BMP only)
  1001: [12001], // ISO-10646-UCS-4 (big-endian)
  2084: [20866], // KOI8-R
  2088: [21866], // KOI8-U
  2027: [10000], // macintosh
  2109: [874], // windows-874
  2250: [1250], 2251: [1251], 2252: [1252], 2253: [1253], 2254: [1254], 2255: [1255], 2256: [1256], 2257: [1257], 2258: [1258],
  2001: [1252], // ISO-8859-1-Windows-3.1-Latin-1
  2002: [1250], // ISO-8859-2-Windows-Latin-2
  2003: [1254], // ISO-8859-9-Windows-Latin-5
  2028: [37], 2030: [20273], 2033: [20277], 2034: [20278], 2035: [20280], 2037: [20284], 2038: [20285],
  2039: [20290], 2040: [20297], 2041: [20420], 2042: [20423], 2043: [20424], 2044: [500], 2055: [870],
  2056: [20871], 2057: [20880], 2061: [20905], 2063: [1026], 2016: [20838], 2102: [1047], 2090: [20924],
  2091: [1140], 2092: [1141], 2093: [1142], 2094: [1143], 2095: [1144], 2096: [1145], 2097: [1146],
  2098: [1147], 2099: [1148], 2100: [1149], // EBCDIC
  2011: [437], 2009: [850], 2010: [852], 2046: [855], 2047: [857], 2048: [860], 2049: [861], 2013: [862],
  2050: [863], 2051: [864], 2052: [865], 2086: [866], 2054: [869], 2087: [775], 2089: [858], // IBM PC
  76: [20261], // T.61-8bit
  30: [20105], // ISO_646.irv:1983 (IA5 IRV)
  24: [20106], // DIN_66003 (IA5 German)
  35: [20107], // SEN_850200_B (IA5 Swedish)
  25: [20108], // NS_4551-1 (IA5 Norwegian)
};

// --- parse the CSV (quoted fields may contain newlines) ---
function parseCsv(text) {
  const rows = [];
  let row = [], field = "", q = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (q) {
      if (c === '"' && text[i + 1] === '"') { field += '"'; i++; }
      else if (c === '"') q = false;
      else field += c;
    } else if (c === '"') q = true;
    else if (c === ",") { row.push(field); field = ""; }
    else if (c === "\n" || c === "\r") {
      if (c === "\r" && text[i + 1] === "\n") i++;
      row.push(field); field = "";
      if (row.some((f) => f !== "")) rows.push(row);
      row = [];
    } else field += c;
  }
  if (field !== "" || row.length) { row.push(field); rows.push(row); }
  return rows;
}
const [header, ...records] = parseCsv(raw.toString("utf8"));
const col = (n) => header.indexOf(n);
const [cPref, cName, cMib, cAliases] = ["Preferred MIME Name", "Name", "MIBenum", "Aliases"].map(col);
if ([cPref, cName, cMib, cAliases].includes(-1)) throw new Error("unexpected CSV header " + header);

// Names are printable US-ASCII without spaces (RFC 2978 §2.3); some alias
// cells carry a remark in parentheses or brackets, which is dropped.
const isName = (s) => /^[\x21-\x7e]{1,40}$/.test(s) && !/^[(\[]/.test(s);
const entries = []; // { mib, cp, kind, display }
const names = new Map(); // lowercase -> entry index
const seenMib = new Set();
for (const r of records) {
  const mib = Number(r[cMib]);
  if (!Number.isInteger(mib)) throw new Error("bad MIBenum " + r[cMib]);
  seenMib.add(mib);
  const m = MAPPING[mib];
  if (!m) continue;
  const display = r[cPref] || r[cName];
  const idx = entries.length;
  const entry = { mib, cp: m[0], kind: m[1] ?? "", display };
  entries.push(entry);
  const aliasCell = r[cAliases].split(/\s+/);
  const stop = aliasCell.findIndex((a) => /^[(\[]/.test(a));
  const all = [r[cName], r[cPref], ...(stop < 0 ? aliasCell : aliasCell.slice(0, stop))].filter((a) => a && isName(a));
  // RFC 2047 §2: the charset of an encoded-word is a 'token' (no especials).
  const token = all.find((n) => !/[()<>@,;:"\/\[\]?.=]/.test(n));
  if (!token) throw new Error(`no token-safe name for MIBenum ${mib}`);
  entry.token = token;
  for (const n of all) {
    const k = n.toLowerCase();
    if (names.has(k) && names.get(k) !== idx) throw new Error(`name ${n} registered twice`);
    names.set(k, idx);
  }
}
for (const mib of Object.keys(MAPPING)) if (!seenMib.has(Number(mib))) throw new Error(`MIBenum ${mib} not in registry`);

// Update together with the cache (the CSV itself carries no date).
const VERSION = "fetched 2026-10-20; registry last updated 2026-10-02";
const sorted = [...names.entries()].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
const kindRs = {
  "": "Kind::Plain", bom16: "Kind::Utf16Bom", bom32: "Kind::Utf32Bom", ucs2: "Kind::Ucs2",
  gb2312: "Kind::Gb2312", euckr: "Kind::EucKr", big5: "Kind::Big5", sjis: "Kind::ShiftJis",
  eucjp: "Kind::EucJp", iso2022jp: "Kind::Iso2022Jp",
};
let out = `// @generated by tools/rfc2047/generate-charsets.mjs -- do not edit.
// Source: ${URL}
// SHA-256: ${sha256}
// IANA "Character Sets" registry (RFC 2978). License: the registry is
// dedicated to the public domain under CC0 1.0 by IANA and the IETF Trust
// (https://www.iana.org/help/licensing-terms). The code page for each
// charset is assigned by the generator (see its MAPPING table).
// Version: ${VERSION}

use crate::charset::{Entry, Kind};

/// Registered charsets with a code page, indexed by [\`NAMES\`].
pub(crate) static ENTRIES: [Entry; ${entries.length}] = [
`;
for (const e of entries) {
  out += `    Entry { name: ${JSON.stringify(e.display)}, token: ${JSON.stringify(e.token)}, mib_enum: ${e.mib}, code_page: ${e.cp}, kind: ${kindRs[e.kind]} },\n`;
}
out += `];

/// Every registered name and alias, ASCII-lowercased and sorted, with its
/// index into [\`ENTRIES\`].
pub(crate) static NAMES: [(&str, u16); ${sorted.length}] = [
`;
for (const [k, i] of sorted) out += `    (${JSON.stringify(k)}, ${i}),\n`;
out += "];\n";
const indexOf = (mib) => entries.findIndex((e) => e.mib === mib);
out += `
/// Index of UTF-8 in [\`ENTRIES\`].
pub(crate) const UTF_8: usize = ${indexOf(106)};
/// Index of US-ASCII in [\`ENTRIES\`].
pub(crate) const US_ASCII: usize = ${indexOf(3)};
/// Index of ISO-8859-1 in [\`ENTRIES\`].
pub(crate) const ISO_8859_1: usize = ${indexOf(4)};
`;
writeFileSync(outFile, out);
console.log(`${entries.length} charsets, ${sorted.length} names -> ${outFile}`);
