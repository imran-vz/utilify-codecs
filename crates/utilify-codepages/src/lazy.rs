//! A lazily initialised value, shared between threads: `std::sync::OnceLock`
//! with `std`, `once_cell::race::OnceBox` in `no_std` builds (where two
//! threads racing on first use may both build the value; one is kept).

#[cfg(feature = "std")]
pub(crate) struct Lazy<T>(std::sync::OnceLock<T>);

#[cfg(feature = "std")]
impl<T> Lazy<T> {
    pub(crate) const fn new() -> Self {
        Lazy(std::sync::OnceLock::new())
    }

    pub(crate) fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(f)
    }
}

#[cfg(not(feature = "std"))]
pub(crate) struct Lazy<T>(once_cell::race::OnceBox<T>);

#[cfg(not(feature = "std"))]
impl<T> Lazy<T> {
    pub(crate) const fn new() -> Self {
        Lazy(once_cell::race::OnceBox::new())
    }

    pub(crate) fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(|| alloc::boxed::Box::new(f()))
    }
}
