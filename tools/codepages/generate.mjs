// Generate the utilify-codepages data tables.
//
//   node fetch.mjs            (download / verify the sources)
//   node generate.mjs
//
// Writes:
//   crates/utilify-codepages/src/data/spec/<cp>.bin     strict tables
//   crates/utilify-codepages/src/data/extra/*.bin       auxiliary tables (ISO-2022-JP, GB18030 ranges)
//   crates/utilify-codepages/src/generated.rs           page registry
//   crates/utilify-codepages/tests/fixtures/conformance/*  mapping files / digests for the conformance tests
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Reader, UNMAPPED, LEADV, Writer, header, readSeq, writeSeq } from "./blob.mjs";
import { DOUBLE, LEAD, encoderOf, entries, here, newTable, readCache } from "./lib.mjs";
import { IANA, PAGES, WINDOWS_NAMES } from "./pages.mjs";
import { ICU_DATA_COMMIT, LICENSES, SOURCES } from "./sources.mjs";
import { gb18030Ranges, iso2022jpKatakana, jis0208Table, specTable } from "./spec.mjs";

const crate = join(here, "../../crates/utilify-codepages");
const dataDir = join(crate, "src/data");
const lock = JSON.parse(readFileSync(join(here, "sources.lock.json"), "utf8"));
for (const d of ["spec", "extra"]) {
  rmSync(join(dataDir, d), { recursive: true, force: true });
  mkdirSync(join(dataDir, d), { recursive: true });
}

const sourceUrl = (file) => {
  const s = SOURCES.find((x) => x.file === file);
  return s ? s.url : file;
};
const provenance = (file) => {
  const s = SOURCES.find((x) => x.file === file);
  const lines = [`source: ${s.url}`, `sha256: ${lock[file].sha256}`];
  if (file.startsWith("icu/")) lines.push(`version: unicode-org/icu-data commit ${ICU_DATA_COMMIT}`);
  const dated = readCache(file)
    .split(/\r?\n/)
    .slice(0, 40)
    .map((l) => l.replace(/^#\s*/, "").trim())
    .filter((l) => /^(Date|Table version|Version|Mapping Version|Contents|File created on|Identifier|Unicode version)\b/i.test(l))
    .slice(0, 3);
  for (const d of dated) lines.push(`  ${d}`);
  lines.push(`license: ${LICENSES[s.license].name}`);
  return lines;
};

// ------------------------------------------------------------- spec blobs
function tableArrays(t) {
  const single = [...t.single].map((x) => (x === -1 ? UNMAPPED : x === LEAD ? LEADV : x));
  const leads = new Map();
  for (const [code, u] of t.double) {
    const lead = code >> 8;
    if (!leads.has(lead)) leads.set(lead, new Array(256).fill(UNMAPPED));
    leads.get(lead)[code & 255] = u;
  }
  for (const [code] of t.double) if (single[code >> 8] !== LEADV) throw new Error("pair without lead");
  for (const v of [...single, ...[...t.double.values()]]) if (v !== UNMAPPED && v !== LEADV && (v > 0xfffd || (v >= 0xd800 && v < 0xe000))) throw new Error(`value ${v}`);
  return { single, leads };
}

function writeSpecBlob(name, t, headerLines, baseTable, baseCp, dir = "spec") {
  const { single, leads } = tableArrays(t);
  const base = baseTable ? tableArrays(baseTable) : null;
  const w = new Writer();
  w.u8(1);
  w.u8((leads.size ? 1 : 0) | (base ? 2 : 0));
  if (base) w.varint(baseCp);
  writeSeq(w, single, base?.single);
  const sorted = [...leads.keys()].sort((a, b) => a - b);
  w.varint(sorted.length);
  for (const lead of sorted) {
    const row = leads.get(lead);
    let lo = 0;
    while (row[lo] === UNMAPPED) lo++;
    let hi = 255;
    while (row[hi] === UNMAPPED) hi--;
    w.u8(lead);
    w.u8(lo);
    w.u8(hi);
    const baseRow = base ? (base.leads.get(lead) ?? new Array(256).fill(UNMAPPED)).slice(lo, hi + 1) : null;
    writeSeq(w, row.slice(lo, hi + 1), baseRow);
  }
  const dOnly = [...t.decodeOnly].sort((a, b) => a - b);
  w.varint(dOnly.length);
  let prev = 0;
  for (const c of dOnly) {
    w.varint(c - prev);
    prev = c;
  }
  const blob = Buffer.concat([header(headerLines), w.bytes()]);
  writeFileSync(join(dataDir, dir, `${name}.bin`), blob);
  // verify
  const back = readSpecBlob(blob, baseTable);
  const a = JSON.stringify(entries(t)), b = JSON.stringify(entries(back));
  if (a !== b || JSON.stringify([...t.decodeOnly].sort()) !== JSON.stringify([...back.decodeOnly].sort())) throw new Error(`${name}: blob round trip failed`);
  for (let i = 0; i < 256; i++) if ((t.single[i] === LEAD) !== (back.single[i] === LEAD)) throw new Error(`${name}: lead mismatch`);
  return blob.length;
}

export function readSpecBlob(blob, baseTable) {
  const r = new Reader(blob);
  if (r.u8() !== 1) throw new Error("version");
  const flags = r.u8();
  if (flags & 2) r.varint();
  const base = baseTable ? tableArrays(baseTable) : null;
  const t = newTable();
  readSeq(r, 256, base?.single).forEach((v, i) => (t.single[i] = v === UNMAPPED ? -1 : v === LEADV ? LEAD : v));
  const n = r.varint();
  for (let k = 0; k < n; k++) {
    const lead = r.u8(), lo = r.u8(), hi = r.u8();
    const baseRow = base ? (base.leads.get(lead) ?? new Array(256).fill(UNMAPPED)).slice(lo, hi + 1) : null;
    readSeq(r, hi - lo + 1, baseRow).forEach((v, i) => {
      if (v !== UNMAPPED) t.double.set((lead << 8) | (lo + i), v);
    });
  }
  const d = r.varint();
  let prev = 0;
  for (let k = 0; k < d; k++) {
    prev += r.varint();
    t.decodeOnly.add(prev);
  }
  return t;
}

// ------------------------------------------------------------------- main
const report = [];
const registry = [];
let totalSpec = 0;
const tables = new Map();
for (const p of PAGES) {
  const r = specTable(p);
  if (r) tables.set(p.cp, r);
}
for (const p of PAGES) {
  const r = tables.get(p.cp);
  let specFile = null, info = "";
  if (r) {
    const baseCp = p.base;
    const base = baseCp ? tables.get(baseCp).table : null;
    const lines = [
      `utilify-codepages strict table for code page ${p.cp} (${p.name})`,
      ...r.sources.flatMap(provenance),
      ...r.notes.map((n) => `note: ${n}`),
      "generator: tools/codepages/generate.mjs",
    ];
    const size = writeSpecBlob(String(p.cp), r.table, lines, base, baseCp);
    totalSpec += size;
    specFile = `spec/${p.cp}.bin`;
    info += `spec ${size}B`;
  }
  registry.push({ ...p, specFile });
  report.push(`${p.cp} ${info}`);
}

// Auxiliary tables.
{
  const j = jis0208Table();
  const base = tables.get(20932).table;
  const size = writeSpecBlob("jis0208", j.table, [
    "utilify-codepages auxiliary table: WHATWG index jis0208 (EUC layout 0xA1-0xFE x 0xA1-0xFE), for ISO-2022-JP",
    ...provenance("whatwg/index-jis0208.txt"),
    "note: later duplicate pointers are decode-only (the encoder uses the index pointer, i.e. the first one)",
    "generator: tools/codepages/generate.mjs",
  ], base, 20932, "extra");
  report.push(`jis0208 ${size}B`);
  const k = iso2022jpKatakana();
  const g = gb18030Ranges();
  const w = new Writer();
  w.u8(1);
  w.varint(k.values.length);
  for (const v of k.values) {
    w.u8(v & 255);
    w.u8(v >> 8);
  }
  w.varint(g.ranges.length);
  let pp = 0, pc = 0;
  for (const [ptr, u] of g.ranges) {
    w.varint(ptr - pp);
    w.varint(u - pc);
    pp = ptr;
    pc = u;
  }
  const blob = Buffer.concat([
    header([
      "utilify-codepages auxiliary tables: WHATWG index ISO-2022-JP katakana, WHATWG index gb18030 ranges",
      ...provenance("whatwg/index-iso-2022-jp-katakana.txt"),
      ...provenance("whatwg/index-gb18030-ranges.txt"),
      "generator: tools/codepages/generate.mjs",
    ]),
    w.bytes(),
  ]);
  writeFileSync(join(dataDir, "extra", "whatwg.bin"), blob);
  report.push(`whatwg aux ${blob.length}B`);
  totalSpec += blob.length + size;
  const iscii = writeIscii();
  report.push(`iscii aux ${iscii}B`);
  totalSpec += iscii;
}
console.log(report.join("\n"));
console.log(`total spec ${totalSpec}B`);

writeFileSync(join(here, "last-report.txt"), report.join("\n") + `\ntotal spec ${totalSpec}B\n`);
// ------------------------------------------------------------------- ISCII
// IS 13194:1991 code positions -> Unicode. Devanagari from Apple's
// DEVANAGA.TXT (Mac OS Devanagari, "based on IS 13194:1991 (ISCII-91)"),
// bytes 0xA1-0xFA plus its two-byte nukta / halant sequences and its loose
// (encode-only) mappings. The other scripts use the same relative positions
// in their Unicode blocks (the Unicode Indic blocks follow the ISCII layout,
// The Unicode Standard §12.1), keeping only code points assigned in
// UnicodeData.txt 16.0.0.
function parseApplePairs(file) {
  const singles = new Map(), pairs = [], loose = [];
  for (const raw of readCache(file).split(/\r?\n/)) {
    const lm = /^#\s+U\+([0-9A-F]{4})\s+0x([0-9A-F]{2})\+0x([0-9A-F]{2})/.exec(raw);
    if (lm) loose.push([parseInt(lm[1], 16), parseInt(lm[2], 16), parseInt(lm[3], 16)]);
    const line = raw.replace(/#.*/, "").trim();
    if (!line) continue;
    const [code, uni] = line.split(/\s+/);
    const bytes = code.split("+").map((x) => parseInt(x, 16));
    const cps = uni.split("+").map((x) => parseInt(x, 16));
    if (bytes[0] < 0xa1) continue; // ASCII part and Apple's 0x80-0x91 additions
    if (bytes.length === 1) singles.set(bytes[0], cps);
    else pairs.push([bytes, cps]);
  }
  return { singles, pairs, loose };
}

function writeIscii() {
  const assigned = new Set();
  for (const line of readCache("ucd/UnicodeData.txt").split("\n")) {
    const cp = parseInt(line.split(";")[0], 16);
    if (cp >= 0x0900 && cp < 0x0d80) assigned.add(cp);
  }
  const dev = parseApplePairs("unicode/VENDORS/APPLE/DEVANAGA.TXT");
  // ATR order 0x42..0x4B: DEV BNG TML TLG ASM ORI KND MLM GJR PNJ
  const BASES = [0x0900, 0x0980, 0x0b80, 0x0c00, 0x0980, 0x0b00, 0x0c80, 0x0d00, 0x0a80, 0x0a00];
  const w = new Writer();
  w.u8(1);
  w.u8(BASES.length);
  const scripts = [];
  for (const base of BASES) {
    const tr = (cp) => {
      if (cp < 0x0900 || cp > 0x097f || cp === 0x0964 || cp === 0x0965) return cp;
      const t = cp - 0x0900 + base;
      return assigned.has(t) ? t : null;
    };
    const vals = [];
    for (let b = 0xa1; b <= 0xfa; b++) {
      const cps = dev.singles.get(b);
      const t = cps && cps.length === 1 ? tr(cps[0]) : null;
      vals.push(t === null || t === undefined ? UNMAPPED : t);
    }
    writeSeq(w, vals, null);
    const pairs = dev.pairs.map(([bytes, cps]) => [bytes, cps.map(tr)]).filter(([, cps]) => cps.every((x) => x !== null));
    w.varint(pairs.length);
    for (const [bytes, cps] of pairs) {
      w.u8(bytes[0]);
      w.u8(bytes[1]);
      w.u8(cps.length);
      for (const c of cps) {
        w.u8(c & 255);
        w.u8(c >> 8);
      }
    }
    const loose = dev.loose.map(([cp, b1, b2]) => [tr(cp), b1, b2]).filter(([cp]) => cp !== null);
    w.varint(loose.length);
    for (const [cp, b1, b2] of loose) {
      w.u8(cp & 255);
      w.u8(cp >> 8);
      w.u8(b1);
      w.u8(b2);
    }
    scripts.push({ base, vals, pairs, loose });
  }
  // Cross-check the derivation against Apple's own Gujarati table.
  const guj = parseApplePairs("unicode/VENDORS/APPLE/GUJARATI.TXT");
  const diffs = [];
  for (let b = 0xa1; b <= 0xfa; b++) {
    const a = guj.singles.get(b);
    const ours = scripts[8].vals[b - 0xa1];
    const theirs = a && a.length === 1 ? a[0] : UNMAPPED;
    if (ours !== theirs) diffs.push(`${b.toString(16)}:${ours.toString(16)}/${theirs.toString(16)}`);
  }
  console.log(`ISCII Gujarati derived vs Apple GUJARATI.TXT single-byte differences: ${diffs.join(" ") || "none"}`);
  const blob = Buffer.concat([
    header([
      "utilify-codepages auxiliary table: ISCII (IS 13194:1991) code positions 0xA1-0xFA per script, in ATR order DEV BNG TML TLG ASM ORI KND MLM GJR PNJ",
      ...provenance("unicode/VENDORS/APPLE/DEVANAGA.TXT"),
      ...provenance("ucd/UnicodeData.txt"),
      "note: non-Devanagari scripts use the Devanagari mapping at the same offset in their Unicode block, where that code point is assigned",
      "generator: tools/codepages/generate.mjs",
    ]),
    w.bytes(),
  ]);
  writeFileSync(join(dataDir, "extra", "iscii.bin"), blob);
  return blob.length;
}

// ------------------------------------------------------------------- names
// Windows (.NET) names first, then the IANA registry names and aliases of the
// entries listed in pages.mjs. Lookup keys are ASCII-lowercased; a key may
// name only one page (Windows names win over IANA aliases).
function parseCsv(text) {
  const rows = [];
  let row = [], field = "", q = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (q) {
      if (ch === '"' && text[i + 1] === '"') { field += '"'; i++; }
      else if (ch === '"') q = false;
      else field += ch;
    } else if (ch === '"') q = true;
    else if (ch === ",") { row.push(field); field = ""; }
    else if (ch === "\n") { row.push(field); rows.push(row); row = []; field = ""; }
    else if (ch !== "\r") field += ch;
  }
  if (field || row.length) { row.push(field); rows.push(row); }
  const [head, ...body] = rows;
  return body.map((r) => Object.fromEntries(head.map((h, k) => [h, r[k] ?? ""])));
}

function computeNames() {
  const iana = parseCsv(readFileSync(join(here, "cache/iana/character-sets-1.csv"), "utf8"));
  const byKey = new Map(); // lowercase -> cp
  const perPage = new Map(PAGES.map((p) => [p.cp, []]));
  const add = (cp, name, windows) => {
    name = name.trim();
    if (!name || /\s/.test(name) || /[^\x21-\x7e]/.test(name)) return;
    const key = name.toLowerCase();
    const had = byKey.get(key);
    if (had !== undefined) {
      if (had !== cp && windows) throw new Error(`Windows name ${name} for ${cp} and ${had}`);
      if (had !== cp) console.log(`name ${name}: IANA alias for ${cp} skipped, Windows name of ${had}`);
      return;
    }
    byKey.set(key, cp);
    perPage.get(cp).push(name);
  };
  for (const p of PAGES) if (WINDOWS_NAMES[p.cp]) add(p.cp, WINDOWS_NAMES[p.cp], true);
  const used = new Set();
  for (const r of iana) {
    const cp = IANA[r.Name];
    if (cp === undefined) continue;
    used.add(r.Name);
    if (!perPage.has(cp)) throw new Error(`IANA ${r.Name}: no page ${cp}`);
    for (const n of [r["Preferred MIME Name"], r.Name, ...r.Aliases.split("\n")]) {
      if (/^\(/.test(n.trim())) continue; // notes such as "(Aliases are provided ...)"
      add(cp, n, false);
    }
  }
  for (const n of Object.keys(IANA)) if (!used.has(n)) throw new Error(`IANA entry ${n} not in the registry`);
  // A name of the pattern forms must not point away from the page the pattern names.
  for (const [key, cp] of byKey) {
    const m = /^(?:cp|windows-|x-cp|ibm-?)0*(\d+)$/.exec(key);
    if (m && +m[1] !== cp && PAGES.some((p) => p.cp === +m[1])) throw new Error(`name ${key} -> ${cp} shadows page ${m[1]}`);
    if (/^\d+$/.test(key) && +key !== cp) throw new Error(`numeric name ${key} -> ${cp}`);
  }
  return { byKey, perPage };
}
const NAMES_DATA = computeNames();

// ---------------------------------------------------------------- registry
function rustKind(p) {
  const a = p.source.algo;
  if (!a) return "Kind::Table";
  return {
    utf8: "Kind::Utf8",
    utf7: "Kind::Utf7",
    utf16le: "Kind::Utf16 { big_endian: false }",
    utf16be: "Kind::Utf16 { big_endian: true }",
    utf32le: "Kind::Utf32 { big_endian: false }",
    utf32be: "Kind::Utf32 { big_endian: true }",
    ascii: "Kind::Ascii",
    iso2022jp: `Kind::Iso2022Jp(JpVariant::${{ 50220: "Cp50220", 50221: "Cp50221", 50222: "Cp50222" }[p.cp]})`,
    iso2022kr: "Kind::Iso2022Kr",
    iso2022cn: "Kind::Iso2022Cn",
    hz: "Kind::Hz",
    gb18030: "Kind::Gb18030",
    iscii: `Kind::Iscii(${p.cp - 57002})`,
  }[a];
}
const FEATURES = { windows: "windows", oem: "oem", iso8859: "iso8859", ebcdic: "ebcdic", mac: "mac", cjk: "cjk", iscii: "iscii", misc: "misc" };
const FAMILY = { utf: "Unicode", windows: "Windows", oem: "Oem", iso8859: "Iso8859", ebcdic: "Ebcdic", mac: "Mac", cjk: "Cjk", iscii: "Iscii", misc: "Misc" };

function writeRegistry(reg) {
  const out = [];
  out.push("// @generated by tools/codepages/generate.mjs -- do not edit.");
  out.push("// Page registry: number, display name, family, converter kind and data blobs.");
  out.push("// Data provenance is recorded in each blob's header (see src/data/) and in NOTICE.");
  out.push("");
  out.push("#[allow(unused_imports)]");
  out.push("use crate::page::{Family, JpVariant, Kind, PageDef};");
  out.push("use crate::table::Cache;");
  out.push("");
  const sorted = [...reg].sort((a, b) => a.cp - b.cp);
  for (const p of sorted) {
    const f = FEATURES[p.family];
    if (f) out.push(`#[cfg(feature = "${f}")]`);
    out.push(`static C${p.cp}: Cache = Cache::new();`);
  }
  out.push("");
  out.push("/// Every code page compiled into this build, sorted by number.");
  out.push("pub(crate) static PAGES: &[PageDef] = &[");
  for (const p of sorted) {
    const f = FEATURES[p.family];
    if (f) out.push(`    #[cfg(feature = "${f}")]`);
    out.push("    PageDef {");
    out.push(`        number: ${p.cp},`);
    out.push(`        name: ${JSON.stringify(p.name)},`);
    out.push(`        family: Family::${FAMILY[p.family]},`);
    out.push(`        kind: ${rustKind(p)},`);
    out.push(`        spec: ${p.specFile ? `Some(include_bytes!("data/${p.specFile}"))` : "None"},`);
    out.push(`        base: ${p.base ? `Some(${p.base})` : "None"},`);
    out.push(`        cache: &C${p.cp},`);
    out.push(`        names: &[${NAMES_DATA.perPage.get(p.cp).map((n) => JSON.stringify(n)).join(", ")}],`);
    out.push("    },");
  }
  out.push("];");
  out.push("");
  out.push("/// Every name of `PAGES` (Windows names, IANA names and aliases), ASCII-lowercased,");
  out.push("/// sorted by bytes for binary search: (name, code page number).");
  out.push("pub(crate) static NAMES: &[(&str, u16)] = &[");
  const famOf = new Map(PAGES.map((p) => [p.cp, FEATURES[p.family]]));
  const keys = [...NAMES_DATA.byKey.keys()].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  for (const k of keys) {
    const cp = NAMES_DATA.byKey.get(k);
    const f = famOf.get(cp);
    if (f) out.push(`    #[cfg(feature = "${f}")]`);
    out.push(`    (${JSON.stringify(k)}, ${cp}),`);
  }
  out.push("];");
  out.push("");
  writeFileSync(join(crate, "src/generated.rs"), out.join("\n"));
  // Keep the file as `cargo fmt` leaves it, so regenerating is a no-op.
  execFileSync("rustfmt", ["--edition", "2024", join(crate, "src/generated.rs")]);
}

// ------------------------------------------------------------- conformance
// The public mapping files the tests check the tables against. unicode.org
// files are stored with their header (copyright and terms) and data lines
// without the trailing character names; ICU .ucm files (large) are stored as
// a digest of their normalized |0 / |3 lines; WHATWG indexes as
// "pointer<TAB>code point" lines under their header.
function writeConformance() {
  const dir = join(crate, "tests/fixtures/conformance");
  rmSync(dir, { recursive: true, force: true });
  const files = new Set();
  for (const p of PAGES) if (p.source.um) files.add("unicode/" + p.source.um);
  files.add("unicode/VENDORS/APPLE/DEVANAGA.TXT");
  files.add("unicode/VENDORS/APPLE/GUJARATI.TXT");
  for (const f of files) {
    const out = [];
    let inHeader = true;
    for (const raw of readCache(f).replace(/\x1a/g, "").split(/\r?\n/)) {
      if (inHeader && raw.startsWith("#")) {
        out.push(raw);
        continue;
      }
      inHeader = false;
      const line = raw.trim();
      if (!line || line.startsWith("#")) continue;
      const [code, uni, ...rest] = line.split(/\s+/);
      if (uni && !uni.startsWith("#")) out.push(`${code}\t${uni}`);
      else out.push(`${code}\t#${/LEAD BYTE/i.test(line) ? "DBCS LEAD BYTE" : "UNDEFINED"}`);
    }
    const target = join(dir, f);
    mkdirSync(join(target, ".."), { recursive: true });
    writeFileSync(target, `# Normalized by tools/codepages/generate.mjs from ${sourceUrl(f)}\n# (sha256 ${lock[f].sha256}); character-name comments removed.\n` + out.join("\n") + "\n");
  }
  const ucm = {};
  for (const p of PAGES) {
    const file = p.source.ucm ?? p.source.prefer;
    if (!file) continue;
    const lines = [];
    let inMap = false;
    for (const raw of readCache("icu/" + file).split(/\r?\n/)) {
      const line = raw.trim();
      if (line === "CHARMAP") inMap = true;
      else if (line === "END CHARMAP") break;
      else if (inMap && line && !line.startsWith("#")) {
        const m = /^<U([0-9A-F]+)>\s+((?:\\x[0-9A-F]{2})+)\s+\|([0-4])$/.exec(line);
        if (m[3] === "0" || m[3] === "3") lines.push(`${m[2]} U+${m[1]} |${m[3]}`);
      }
    }
    if (p.eucTrails) {
      // the documented adjustment (see pages.mjs): no |3 pair outside the EUC trail range
      for (let k = lines.length - 1; k >= 0; k--) {
        const m = /^\\x([0-9A-F]{2})\\x([0-9A-F]{2}) .*\|3$/.exec(lines[k]);
        const hi = m && m[1] === "8E" ? 0xdf : 0xfe;
        if (m && (parseInt(m[2], 16) < 0xa1 || parseInt(m[2], 16) > hi)) lines.splice(k, 1);
      }
    }
    if (p.pcControls) {
      // the documented adjustment (see pages.mjs): 0x1A, 0x1C, 0x7F map to themselves
      for (const b of ["1A", "1C", "7F"]) {
        const k = lines.findIndex((l) => l.startsWith(`\\x${b} `));
        if (k >= 0) lines.splice(k, 1);
        lines.push(`\\x${b} U+00${b} |0`);
      }
    }
    lines.sort();
    ucm[p.cp] = {
      file,
      url: sourceUrl("icu/" + file),
      sourceSha256: lock["icu/" + file].sha256,
      role: p.source.ucm ? "source" : "preferred encodings",
      entries: lines.length,
      digest: createHash("sha256").update(lines.join("\n") + "\n").digest("hex"),
    };
  }
  writeFileSync(
    join(dir, "ucm.json"),
    JSON.stringify(
      {
        notes: [
          "Per page: SHA-256 of the sorted lines '<bytes as \\xHH...> U+XXXX |f' for every |0 (round trip) and |3 (decode only) entry of the ICU .ucm file (for 808 and 872 after the documented 0x1A/0x1C/0x7F adjustment; for 51932 without the |3 pairs outside the EUC-JP code structure: trail bytes outside 0xA1-0xFE, or after 0x8E outside 0xA1-0xDF).",
          `ICU data: unicode-org/icu-data commit ${ICU_DATA_COMMIT}, ${LICENSES["icu-data"].name}.`,
        ],
        pages: ucm,
      },
      null,
      1,
    ) + "\n",
  );
  for (const idx of ["index-gb18030.txt", "index-gb18030-ranges.txt", "index-jis0208.txt"]) {
    const f = "whatwg/" + idx;
    const out = [];
    for (const raw of readCache(f).split(/\r?\n/)) {
      if (raw.startsWith("#")) out.push(raw);
      else if (raw.trim()) out.push(raw.trim().split(/\s+/).slice(0, 2).join("\t"));
    }
    mkdirSync(join(dir, "whatwg"), { recursive: true });
    writeFileSync(join(dir, f), `# Normalized by tools/codepages/generate.mjs from ${sourceUrl(f)} (sha256 ${lock[f].sha256}).\n# ${LICENSES.whatwg.name}.\n` + out.join("\n") + "\n");
  }
}
writeConformance();

writeRegistry(registry);
