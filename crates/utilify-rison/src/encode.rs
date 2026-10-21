//! The `Value` encoder: iterative (an explicit stack of open containers),
//! so any nesting depth is safe on a small thread stack.

use alloc::collections::btree_map;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use crate::char_class::is_id;
use crate::{Array, Error, ErrorKind, Map, Value};

enum Members<'a> {
    Tree(btree_map::Iter<'a, String, Value>),
    Sorted(alloc::vec::IntoIter<(&'a String, &'a Value)>),
}

impl<'a> Iterator for Members<'a> {
    type Item = (&'a String, &'a Value);
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Members::Tree(it) => it.next(),
            Members::Sorted(it) => it.next(),
        }
    }
}

enum Work<'a> {
    Array {
        items: core::slice::Iter<'a, Value>,
        first: bool,
        close: bool,
    },
    Object {
        members: Members<'a>,
        first: bool,
        close: bool,
    },
}

/// A key or string value: an id when the string is one, otherwise a
/// quoted string with `!` and `'` escaped (grammar: `string`).
pub(crate) fn write_str<W: Write + ?Sized>(w: &mut W, s: &str) -> fmt::Result {
    if is_id(s) {
        return w.write_str(s);
    }
    w.write_char('\'')?;
    let mut run = 0;
    for (i, b) in s.bytes().enumerate() {
        if b == b'!' || b == b'\'' {
            w.write_str(&s[run..i])?;
            w.write_char('!')?;
            run = i;
        }
    }
    w.write_str(&s[run..])?;
    w.write_char('\'')
}

fn members(m: &Map, sort: bool) -> Members<'_> {
    // The specification sorts keys as JavaScript does (UTF-16 code units).
    // A BTreeMap iterates in code point order, which only differs when a
    // key holds a supplementary-plane character (UTF-8 lead byte >= 0xF0).
    if sort && m.keys().any(|k| k.bytes().any(|b| b >= 0xF0)) {
        let mut v: Vec<(&String, &Value)> = m.iter().collect();
        v.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        Members::Sorted(v.into_iter())
    } else {
        Members::Tree(m.iter())
    }
}

struct Encoder<'a> {
    stack: Vec<Work<'a>>,
    sort: bool,
}

impl<'a> Encoder<'a> {
    /// Writes a scalar, or opens a container (its contents are written by
    /// `run`).
    fn value<W: Write + ?Sized>(&mut self, w: &mut W, v: &'a Value) -> fmt::Result {
        match v {
            Value::Null => w.write_str("!n"),
            Value::Bool(true) => w.write_str("!t"),
            Value::Bool(false) => w.write_str("!f"),
            Value::Number(n) => write!(w, "{n}"),
            Value::String(s) => write_str(w, s),
            Value::Array(a) => {
                w.write_str("!(")?;
                self.open_array(a, true);
                Ok(())
            }
            Value::Object(o) => {
                w.write_char('(')?;
                self.open_map(o, true);
                Ok(())
            }
        }
    }

    fn open_array(&mut self, a: &'a Array, close: bool) {
        self.stack.push(Work::Array {
            items: a.iter(),
            first: true,
            close,
        });
    }

    fn open_map(&mut self, m: &'a Map, close: bool) {
        self.stack.push(Work::Object {
            members: members(m, self.sort),
            first: true,
            close,
        });
    }

    fn run<W: Write + ?Sized>(&mut self, w: &mut W) -> fmt::Result {
        while let Some(top) = self.stack.last_mut() {
            let (next, close) = match top {
                Work::Array {
                    items,
                    first,
                    close,
                } => match items.next() {
                    Some(item) => {
                        if !core::mem::take(first) {
                            w.write_char(',')?;
                        }
                        (Some(item), *close)
                    }
                    None => (None, *close),
                },
                Work::Object {
                    members,
                    first,
                    close,
                } => match members.next() {
                    Some((k, v)) => {
                        if !core::mem::take(first) {
                            w.write_char(',')?;
                        }
                        write_str(w, k)?;
                        w.write_char(':')?;
                        (Some(v), *close)
                    }
                    None => (None, *close),
                },
            };
            match next {
                Some(v) => self.value(w, v)?,
                None => {
                    self.stack.pop();
                    if close {
                        w.write_char(')')?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Writes `v` as Rison.
pub(crate) fn write_value<W: Write + ?Sized>(w: &mut W, v: &Value, sort: bool) -> fmt::Result {
    let mut e = Encoder {
        stack: Vec::new(),
        sort,
    };
    e.value(w, v)?;
    e.run(w)
}

/// Writes an array's elements; `close` adds the `!(` `)` brackets (Rison)
/// and leaves them out otherwise (A-Rison).
pub(crate) fn write_array<W: Write + ?Sized>(
    w: &mut W,
    a: &Array,
    sort: bool,
    close: bool,
) -> fmt::Result {
    if close {
        w.write_str("!(")?;
    }
    let mut e = Encoder {
        stack: Vec::new(),
        sort,
    };
    e.open_array(a, close);
    e.run(w)
}

/// Writes an object's members; `close` adds the `(` `)` brackets (Rison)
/// and leaves them out otherwise (O-Rison).
pub(crate) fn write_map<W: Write + ?Sized>(
    w: &mut W,
    m: &Map,
    sort: bool,
    close: bool,
) -> fmt::Result {
    if close {
        w.write_char('(')?;
    }
    let mut e = Encoder {
        stack: Vec::new(),
        sort,
    };
    e.open_map(m, close);
    e.run(w)
}

enum Children<'a> {
    Array(core::slice::Iter<'a, Value>),
    Object(btree_map::Values<'a, String, Value>),
}

impl<'a> Iterator for Children<'a> {
    type Item = &'a Value;
    fn next(&mut self) -> Option<&'a Value> {
        match self {
            Children::Array(it) => it.next(),
            Children::Object(it) => it.next(),
        }
    }
}

fn children(v: &Value) -> Option<Children<'_>> {
    match v {
        Value::Array(a) => Some(Children::Array(a.iter())),
        Value::Object(m) => Some(Children::Object(m.values())),
        _ => None,
    }
}

/// Walks `v` without recursion, keeping only the open ancestry (memory
/// proportional to the depth, not to the number of containers): fails if
/// it nests more than `max_depth` arrays and objects (counted as the
/// decoder counts them), and calls `number` on every number.
pub(crate) fn check_tree(
    v: &Value,
    max_depth: usize,
    mut number: impl FnMut(&crate::Number) -> Result<(), Error>,
) -> Result<(), Error> {
    let too_deep = || Error::new(ErrorKind::DepthLimitExceeded { limit: max_depth });
    let mut stack: Vec<Children<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        if let Some(v) = next.take() {
            if let Value::Number(n) = v {
                number(n)?;
            }
            if let Some(c) = children(v) {
                if stack.len() >= max_depth {
                    return Err(too_deep());
                }
                stack.push(c);
            }
        }
        let Some(top) = stack.last_mut() else {
            return Ok(());
        };
        match top.next() {
            Some(child) => next = Some(child),
            None => {
                stack.pop();
            }
        }
    }
}

/// Fails if `v` nests more than `max_depth` arrays and objects.
pub(crate) fn check_depth(v: &Value, max_depth: usize) -> Result<(), Error> {
    check_tree(v, max_depth, |_| Ok(()))
}
