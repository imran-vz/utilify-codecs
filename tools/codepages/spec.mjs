// Build the strict ("spec") table of a table-based page from its sources.
import { DOUBLE, LEAD, entries, newTable, parseUcm, parseUnicodeOrg, parseWhatwgIndex } from "./lib.mjs";

const cache = new Map();

/**
 * Returns { table, sources: [file...], notes: [...] } for table-driven pages
 * (including the 2-byte part of GB18030), null for algorithmic pages.
 */
export function specTable(page) {
  if (cache.has(page.cp)) return cache.get(page.cp);
  const s = page.source;
  let result = null;
  if (s.um) {
    const table = parseUnicodeOrg("unicode/" + s.um);
    const sources = ["unicode/" + s.um];
    const notes = [];
    if (page.asciiControls) {
      for (const b of [...Array(32).keys(), 0x7f]) {
        if (table.single[b] !== -1) throw new Error(`${page.cp}: control ${b} already mapped`);
        table.single[b] = b;
      }
      notes.push("0x00-0x1F and 0x7F map to the C0 controls / DEL, as stated in the file's notes");
    }
    if (s.prefer) {
      // Decode-only codes: ICU's dump of the Windows converter marks them |3.
      const { table: w } = parseUcm("icu/" + s.prefer);
      sources.push("icu/" + s.prefer);
      notes.push(`preferred encoding of duplicate mappings taken from ${s.prefer} (|3 entries are decode-only)`);
      for (const code of w.decodeOnly) {
        const u = code & DOUBLE ? table.double.get(code & 0xffff) : table.single[code];
        const wu = code & DOUBLE ? w.double.get(code & 0xffff) : w.single[code];
        if (u === wu && u !== undefined) table.decodeOnly.add(code);
      }
    }
    result = { table, sources, notes };
  } else if (s.ucm) {
    const { table } = parseUcm("icu/" + s.ucm);
    result = { table, sources: ["icu/" + s.ucm], notes: ["|0 (round-trip) and |3 (decode-only) entries; |1 best-fit and |2 substitution entries are not used"] };
  } else if (s.algo === "gb18030") {
    result = gb18030Table();
  }
  if (result) {
    if (page.eucTrails) {
      let dropped = 0;
      for (const code of [...result.table.double.keys()]) {
        const trail = code & 0xff;
        const hi = code >> 8 === 0x8e ? 0xdf : 0xfe; // SS2: JIS X 0201 katakana 0xA1-0xDF
        if (trail < 0xa1 || trail > hi) {
          if (!result.table.decodeOnly.has(code | DOUBLE)) throw new Error(`${page.cp}: round-trip pair ${code.toString(16)} outside EUC`);
          result.table.double.delete(code);
          result.table.decodeOnly.delete(code | DOUBLE);
          dropped++;
        }
      }
      result.notes.push(`${dropped} decode-only (|3) pairs outside the EUC-JP code structure are not used (Shift_JIS-range trail bytes, and 0x8E 0xFD/0xFE): EUC-JP allows 0xA1-0xFE after a JIS X 0208 lead and 0xA1-0xDF after SS2 (0x8E)`);
    }
    if (page.pcControls) {
      for (const b of [0x1a, 0x1c, 0x7f]) result.table.single[b] = b;
      result.notes.push("0x1A, 0x1C and 0x7F map to U+001A, U+001C and U+007F (Microsoft OEM convention) instead of IBM's PC control rotation");
    }
    checkDuplicates(page, result.table);
  }
  cache.set(page.cp, result);
  return result;
}

/** GB18030 one- and two-byte codes from the WHATWG gb18030 index (Encoding Standard §10.2). */
function gb18030Table() {
  const { map, identifier, date } = parseWhatwgIndex("whatwg/index-gb18030.txt");
  const t = newTable();
  for (let b = 0; b < 0x80; b++) t.single[b] = b;
  t.single[0x80] = 0x20ac;
  for (let lead = 0x81; lead <= 0xfe; lead++) t.single[lead] = LEAD;
  for (const [pointer, u] of map) {
    const lead = 0x81 + Math.floor(pointer / 190);
    const off = pointer % 190;
    const trail = off + (off < 0x3f ? 0x40 : 0x41);
    t.double.set((lead << 8) | trail, u);
  }
  // The gb18030 encoder (not GBK) never writes 0x80: U+20AC uses its index pointer.
  t.decodeOnly.add(0x80);
  return {
    table: t,
    sources: ["whatwg/index-gb18030.txt"],
    notes: [`WHATWG index-gb18030 (Identifier ${identifier}, ${date}); 0x80 -> U+20AC per the gb18030 decoder`],
  };
}

/** WHATWG index-gb18030-ranges: [[pointer, codePoint]...] */
export function gb18030Ranges() {
  const { map, identifier, date } = parseWhatwgIndex("whatwg/index-gb18030-ranges.txt");
  return { ranges: [...map].sort((a, b) => a[0] - b[0]), identifier, date };
}

/** WHATWG jis0208 index laid out as EUC (0xA1-0xFE pairs), for ISO-2022-JP. */
export function jis0208Table() {
  const { map, identifier, date } = parseWhatwgIndex("whatwg/index-jis0208.txt");
  const t = newTable();
  for (let b = 0; b < 0x80; b++) t.single[b] = b;
  for (const [pointer, u] of [...map].sort((a, b) => a[0] - b[0])) {
    const lead = 0xa1 + Math.floor(pointer / 94);
    const trail = 0xa1 + (pointer % 94);
    if (lead > 0xfe) continue; // pointers beyond row 94 are not reachable through ISO-2022-JP
    t.single[lead] = LEAD;
    // Duplicates: WHATWG's encoder uses the first pointer (index pointer);
    // later pointers for the same code point are decode-only.
    t.double.set((lead << 8) | trail, u);
  }
  const seen = new Set();
  for (const [code, u] of entries(t)) {
    if (!(code & DOUBLE)) continue;
    if (seen.has(u)) t.decodeOnly.add(code);
    seen.add(u);
  }
  return { table: t, identifier, date };
}

/** WHATWG index-iso-2022-jp-katakana: halfwidth katakana U+FF61.. -> fullwidth. */
export function iso2022jpKatakana() {
  const { map, identifier, date } = parseWhatwgIndex("whatwg/index-iso-2022-jp-katakana.txt");
  return { values: [...map].sort((a, b) => a[0] - b[0]).map((x) => x[1]), identifier, date };
}

/**
 * Every char with several codes needs a preferred (non decode-only) code; when
 * several remain, the first in code order is preferred (`encoderOf`).
 */
function checkDuplicates(page, t) {
  const byChar = new Map();
  for (const [code, u] of entries(t)) {
    if (!byChar.has(u)) byChar.set(u, []);
    byChar.get(u).push(code);
  }
  const problems = [];
  for (const [u, codes] of byChar) {
    if (codes.length < 2) continue;
    const pref = codes.filter((c) => !t.decodeOnly.has(c));
    if (pref.length === 0) throw new Error(`${page.cp}: U+${u.toString(16)} has only decode-only codes`);
    if (pref.length > 1) problems.push([u, codes, pref]);
  }
  page.duplicateProblems = problems;
}

export { DOUBLE, LEAD, newTable };
