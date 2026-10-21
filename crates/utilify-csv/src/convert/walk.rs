//! One iterative traversal of nested JSON, shared by `flatten` and
//! `json_to_csv` for both JSON backends.
//!
//! The walk keeps one frame per open container (an iterator over its
//! entries, never a queue of its children), borrows every object key from
//! the value, and lets a [`Paths`] implementation decide how a path is
//! represented: interned trie nodes, for `flatten` keys and CSV columns.
//! Every check (depth, and the `Paths` hooks) runs before the frame or
//! scratch it guards is created.

use alloc::vec::Vec;

use super::FlattenOptions;
use super::tree::{Kind, Tree};
use crate::error::{Error, ErrorKind, Result};
use crate::stats;

/// One step of a path: an object key (borrowed from the value) or an
/// array index.
#[derive(Clone, Copy)]
pub(crate) enum Key<'a, U> {
    Name(&'a [U]),
    Index(usize),
}

/// How the walk builds paths. A mark is an opaque handle for a path that
/// a container's children extend.
pub(crate) trait Paths<'a, T: Tree<'a>> {
    type Mark: Copy;
    /// The empty path (the top-level value's).
    fn root(&self) -> Self::Mark;
    /// The path of a child: `parent` + delimiter + `key`, or just `key`
    /// for an entry of the top-level container (`parent == None`).
    fn child(&mut self, parent: Option<Self::Mark>, key: Key<'a, T::Unit>) -> Result<Self::Mark>;
    /// Called before the entries of an object with `len` keys are iterated
    /// (before any ordering scratch is built).
    fn enter_object(&mut self, len: usize) -> Result<()> {
        let _ = len;
        Ok(())
    }
    /// A value that is not flattened further, at path `at`.
    fn leaf(&mut self, at: Self::Mark, value: T) -> Result<()>;
}

enum Children<E, I> {
    Object(E),
    Array(core::iter::Enumerate<I>),
    Empty,
}

/// Visits every leaf `flatten` would produce, in traversal order, giving
/// `paths` each step.
///
/// Time: O(1) per entry plus what `paths` spends; memory: one frame per
/// open container (at most `depth_limit`, checked before a frame is made)
/// plus the backend's ordering scratch.
pub(crate) fn walk<'a, T: Tree<'a>, P: Paths<'a, T>>(
    value: T,
    opts: &FlattenOptions,
    paths: &mut P,
) -> Result<()> {
    if value.kind() == Kind::Scalar {
        return paths.leaf(paths.root(), value);
    }
    if opts.depth_limit == 0 {
        return Err(Error::new(ErrorKind::DepthLimit { limit: 0 }));
    }
    let mut stack = Vec::new();
    stack.push((None, children(value, paths)?, 1usize));
    note_frames(&stack);
    while let Some((prefix, iter, depth)) = stack.last_mut() {
        let (prefix, depth) = (*prefix, *depth);
        let next = match iter {
            Children::Object(it) => it.next().map(|(k, v)| (Key::Name(k), v)),
            Children::Array(it) => it.next().map(|(i, v)| (Key::Index(i), v)),
            Children::Empty => None,
        };
        let Some((key, child)) = next else {
            stack.pop();
            continue;
        };
        stats::work(1);
        let mark = paths.child(prefix, key)?;
        let recurse = match child.kind() {
            Kind::Object(n) => n > 0,
            Kind::Array(n) => n > 0 && !opts.keep_arrays,
            Kind::Scalar => false,
        } && (opts.max_levels == 0 || depth < opts.max_levels);
        if recurse {
            if depth >= opts.depth_limit {
                return Err(Error::new(ErrorKind::DepthLimit {
                    limit: opts.depth_limit,
                }));
            }
            let frame = children(child, paths)?;
            stack.push((Some(mark), frame, depth + 1));
            note_frames(&stack);
        } else {
            paths.leaf(mark, child)?;
        }
    }
    Ok(())
}

#[allow(clippy::type_complexity)]
fn children<'a, T: Tree<'a>, P: Paths<'a, T>>(
    v: T,
    paths: &mut P,
) -> Result<Children<impl Iterator<Item = (&'a [T::Unit], T)> + 'a, impl Iterator<Item = T> + 'a>> {
    match v.kind() {
        Kind::Object(n) => {
            paths.enter_object(n)?;
            Ok(Children::Object(v.entries()))
        }
        Kind::Array(_) => Ok(Children::Array(v.items().enumerate())),
        // Only called on containers.
        Kind::Scalar => Ok(Children::Empty),
    }
}

fn note_frames<X>(stack: &Vec<X>) {
    stats::peak(
        stats::Kind::Frames,
        stack.capacity() * core::mem::size_of::<X>(),
    );
}
