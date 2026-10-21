// Binary table format shared with crates/utilify-codepages/src/table.rs.
// Keep the two in sync; generate.mjs decodes every blob it writes with
// `readSpec` below and checks the result.
//
// Every blob starts with a provenance header: UTF-8 text terminated by a
// NUL byte (skipped by the runtime), then:
//
// Spec table blob (version 1):
//   u8 version = 1
//   u8 flags: bit0 has pairs, bit1 derived from a base table
//   [varint base page number]                      if derived
//   seq(256)  single-byte values                   (base positions: the base's single table)
//   varint lead count, then per lead:
//     u8 lead, u8 lo, u8 hi, seq(hi - lo + 1)      (base positions: the base's pairs of this lead)
//   varint decode-only count, then varint deltas of the sorted codes
//     (code = byte, or 0x10000 | lead << 8 | trail)
//
//   values: 0xFFFF unmapped, 0xFFFE lead byte (single table only), else a BMP code point.
//   seq(n): tokens until n values are produced; token = varint h, kind = h & 7, count = (h >> 3) + 1:
//     0 unmapped run      1 consecutive run, then zigzag varint (first - prev)
//     2 raw u16 LE values 3 values prev + i8 delta each   4 copy from base
//   prev starts at 0 for each seq and becomes (value + 1) after every mapped value.

export const UNMAPPED = 0xffff;
export const LEADV = 0xfffe;

export class Writer {
  constructor() {
    this.out = [];
  }
  u8(v) {
    this.out.push(v & 0xff);
  }
  varint(v) {
    if (v < 0 || !Number.isInteger(v)) throw new Error(`varint ${v}`);
    while (v >= 0x80) {
      this.out.push((v & 0x7f) | 0x80);
      v = Math.floor(v / 128);
    }
    this.out.push(v);
  }
  bytes() {
    return Buffer.from(this.out);
  }
}

const zz = (d) => (d >= 0 ? d * 2 : -d * 2 - 1);
const unzz = (z) => (z & 1 ? -(z + 1) / 2 : z / 2);

/** Write seq(values) with optional base values at the same positions. */
export function writeSeq(w, values, base) {
  let prev = 0;
  let i = 0;
  const n = values.length;
  const mapped = (v) => v !== UNMAPPED && v !== LEADV;
  const run = (kind, count) => w.varint(((count - 1) << 3) | kind);
  while (i < n) {
    // copy from base
    if (base) {
      let c = 0;
      while (i + c < n && base[i + c] === values[i + c]) c++;
      if (c >= 2 || (c === 1 && values[i] !== UNMAPPED)) {
        run(4, c);
        for (let k = 0; k < c; k++) if (mapped(values[i + k])) prev = values[i + k] + 1;
        i += c;
        continue;
      }
    }
    const v = values[i];
    if (v === UNMAPPED) {
      let c = 0;
      while (i + c < n && values[i + c] === UNMAPPED && !(base && base[i + c] === UNMAPPED && c > 0)) c++;
      run(0, c);
      i += c;
      continue;
    }
    if (v === LEADV) {
      // leads are stored as raw values
      run(2, 1);
      w.u8(v & 0xff);
      w.u8(v >> 8);
      i++;
      continue;
    }
    let c = 1;
    while (i + c < n && values[i + c] === v + c && !(base && base[i + c] === values[i + c])) c++;
    if (c >= 2) {
      run(1, c);
      w.varint(zz(v - prev));
      prev = v + c;
      i += c;
      continue;
    }
    // literal group: stop before a consecutive pair, an unmapped value, a lead or a base match
    const stop = (j) =>
      j >= n ||
      !mapped(values[j]) ||
      (j + 1 < n && values[j + 1] === values[j] + 1) ||
      (base && base[j] === values[j]);
    let small = 0;
    let p = prev;
    while (!stop(i + small) && Math.abs(values[i + small] - p) < 128) {
      p = values[i + small] + 1;
      small++;
    }
    if (small >= 1) {
      run(3, small);
      for (let k = 0; k < small; k++) {
        w.u8((values[i + k] - prev) & 0xff);
        prev = values[i + k] + 1;
      }
      i += small;
      continue;
    }
    let raw = 1;
    while (!stop(i + raw) && Math.abs(values[i + raw] - (values[i + raw - 1] + 1)) >= 128) raw++;
    run(2, raw);
    for (let k = 0; k < raw; k++) {
      w.u8(values[i + k] & 0xff);
      w.u8(values[i + k] >> 8);
      prev = values[i + k] + 1;
    }
    i += raw;
  }
}

export class Reader {
  constructor(buf) {
    this.b = buf;
    this.i = buf.indexOf(0) + 1; // skip provenance header
  }
  u8() {
    if (this.i >= this.b.length) throw new Error("truncated");
    return this.b[this.i++];
  }
  varint() {
    let v = 0;
    let mul = 1;
    for (;;) {
      const x = this.u8();
      v += (x & 0x7f) * mul;
      if (x < 0x80) return v;
      mul *= 128;
    }
  }
}

export function readSeq(r, n, base) {
  const out = [];
  let prev = 0;
  while (out.length < n) {
    const h = r.varint();
    const kind = h & 7;
    const c = Math.floor(h / 8) + 1;
    if (out.length + c > n) throw new Error("seq overflow");
    for (let k = 0; k < c; k++) {
      let v;
      if (kind === 0) v = UNMAPPED;
      else if (kind === 1) {
        if (k === 0) prev += unzz(r.varint());
        v = prev;
      } else if (kind === 2) v = r.u8() | (r.u8() << 8);
      else if (kind === 3) v = (prev + ((r.u8() << 24) >> 24)) & 0xffff;
      else if (kind === 4) {
        if (!base) throw new Error("copy without base");
        v = base[out.length];
      } else throw new Error(`bad kind ${kind}`);
      out.push(v);
      if (v !== UNMAPPED && v !== LEADV) prev = v + 1;
    }
  }
  return out;
}

export const header = (lines) => Buffer.from(lines.join("\n") + "\n\0", "utf8");
