//! `alloc` items used throughout the crate (the crate is `no_std` without
//! the `std` feature), and the map types: `HashMap` / `HashSet` with `std`
//! (randomly seeded, so hostile names cannot force collisions), `BTreeMap` /
//! `BTreeSet` without (no randomness is available, and ordered maps have no
//! collision worst case; lookups cost O(log n) comparisons).

#[allow(unused_imports)]
pub(crate) use alloc::{
    borrow::{Cow, ToOwned},
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[cfg(feature = "std")]
pub(crate) type Map<K, V> = std::collections::HashMap<K, V>;
#[cfg(feature = "std")]
pub(crate) type Set<K> = std::collections::HashSet<K>;
#[cfg(not(feature = "std"))]
pub(crate) type Map<K, V> = alloc::collections::BTreeMap<K, V>;
#[cfg(not(feature = "std"))]
pub(crate) type Set<K> = alloc::collections::BTreeSet<K>;
