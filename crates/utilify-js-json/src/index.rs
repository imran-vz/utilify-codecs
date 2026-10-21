//! Key → entry-position index of [`Object`](crate::Object), keyed by UTF-16
//! code units.
//!
//! Maps with at most [`LINEAR_MAX`] entries are searched linearly and keep no
//! index. Larger ones index their entries:
//!
//! * with `std`: open addressing over SipHash with a random per-map seed
//!   (`RandomState`), so adversarial keys cannot force collisions;
//! * without `std` (no randomness available): a `BTreeMap` from a copy of each
//!   key to its position: O(log n), no hashing, and still adversary-proof.

use crate::prelude::*;

/// Maps with at most this many entries are searched linearly.
pub(crate) const LINEAR_MAX: usize = 8;

/// A key unit (a UTF-16 code unit); the hashing helpers are only used with
/// `std`.
#[cfg_attr(not(feature = "std"), allow(dead_code))]
pub(crate) trait Unit: Copy + Ord + Eq {
    /// Units packed into one `u64` hash word.
    const PER_WORD: u32;
    fn widen(self) -> u64;
}

impl Unit for u16 {
    const PER_WORD: u32 = 4;
    fn widen(self) -> u64 {
        u64::from(self)
    }
}

#[cfg(feature = "std")]
const EMPTY: usize = usize::MAX;

#[cfg(feature = "std")]
fn hash_units<U: Unit, I: Iterator<Item = U>>(state: &std::hash::RandomState, units: I) -> u64 {
    use core::hash::{BuildHasher, Hasher};
    let mut h = state.build_hasher();
    let bits = 64 / U::PER_WORD;
    let mut chunk: u64 = 0;
    let mut n = 0;
    let mut total: u64 = 0;
    for u in units {
        chunk = (chunk << bits) | u.widen();
        n += 1;
        total += 1;
        if n == U::PER_WORD {
            h.write_u64(chunk);
            chunk = 0;
            n = 0;
        }
    }
    h.write_u64(chunk);
    h.write_u64(total);
    h.finish()
}

/// The index. The map owns the entries; every method gets `key_at(i)`, the
/// units of entry `i`'s key, and the current number of entries.
#[derive(Clone)]
pub(crate) struct Index<U> {
    #[cfg(feature = "std")]
    table: Vec<usize>,
    #[cfg(feature = "std")]
    hasher: Option<std::hash::RandomState>,
    #[cfg(not(feature = "std"))]
    tree: alloc::collections::BTreeMap<Vec<U>, usize>,
    #[cfg(feature = "std")]
    _units: core::marker::PhantomData<U>,
}

impl<U: Unit> Index<U> {
    pub(crate) const fn new() -> Self {
        Index {
            #[cfg(feature = "std")]
            table: Vec::new(),
            #[cfg(feature = "std")]
            hasher: None,
            #[cfg(not(feature = "std"))]
            tree: alloc::collections::BTreeMap::new(),
            #[cfg(feature = "std")]
            _units: core::marker::PhantomData,
        }
    }

    fn is_active(&self) -> bool {
        #[cfg(feature = "std")]
        {
            !self.table.is_empty()
        }
        #[cfg(not(feature = "std"))]
        {
            !self.tree.is_empty()
        }
    }

    /// Position of the entry whose key has the units `probe()` yields.
    pub(crate) fn find<'k, I, P, F>(&self, probe: P, len: usize, key_at: F) -> Option<usize>
    where
        I: Iterator<Item = U>,
        P: Fn() -> I,
        F: Fn(usize) -> &'k [U],
        U: 'k,
    {
        if !self.is_active() {
            return (0..len).find(|&i| key_at(i).iter().copied().eq(probe()));
        }
        #[cfg(feature = "std")]
        {
            let state = self.hasher.as_ref()?;
            let mask = self.table.len() - 1;
            let mut slot = (hash_units(state, probe()) as usize) & mask;
            loop {
                let idx = *self.table.get(slot)?;
                if idx == EMPTY {
                    return None;
                }
                if key_at(idx).iter().copied().eq(probe()) {
                    return Some(idx);
                }
                slot = (slot + 1) & mask;
            }
        }
        #[cfg(not(feature = "std"))]
        {
            let _ = key_at;
            let k: Vec<U> = probe().collect();
            self.tree.get(&k).copied()
        }
    }

    /// Records that an entry was appended (there are now `len` entries).
    pub(crate) fn pushed<'k, F>(&mut self, len: usize, key_at: F)
    where
        F: Fn(usize) -> &'k [U],
        U: 'k,
    {
        if len <= LINEAR_MAX {
            return;
        }
        #[cfg(feature = "std")]
        {
            if self.table.is_empty() || len * 2 > self.table.len() {
                self.rebuild(len, key_at);
            } else {
                self.table_insert(len - 1, &key_at);
            }
        }
        #[cfg(not(feature = "std"))]
        {
            if self.tree.is_empty() {
                self.rebuild(len, key_at);
            } else {
                self.tree.insert(key_at(len - 1).to_vec(), len - 1);
            }
        }
    }

    #[cfg(feature = "std")]
    fn table_insert<'k, F>(&mut self, idx: usize, key_at: &F)
    where
        F: Fn(usize) -> &'k [U],
        U: 'k,
    {
        let Some(state) = self.hasher.as_ref() else {
            return;
        };
        let mask = self.table.len() - 1;
        let mut slot = (hash_units(state, key_at(idx).iter().copied()) as usize) & mask;
        while self.table[slot] != EMPTY {
            slot = (slot + 1) & mask;
        }
        self.table[slot] = idx;
    }

    /// Rebuilds the index for `len` entries (after a removal, or on growth).
    pub(crate) fn rebuild<'k, F>(&mut self, len: usize, key_at: F)
    where
        F: Fn(usize) -> &'k [U],
        U: 'k,
    {
        #[cfg(feature = "std")]
        {
            if len <= LINEAR_MAX {
                self.table = Vec::new();
                return;
            }
            if self.hasher.is_none() {
                self.hasher = Some(std::hash::RandomState::new());
            }
            let cap = (len * 2).next_power_of_two().max(32);
            self.table.clear();
            self.table.resize(cap, EMPTY);
            for i in 0..len {
                self.table_insert(i, &key_at);
            }
        }
        #[cfg(not(feature = "std"))]
        {
            self.tree.clear();
            if len > LINEAR_MAX {
                for i in 0..len {
                    self.tree.insert(key_at(i).to_vec(), i);
                }
            }
        }
    }

    /// Forgets everything (the map was emptied).
    pub(crate) fn clear(&mut self) {
        #[cfg(feature = "std")]
        {
            self.table = Vec::new();
        }
        #[cfg(not(feature = "std"))]
        {
            self.tree.clear();
        }
    }
}

impl<U: Unit> Default for Index<U> {
    fn default() -> Self {
        Index::new()
    }
}
