//! Test-only accounting of scratch memory and work, so the adversarial
//! tests can check the complexity bounds without a counting allocator
//! (the workspace forbids `unsafe`). In normal builds every function here
//! is an empty inline no-op.

pub(crate) use imp::*;

#[cfg(not(test))]
#[allow(dead_code)] // each item is used by some feature combination
mod imp {
    #[derive(Clone, Copy)]
    pub(crate) enum Kind {
        Frames,
        Order,
        Trie,
        Slots,
        Field,
        Output,
    }

    #[inline(always)]
    pub(crate) fn peak(_: Kind, _: usize) {}
    #[inline(always)]
    pub(crate) fn acquire(_: Kind, _: usize) {}
    #[inline(always)]
    pub(crate) fn work(_: usize) {}
}

#[cfg(test)]
#[allow(dead_code)] // used by the JSON adversarial tests
mod imp {
    use std::cell::RefCell;

    /// What a piece of scratch memory is for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Kind {
        /// Walk frames (one per open container).
        Frames,
        /// ECMAScript-order scratch of the objects being iterated (live sum).
        Order,
        /// The column-name trie and its child index.
        Trie,
        /// The per-row value slots.
        Slots,
        /// A field's scratch: the length counter's and serializer's stacks,
        /// a name's edge list.
        Field,
        /// The output (bounded by `max_output_len`; excluded from the
        /// scratch total).
        Output,
    }

    const KINDS: usize = 6;

    #[derive(Default)]
    pub(crate) struct Stats {
        live: [usize; KINDS],
        peak: [usize; KINDS],
        pub(crate) work: usize,
    }

    impl Stats {
        /// The sum of the peaks of every kind: an upper bound on the peak
        /// extra memory, the output excluded.
        pub(crate) fn peak_total(&self) -> usize {
            self.peak[..Kind::Output as usize].iter().sum()
        }
        pub(crate) fn peak_of(&self, kind: Kind) -> usize {
            self.peak[kind as usize]
        }
    }

    std::thread_local! {
        static STATS: RefCell<Stats> = RefCell::new(Stats::default());
    }

    pub(crate) fn reset() {
        STATS.with(|s| *s.borrow_mut() = Stats::default());
    }

    pub(crate) fn take() -> Stats {
        STATS.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    pub(crate) fn peak(kind: Kind, bytes: usize) {
        STATS.with(|s| {
            let mut s = s.borrow_mut();
            let p = &mut s.peak[kind as usize];
            *p = (*p).max(bytes);
        });
    }

    pub(crate) fn acquire(kind: Kind, bytes: usize) {
        STATS.with(|s| {
            let mut s = s.borrow_mut();
            let k = kind as usize;
            s.live[k] += bytes;
            s.peak[k] = s.peak[k].max(s.live[k]);
        });
    }

    pub(crate) fn release(kind: Kind, bytes: usize) {
        STATS.with(|s| {
            let mut s = s.borrow_mut();
            let k = kind as usize;
            s.live[k] = s.live[k].saturating_sub(bytes);
        });
    }

    pub(crate) fn work(units: usize) {
        STATS.with(|s| s.borrow_mut().work += units);
    }
}
