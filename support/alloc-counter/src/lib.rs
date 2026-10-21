//! Test-only counting global allocator for the utilify-codecs workspace.
//!
//! Install it in an integration test with
//! `#[global_allocator] static A: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;`
//! and measure a closure with [`measure`]. Counting is per thread, so tests
//! running in parallel do not disturb each other.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// A global allocator that forwards to [`System`] and, while [`measure`] runs
/// on the current thread, counts that thread's allocations.
pub struct Counting;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static TOTAL: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
    static FREES: Cell<usize> = const { Cell::new(0) };
    static REALLOCS: Cell<usize> = const { Cell::new(0) };
}

fn on_alloc(size: usize) {
    // `try_with` so allocation during thread-local teardown is not counted
    // and never panics.
    let _ = ARMED.try_with(|armed| {
        if armed.get() {
            TOTAL.with(|t| t.set(t.get().saturating_add(size)));
            COUNT.with(|c| c.set(c.get() + 1));
            LARGEST.with(|l| l.set(l.get().max(size)));
            LIVE.with(|l| {
                let live = l.get() + size as isize;
                l.set(live);
                PEAK.with(|p| p.set(p.get().max(live)));
            });
        }
    });
}

fn on_dealloc(size: usize) {
    let _ = ARMED.try_with(|armed| {
        if armed.get() {
            LIVE.with(|l| l.set(l.get() - size as isize));
        }
    });
}

fn count_event(counter: &'static std::thread::LocalKey<Cell<usize>>) {
    let _ = ARMED.try_with(|armed| {
        if armed.get() {
            counter.with(|c| c.set(c.get() + 1));
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        on_alloc(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        on_alloc(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        on_dealloc(layout.size());
        count_event(&FREES);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        on_dealloc(layout.size());
        on_alloc(new_size);
        count_event(&REALLOCS);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

/// What [`measure`] observed on the current thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Sum of all bytes requested (including reallocation targets).
    pub total: usize,
    /// Highest number of bytes live at once, relative to the start.
    pub peak: usize,
    /// Largest single request.
    pub largest: usize,
    /// Number of allocation requests (including reallocations).
    pub count: usize,
    /// Number of deallocations (frees; reallocations are not included).
    pub frees: usize,
    /// Number of reallocations.
    pub reallocs: usize,
}

/// Runs `f` and returns its result with the allocation statistics of the
/// current thread during the call. Requires [`Counting`] to be installed as
/// the global allocator; otherwise all statistics are zero.
pub fn measure<R>(f: impl FnOnce() -> R) -> (R, Stats) {
    TOTAL.with(|t| t.set(0));
    LIVE.with(|l| l.set(0));
    PEAK.with(|p| p.set(0));
    LARGEST.with(|l| l.set(0));
    COUNT.with(|c| c.set(0));
    FREES.with(|c| c.set(0));
    REALLOCS.with(|c| c.set(0));
    ARMED.with(|a| a.set(true));
    let out = f();
    ARMED.with(|a| a.set(false));
    let stats = Stats {
        total: TOTAL.with(Cell::get),
        peak: PEAK.with(Cell::get).max(0) as usize,
        largest: LARGEST.with(Cell::get),
        count: COUNT.with(Cell::get),
        frees: FREES.with(Cell::get),
        reallocs: REALLOCS.with(Cell::get),
    };
    (out, stats)
}
