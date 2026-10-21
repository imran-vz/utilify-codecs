//! Auxiliary tables that are not a page of their own.

#[cfg(feature = "cjk")]
pub(crate) use cjk::*;

#[cfg(feature = "cjk")]
mod cjk {
    use alloc::vec::Vec;

    use crate::lazy::Lazy;
    use crate::table::{Encoder, Reader, SpecTable, spec_table};

    /// WHATWG index jis0208 in EUC layout (0xA1-0xFE pairs), stored
    /// against code page 20932.
    pub(crate) fn jis0208() -> &'static SpecTable {
        static T: Lazy<SpecTable> = Lazy::new();
        T.get_or_init(|| {
            let base = crate::page::find(20932).and_then(spec_table);
            SpecTable::parse(include_bytes!("data/extra/jis0208.bin"), base)
                .expect("built-in jis0208 table is well-formed")
        })
    }

    pub(crate) fn jis0208_encoder() -> &'static Encoder {
        static E: Lazy<Encoder> = Lazy::new();
        E.get_or_init(|| Encoder::of(jis0208()))
    }

    pub(crate) struct Whatwg {
        /// index ISO-2022-JP katakana: U+FF61 + i -> value.
        pub(crate) katakana: Vec<u16>,
        /// index gb18030 ranges: (pointer, code point), sorted.
        pub(crate) ranges: Vec<(u32, u32)>,
    }

    pub(crate) fn whatwg() -> &'static Whatwg {
        static W: Lazy<Whatwg> = Lazy::new();
        W.get_or_init(|| {
            parse_whatwg(include_bytes!("data/extra/whatwg.bin"))
                .expect("built-in WHATWG tables are well-formed")
        })
    }

    fn parse_whatwg(blob: &[u8]) -> Option<Whatwg> {
        let mut r = Reader::new(blob);
        if r.u8()? != 1 {
            return None;
        }
        let n = r.varint()?;
        let mut katakana = Vec::with_capacity(n as usize);
        for _ in 0..n {
            katakana.push(r.u16le()?);
        }
        let n = r.varint()?;
        let mut ranges = Vec::with_capacity(n as usize);
        let (mut p, mut c) = (0u32, 0u32);
        for _ in 0..n {
            p = p.checked_add(r.varint()?)?;
            c = c.checked_add(r.varint()?)?;
            ranges.push((p, c));
        }
        Some(Whatwg { katakana, ranges })
    }
}

#[cfg(feature = "iscii")]
pub(crate) mod iscii_data {
    use alloc::vec::Vec;

    use crate::lazy::Lazy;
    use crate::table::{Reader, UNMAPPED};

    pub(crate) struct Script {
        /// Code points of bytes 0xA1..=0xFA (`UNMAPPED` if none).
        pub(crate) single: [u16; 90],
        /// Two-byte sequences: (first, second, code points).
        pub(crate) pairs: Vec<(u8, u8, Vec<u16>)>,
        /// Encode-only mappings: (code point, first, second).
        pub(crate) loose: Vec<(u16, u8, u8)>,
    }

    pub(crate) fn scripts() -> &'static [Script] {
        static S: Lazy<Vec<Script>> = Lazy::new();
        S.get_or_init(|| {
            parse(include_bytes!("data/extra/iscii.bin"))
                .expect("built-in ISCII table is well-formed")
        })
    }

    fn parse(blob: &[u8]) -> Option<Vec<Script>> {
        let mut r = Reader::new(blob);
        if r.u8()? != 1 {
            return None;
        }
        let n = r.u8()?;
        let mut out = Vec::new();
        for _ in 0..n {
            let mut single = [UNMAPPED; 90];
            crate::table::read_seq_public(&mut r, &mut single)?;
            let np = r.varint()?;
            let mut pairs = Vec::new();
            for _ in 0..np {
                let a = r.u8()?;
                let b = r.u8()?;
                let k = r.u8()?;
                let mut cps = Vec::new();
                for _ in 0..k {
                    cps.push(r.u16le()?);
                }
                pairs.push((a, b, cps));
            }
            let nl = r.varint()?;
            let mut loose = Vec::new();
            for _ in 0..nl {
                let cp = r.u16le()?;
                loose.push((cp, r.u8()?, r.u8()?));
            }
            out.push(Script {
                single,
                pairs,
                loose,
            });
        }
        Some(out)
    }
}
