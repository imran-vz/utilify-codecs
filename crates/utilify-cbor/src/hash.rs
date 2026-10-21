//! SipHash-2-4 (J.-P. Aumasson and D. J. Bernstein, "SipHash: a fast
//! short-input PRF", 2012), used for the keyed data-model digests that find
//! duplicate map keys.

/// Keys for a pair of SipHash instances (a 128-bit digest).
#[derive(Clone, Copy)]
pub(crate) struct Keys([u64; 4]);

impl Keys {
    /// Random keys with `std`, fixed keys without.
    pub(crate) fn new() -> Keys {
        #[cfg(feature = "std")]
        {
            use std::hash::{BuildHasher, Hasher};
            let state = std::collections::hash_map::RandomState::new();
            let mut k = [0u64; 4];
            for (i, slot) in k.iter_mut().enumerate() {
                let mut h = state.build_hasher();
                h.write_usize(i);
                *slot = h.finish();
            }
            Keys(k)
        }
        #[cfg(not(feature = "std"))]
        {
            Keys([
                0x0706_0504_0302_0100,
                0x0f0e_0d0c_0b0a_0908,
                0x5d1b_8d9c_3e4f_a2b7,
                0x93c4_7e21_aa50_6f18,
            ])
        }
    }

    pub(crate) fn pair(&self) -> (Sip, Sip) {
        (
            Sip::new(self.0[0], self.0[1]),
            Sip::new(self.0[2], self.0[3]),
        )
    }
}

/// An incremental SipHash-2-4.
#[derive(Clone)]
pub(crate) struct Sip {
    v: [u64; 4],
    tail: u64,
    ntail: usize,
    len: usize,
}

#[inline]
fn round(v: &mut [u64; 4]) {
    v[0] = v[0].wrapping_add(v[1]);
    v[1] = v[1].rotate_left(13);
    v[1] ^= v[0];
    v[0] = v[0].rotate_left(32);
    v[2] = v[2].wrapping_add(v[3]);
    v[3] = v[3].rotate_left(16);
    v[3] ^= v[2];
    v[0] = v[0].wrapping_add(v[3]);
    v[3] = v[3].rotate_left(21);
    v[3] ^= v[0];
    v[2] = v[2].wrapping_add(v[1]);
    v[1] = v[1].rotate_left(17);
    v[1] ^= v[2];
    v[2] = v[2].rotate_left(32);
}

impl Sip {
    pub(crate) fn new(k0: u64, k1: u64) -> Sip {
        Sip {
            v: [
                k0 ^ 0x736f_6d65_7073_6575,
                k1 ^ 0x646f_7261_6e64_6f6d,
                k0 ^ 0x6c79_6765_6e65_7261,
                k1 ^ 0x7465_6462_7974_6573,
            ],
            tail: 0,
            ntail: 0,
            len: 0,
        }
    }

    #[inline]
    fn block(&mut self, m: u64) {
        self.v[3] ^= m;
        round(&mut self.v);
        round(&mut self.v);
        self.v[0] ^= m;
    }

    pub(crate) fn write(&mut self, mut bytes: &[u8]) {
        self.len = self.len.wrapping_add(bytes.len());
        if self.ntail > 0 {
            while self.ntail < 8 {
                let Some((&b, rest)) = bytes.split_first() else {
                    return;
                };
                self.tail |= (b as u64) << (8 * self.ntail);
                self.ntail += 1;
                bytes = rest;
            }
            let m = self.tail;
            self.block(m);
            self.tail = 0;
            self.ntail = 0;
        }
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            let mut w = [0u8; 8];
            w.copy_from_slice(c);
            self.block(u64::from_le_bytes(w));
        }
        for (i, &b) in chunks.remainder().iter().enumerate() {
            self.tail |= (b as u64) << (8 * i);
        }
        self.ntail = chunks.remainder().len();
    }

    pub(crate) fn finish(&self) -> u64 {
        let mut s = self.clone();
        let m = s.tail | ((s.len as u64 & 0xff) << 56);
        s.block(m);
        s.v[2] ^= 0xff;
        for _ in 0..4 {
            round(&mut s.v);
        }
        s.v[0] ^ s.v[1] ^ s.v[2] ^ s.v[3]
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;

    /// The test vector of the SipHash paper (Appendix A): key 00..0f,
    /// message 00..0e.
    #[test]
    fn paper_vector() {
        let k0 = u64::from_le_bytes([0, 1, 2, 3, 4, 5, 6, 7]);
        let k1 = u64::from_le_bytes([8, 9, 10, 11, 12, 13, 14, 15]);
        let msg: alloc::vec::Vec<u8> = (0u8..15).collect();
        let mut s = Sip::new(k0, k1);
        s.write(&msg);
        assert_eq!(s.finish(), 0xa129_ca61_49be_45e5);
        // Fed in pieces.
        for split in 0..=15 {
            let mut s = Sip::new(k0, k1);
            s.write(&msg[..split]);
            s.write(&msg[split..]);
            assert_eq!(s.finish(), 0xa129_ca61_49be_45e5, "split {split}");
        }
    }
}
