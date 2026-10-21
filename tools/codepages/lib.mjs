// Parsers for the mapping-data formats and the table model shared by the
// generator scripts (generate.mjs, spec.mjs).
//
// Table model ("Table"):
//   {
//     single: Int32Array(256)   code point for a 1-byte code, -1 unmapped, LEAD (-2) lead byte
//     double: Map<number, number>  (lead << 8 | trail) -> code point
//     decodeOnly: Set<number>   codes (1-byte: b, 2-byte: lead<<8|trail, flagged with DOUBLE bit)
//                               that decode but are not the preferred encoding of their char
//   }
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const here = dirname(fileURLToPath(import.meta.url));
export const cacheDir = join(here, "cache");
export const LEAD = -2;
export const DOUBLE = 0x10000; // marks a 2-byte code in decodeOnly / code keys

export function newTable() {
  return { single: new Int32Array(256).fill(-1), double: new Map(), decodeOnly: new Set() };
}

export function readCache(file) {
  return readFileSync(join(cacheDir, file), "latin1");
}

/** Header comment lines (leading '#' lines) of a source file, for provenance. */
export function headerOf(file, max = 12) {
  const out = [];
  for (const line of readCache(file).split(/\r?\n/)) {
    if (!line.startsWith("#")) {
      if (out.length) break;
      continue;
    }
    const t = line.replace(/^#\s?/, "").trimEnd();
    if (t && !/^\*+$/.test(t.trim())) out.push(t.trim());
    if (out.length >= max) break;
  }
  return out;
}

/**
 * unicode.org MAPPINGS "Format A" files: `0xXX[XX]<tab>0xUUUU<tab>#name`.
 * Lines with no Unicode value (UNDEFINED, DBCS LEAD BYTE) are lead bytes when
 * the comment says so, otherwise unmapped.
 */
export function parseUnicodeOrg(file) {
  const t = newTable();
  for (const raw of readCache(file).split(/\r?\n/)) {
    const line = raw.replace(/\x1a/g, "").trim(); // some files end with a DOS EOF (^Z)
    if (!line || line.startsWith("#")) continue;
    const m = /^0x([0-9A-Fa-f]+)\s+(0x[0-9A-Fa-f]+)?\s*(#.*)?$/.exec(line);
    if (!m) throw new Error(`${file}: cannot parse ${JSON.stringify(raw)}`);
    const code = parseInt(m[1], 16);
    const wide = m[1].length > 2;
    if (!m[2]) {
      if (/LEAD BYTE/i.test(m[3] ?? "")) t.single[code] = LEAD;
      continue;
    }
    const u = parseInt(m[2], 16);
    if (wide) {
      t.double.set(code, u);
      t.single[code >> 8] = LEAD;
    } else {
      if (t.single[code] >= 0) throw new Error(`${file}: duplicate byte ${code}`);
      t.single[code] = u;
    }
  }
  return t;
}

/**
 * ICU .ucm files. Keeps |0 (round trip) and |3 (decode-only) entries; |1
 * (best-fit, encode-only) and |2 (substitution) entries are not part of the
 * strict mapping and are returned separately for reference.
 */
export function parseUcm(file) {
  const t = newTable();
  const bestFit = [];
  let inMap = false;
  for (const raw of readCache(file).split(/\r?\n/)) {
    const line = raw.trim();
    if (line === "CHARMAP") {
      inMap = true;
      continue;
    }
    if (line === "END CHARMAP") break;
    if (!inMap || !line || line.startsWith("#")) continue;
    const m = /^((?:<U[0-9A-F]+>)+)\s+((?:\\x[0-9A-F]{2})+)\s+\|([0-4])$/.exec(line);
    if (!m) throw new Error(`${file}: cannot parse ${JSON.stringify(raw)}`);
    const cps = [...m[1].matchAll(/<U([0-9A-F]+)>/g)].map((x) => parseInt(x[1], 16));
    const bytes = [...m[2].matchAll(/\\x([0-9A-F]{2})/g)].map((x) => parseInt(x[1], 16));
    const flag = +m[3];
    if (cps.length !== 1) throw new Error(`${file}: multi-code-point mapping ${line}`);
    const u = cps[0];
    if (flag === 1 || flag === 2) {
      bestFit.push({ u, bytes, flag });
      continue;
    }
    if (bytes.length === 1) {
      if (t.single[bytes[0]] >= 0) throw new Error(`${file}: duplicate ${line}`);
      t.single[bytes[0]] = u;
      if (flag === 3) t.decodeOnly.add(bytes[0]);
    } else if (bytes.length === 2) {
      const code = (bytes[0] << 8) | bytes[1];
      if (t.double.has(code)) throw new Error(`${file}: duplicate ${line}`);
      t.double.set(code, u);
      t.single[bytes[0]] = LEAD;
      if (flag === 3) t.decodeOnly.add(code | DOUBLE);
    } else throw new Error(`${file}: ${bytes.length}-byte code ${line}`);
  }
  return { table: t, bestFit };
}

/** WHATWG index file: `pointer<tab>0xUUUU<tab>...` -> Map(pointer -> code point). */
export function parseWhatwgIndex(file) {
  const map = new Map();
  let identifier = null;
  let date = null;
  for (const raw of readCache(file).split(/\r?\n/)) {
    const id = /^# Identifier: (\S+)/.exec(raw);
    if (id) identifier = id[1];
    const dt = /^# Date: (\S+)/.exec(raw);
    if (dt) date = dt[1];
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const m = /^(\d+)\s+0x([0-9A-F]+)/.exec(line);
    if (!m) throw new Error(`${file}: cannot parse ${raw}`);
    map.set(+m[1], parseInt(m[2], 16));
  }
  return { map, identifier, date };
}

/** All (code, cp) pairs of a table in code order; 2-byte codes carry the DOUBLE bit. */
export function entries(t) {
  const out = [];
  for (let b = 0; b < 256; b++) if (t.single[b] >= 0) out.push([b, t.single[b]]);
  for (const [c, u] of [...t.double].sort((a, b) => a[0] - b[0])) out.push([c | DOUBLE, u]);
  return out;
}

/** Preferred encoding for every mapped char: Map(cp -> code). */
export function encoderOf(t) {
  const enc = new Map();
  for (const [code, u] of entries(t)) {
    if (t.decodeOnly.has(code)) continue;
    if (!enc.has(u)) enc.set(u, code);
  }
  return enc;
}

export function codeBytes(code) {
  return code & DOUBLE ? [(code >> 8) & 0xff, code & 0xff] : [code];
}
