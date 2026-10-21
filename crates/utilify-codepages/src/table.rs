//! Table-driven code pages: the binary table format written by
//! `tools/codepages/blob.mjs` and the strict converters built on it.
//!
//! A blob is a provenance header (text up to a NUL byte), then:
//!
//! ```text
//! u8 version (1), u8 flags (bit0: has pairs, bit1: stored against a base page)
//! [varint base page]          if bit1
//! seq(256)                    single-byte values
//! varint lead count, per lead: u8 lead, u8 lo, u8 hi, seq(hi - lo + 1)
//! varint n, n varint deltas   sorted decode-only codes (byte, or 0x10000 | lead << 8 | trail)
//! ```
//!
//! Values are BMP code points, `0xFFFF` (unmapped) or `0xFFFE` (lead byte).
//! `seq(n)` is a run-length / delta coding: tokens `varint h`, kind `h & 7`,
//! count `(h >> 3) + 1`: 0 unmapped run, 1 consecutive run (then zigzag
//! varint start delta), 2 raw u16 LE values, 3 one-byte signed deltas,
//! 4 copy from the base table at the same positions.

#[cfg(not(feature = "alloc"))]
mod no_alloc {
    /// Without `alloc` there are no tables to cache.
    pub(crate) struct Cache;

    impl Cache {
        pub(crate) const fn new() -> Self {
            Cache
        }
    }
}
#[cfg(not(feature = "alloc"))]
pub(crate) use no_alloc::Cache;

#[cfg(feature = "alloc")]
pub(crate) use imp::*;

#[cfg(feature = "alloc")]
mod imp {
    use alloc::vec::Vec;

    use crate::lazy::Lazy;
    use crate::page::PageDef;

    pub(crate) const UNMAPPED: u16 = 0xFFFF;
    pub(crate) const LEAD: u16 = 0xFFFE;
    /// Flag marking a two-byte code in decode-only lists.
    const PAIR: u32 = 0x1_0000;

    /// Lazily built tables of one page.
    pub(crate) struct Cache {
        pub(crate) spec: Lazy<SpecTable>,
        pub(crate) encoder: Lazy<Encoder>,
        /// ASCII bytes that decode to themselves / ASCII characters that encode
        /// to themselves (bit n for byte or character n), see `codec::ascii_masks`.
        #[allow(dead_code)]
        pub(crate) ascii: Lazy<(u128, u128)>,
    }

    impl Cache {
        pub(crate) const fn new() -> Self {
            Cache {
                spec: Lazy::new(),
                encoder: Lazy::new(),
                ascii: Lazy::new(),
            }
        }
    }

    pub(crate) struct Reader<'a> {
        b: &'a [u8],
        i: usize,
    }

    impl<'a> Reader<'a> {
        /// Starts after the provenance header.
        pub(crate) fn new(b: &'a [u8]) -> Self {
            let i = b.iter().position(|&x| x == 0).map_or(b.len(), |p| p + 1);
            Reader { b, i }
        }

        pub(crate) fn u8(&mut self) -> Option<u8> {
            let v = *self.b.get(self.i)?;
            self.i += 1;
            Some(v)
        }

        pub(crate) fn varint(&mut self) -> Option<u32> {
            let mut v: u32 = 0;
            let mut shift = 0;
            loop {
                let x = self.u8()?;
                v |= u32::from(x & 0x7F).checked_shl(shift)?;
                if x < 0x80 {
                    return Some(v);
                }
                shift += 7;
                if shift > 28 {
                    return None;
                }
            }
        }

        pub(crate) fn u16le(&mut self) -> Option<u16> {
            let lo = self.u8()?;
            let hi = self.u8()?;
            Some(u16::from_le_bytes([lo, hi]))
        }
    }

    fn unzigzag(z: u32) -> i32 {
        ((z >> 1) as i32) ^ -((z & 1) as i32)
    }

    /// Decodes `out.len()` values of a `seq`; `base` gives the values at the
    /// same positions in the base table.
    fn read_seq(r: &mut Reader<'_>, out: &mut [u16], base: Option<&[u16]>) -> Option<()> {
        let mut prev: u16 = 0;
        let mut i = 0;
        while i < out.len() {
            let h = r.varint()?;
            let kind = h & 7;
            let count = usize::try_from(h >> 3).ok()? + 1;
            if i + count > out.len() {
                return None;
            }
            for k in 0..count {
                let v = match kind {
                    0 => UNMAPPED,
                    1 => {
                        if k == 0 {
                            prev = (i32::from(prev) + unzigzag(r.varint()?)) as u16;
                        }
                        prev
                    }
                    2 => r.u16le()?,
                    3 => prev.wrapping_add(r.u8()? as i8 as u16),
                    4 => *base?.get(i + k)?,
                    _ => return None,
                };
                out[i + k] = v;
                if v != UNMAPPED && v != LEAD {
                    prev = v.wrapping_add(1);
                }
            }
            i += count;
        }
        Some(())
    }

    /// `seq` without a base table (used by the auxiliary tables).
    #[allow(dead_code)]
    pub(crate) fn read_seq_public(r: &mut Reader<'_>, out: &mut [u16]) -> Option<()> {
        read_seq(r, out, None)
    }

    /// Strict decode table of a table-driven page.
    pub(crate) struct SpecTable {
        pub(crate) single: [u16; 256],
        /// Row index + 1 per lead byte (0 = no pairs).
        row_of: [u16; 256],
        rows: Vec<[u16; 256]>,
        decode_only: Vec<u32>,
    }

    impl SpecTable {
        pub(crate) fn parse(blob: &[u8], base: Option<&SpecTable>) -> Option<SpecTable> {
            let mut r = Reader::new(blob);
            if r.u8()? != 1 {
                return None;
            }
            let flags = r.u8()?;
            if flags & 2 != 0 {
                r.varint()?;
                base?;
            }
            let base = if flags & 2 != 0 { base } else { None };
            let mut t = SpecTable {
                single: [UNMAPPED; 256],
                row_of: [0; 256],
                rows: Vec::new(),
                decode_only: Vec::new(),
            };
            read_seq(&mut r, &mut t.single, base.map(|b| &b.single[..]))?;
            let leads = r.varint()?;
            for _ in 0..leads {
                let lead = r.u8()?;
                let lo = usize::from(r.u8()?);
                let hi = usize::from(r.u8()?);
                if hi < lo || t.row_of[usize::from(lead)] != 0 {
                    return None;
                }
                let mut row = [UNMAPPED; 256];
                let base_row = base.map(|b| b.row(lead));
                read_seq(
                    &mut r,
                    &mut row[lo..=hi],
                    base_row.as_ref().map(|br| &br[lo..=hi]),
                )?;
                t.rows.push(row);
                t.row_of[usize::from(lead)] = u16::try_from(t.rows.len()).ok()?;
            }
            let n = r.varint()?;
            let mut prev = 0u32;
            for _ in 0..n {
                prev = prev.checked_add(r.varint()?)?;
                t.decode_only.push(prev);
            }
            Some(t)
        }

        fn row(&self, lead: u8) -> [u16; 256] {
            match self.row_of[usize::from(lead)] {
                0 => [UNMAPPED; 256],
                i => self.rows[usize::from(i) - 1],
            }
        }

        pub(crate) fn pair(&self, lead: u8, trail: u8) -> u16 {
            match self.row_of[usize::from(lead)] {
                0 => UNMAPPED,
                i => self.rows[usize::from(i) - 1][usize::from(trail)],
            }
        }

        /// All mapped (code, code point) entries in code order: single bytes,
        /// then pairs. Pair codes are `0x10000 | lead << 8 | trail`.
        pub(crate) fn entries(&self) -> impl Iterator<Item = (u32, u16)> + '_ {
            let singles = (0u32..256).filter_map(|b| {
                let v = self.single[b as usize];
                (v != UNMAPPED && v != LEAD).then_some((b, v))
            });
            let pairs = (0u32..256).flat_map(move |lead| {
                let row = self.row_of[lead as usize];
                (0u32..256).filter_map(move |trail| {
                    if row == 0 {
                        return None;
                    }
                    let v = self.rows[usize::from(row) - 1][trail as usize];
                    (v != UNMAPPED).then_some((PAIR | lead << 8 | trail, v))
                })
            });
            singles.chain(pairs)
        }

        fn is_decode_only(&self, code: u32) -> bool {
            self.decode_only.binary_search(&code).is_ok()
        }
    }

    /// Code point -> code, as a two-level table over the BMP.
    pub(crate) struct Encoder {
        block_of: [u16; 256],
        blocks: Vec<[u16; 256]>,
    }

    /// An encoded code: one or two bytes.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Code {
        One(u8),
        Two(u8, u8),
    }

    impl Code {
        pub(crate) fn push(self, out: &mut Vec<u8>) {
            match self {
                Code::One(b) => out.push(b),
                Code::Two(a, b) => out.extend_from_slice(&[a, b]),
            }
        }
    }

    impl Encoder {
        fn new() -> Self {
            Encoder {
                block_of: [0; 256],
                blocks: Vec::new(),
            }
        }

        /// Encoder of the strict table: the first non-decode-only code of each
        /// code point, in code order.
        pub(crate) fn of(t: &SpecTable) -> Encoder {
            let mut e = Encoder::new();
            for (code, cp) in t.entries() {
                if t.is_decode_only(code) {
                    continue;
                }
                let v = if code & PAIR != 0 {
                    (code & 0xFFFF) as u16
                } else {
                    code as u16
                };
                e.insert_if_absent(cp, v);
            }
            e
        }

        fn insert_if_absent(&mut self, cp: u16, v: u16) {
            let hi = usize::from(cp >> 8);
            if self.block_of[hi] == 0 {
                self.blocks.push([UNMAPPED; 256]);
                self.block_of[hi] = self.blocks.len() as u16;
            }
            let slot = &mut self.blocks[usize::from(self.block_of[hi]) - 1][usize::from(cp & 0xFF)];
            if *slot == UNMAPPED {
                *slot = v;
            }
        }

        pub(crate) fn get(&self, c: char) -> Option<Code> {
            let cp = u32::from(c);
            if cp > 0xFFFF {
                return None;
            }
            let blk = self.block_of[(cp >> 8) as usize];
            if blk == 0 {
                return None;
            }
            let v = self.blocks[usize::from(blk) - 1][(cp & 0xFF) as usize];
            match v {
                UNMAPPED => None,
                0..=0xFF => Some(Code::One(v as u8)),
                _ => Some(Code::Two((v >> 8) as u8, v as u8)),
            }
        }
    }

    /// The strict table of a page (built on first use).
    pub(crate) fn spec_table(page: &'static PageDef) -> Option<&'static SpecTable> {
        let blob = page.spec?;
        Some(page.cache.spec.get_or_init(|| {
            let base = page.base.and_then(crate::page::find).and_then(spec_table);
            SpecTable::parse(blob, base).expect("built-in code page table is well-formed")
        }))
    }

    pub(crate) fn encoder(page: &'static PageDef) -> Option<&'static Encoder> {
        let t = spec_table(page)?;
        Some(page.cache.encoder.get_or_init(|| Encoder::of(t)))
    }
}
