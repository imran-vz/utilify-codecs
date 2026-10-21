//! Map types for the reference tables: hash maps with `std`, B-trees
//! without (O(log n) per lookup, so the linear-time bounds of the `std`
//! build gain a logarithmic factor).

#[cfg(feature = "std")]
pub(crate) type Map<K, V> = std::collections::HashMap<K, V>;
#[cfg(feature = "std")]
#[allow(dead_code, reason = "used by the JSON and serde features")]
pub(crate) type Set<K> = std::collections::HashSet<K>;

#[cfg(not(feature = "std"))]
pub(crate) type Map<K, V> = alloc::collections::BTreeMap<K, V>;
#[cfg(not(feature = "std"))]
#[allow(dead_code, reason = "used by the JSON and serde features")]
pub(crate) type Set<K> = alloc::collections::BTreeSet<K>;

/// A 64-bit content hash, used only to tell unequal values apart quickly
/// (equal hashes are always confirmed by comparing the content).
pub(crate) fn hash_of(value: impl core::hash::Hash) -> u64 {
    #[cfg(feature = "std")]
    {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
    }
    #[cfg(not(feature = "std"))]
    {
        use core::hash::Hasher;
        let mut h = Fnv(0xcbf2_9ce4_8422_2325);
        value.hash(&mut h);
        h.finish()
    }
}

/// FNV-1a (no `std` hasher available).
#[cfg(not(feature = "std"))]
struct Fnv(u64);

#[cfg(not(feature = "std"))]
impl core::hash::Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}
