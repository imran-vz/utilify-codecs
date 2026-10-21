//! Externalizable AMF 3 classes (AMF 3 §3.12).
//!
//! An externalizable object's body is written by its class
//! (`flash.utils.IExternalizable.writeExternal`) in a private format: a
//! sequence of raw `IDataOutput` bytes and AMF 3 values (`writeObject`),
//! which share the message's reference tables. Nothing on the wire says
//! where the body ends, so a decoder can only read classes it knows.
//!
//! An [`Externalizable`] handler describes a class's body one part at a
//! time; an [`ExternalizableRegistry`] maps class names to handlers and is
//! passed to the decoders through
//! [`DecodeOptions::externalizable`](crate::DecodeOptions::externalizable).
//! The encoders need no handler: they write the parts back in order.
//!
//! ```
//! use utilify_amf::{amf3, DecodeOptions, Externalizable, ExternalizableRegistry, Part, PartKind, Parts, Result};
//!
//! /// A class that writes a 32-bit count, then that many AMF 3 values.
//! struct Counted;
//!
//! impl Externalizable for Counted {
//!     fn next_part(&self, _class: &str, parts: &Parts<'_>) -> Result<PartKind> {
//!         let Some(Part::Bytes(count)) = parts.get(0) else {
//!             return Ok(PartKind::Bytes(4));
//!         };
//!         let count = u32::from_be_bytes([count[0], count[1], count[2], count[3]]) as usize;
//!         Ok(if parts.len() <= count { PartKind::Value } else { PartKind::End })
//!     }
//! }
//!
//! let registry = ExternalizableRegistry::new().with("com.example.Counted", Counted);
//! let options = DecodeOptions::STRICT.externalizable(registry);
//! // object, U29O-traits-ext, class name, count 2, integers 1 and 2.
//! let mut bytes = vec![0x0A, 0x07, 0x27];
//! bytes.extend_from_slice(b"com.example.Counted");
//! bytes.extend_from_slice(&[0, 0, 0, 2, 0x04, 0x01, 0x04, 0x02]);
//! let value = amf3::decode_with(&bytes, &options)?;
//! assert_eq!(amf3::encode(&value)?, bytes);
//! # Ok::<(), utilify_amf::Error>(())
//! ```

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use crate::Result;
use crate::amf3::{ExternalPart, Value};
use crate::collections::Map;

/// What an externalizable body holds next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PartKind {
    /// `n` raw bytes (`IDataInput.readBytes`, `readInt`, `readUTF`, …).
    Bytes(usize),
    /// One AMF 3 value (`IDataInput.readObject`), sharing the message's
    /// reference tables.
    Value,
    /// The body is complete.
    End,
}

/// One part of an externalizable body, as seen by a handler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part<'a> {
    /// Raw bytes.
    Bytes(&'a [u8]),
    /// An AMF 3 value. The value itself is available when decoding to
    /// [`amf3::Value`](crate::amf3::Value) and `None` while deserialising
    /// with serde (which streams values into the target type).
    Value(Option<&'a Value>),
}

/// The parts of a body read so far.
#[derive(Clone, Copy)]
pub struct Parts<'a> {
    inner: PartsInner<'a>,
}

#[derive(Clone, Copy)]
enum PartsInner<'a> {
    Decoded(&'a [ExternalPart]),
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    Streamed(&'a [Option<&'a [u8]>]),
}

impl<'a> Parts<'a> {
    pub(crate) fn decoded(parts: &'a [ExternalPart]) -> Self {
        Parts {
            inner: PartsInner::Decoded(parts),
        }
    }

    /// Parts where `None` is a value and `Some` raw bytes.
    #[cfg(feature = "serde")]
    pub(crate) fn streamed(parts: &'a [Option<&'a [u8]>]) -> Self {
        Parts {
            inner: PartsInner::Streamed(parts),
        }
    }

    /// The number of parts read so far.
    #[must_use]
    pub fn len(&self) -> usize {
        match self.inner {
            PartsInner::Decoded(p) => p.len(),
            PartsInner::Streamed(p) => p.len(),
        }
    }

    /// Whether no part has been read yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Part `i`.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<Part<'a>> {
        match self.inner {
            PartsInner::Decoded(p) => p.get(i).map(|part| match part {
                ExternalPart::Bytes(b) => Part::Bytes(b),
                ExternalPart::Value(v) => Part::Value(Some(v)),
            }),
            PartsInner::Streamed(p) => p.get(i).map(|part| match part {
                Some(b) => Part::Bytes(b),
                None => Part::Value(None),
            }),
        }
    }

    /// The last part.
    #[must_use]
    pub fn last(&self) -> Option<Part<'a>> {
        self.len().checked_sub(1).and_then(|i| self.get(i))
    }

    /// The parts in order.
    pub fn iter(&self) -> impl Iterator<Item = Part<'a>> + 'a {
        let parts = *self;
        (0..parts.len()).filter_map(move |i| parts.get(i))
    }
}

impl fmt::Debug for Parts<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// How to read the body of one externalizable class.
///
/// The decoder asks [`next_part`](Externalizable::next_part) for each part
/// in turn, so a body is read iteratively and can be resumed when input
/// arrives in pieces. Handlers should look at the last few parts only:
/// `next_part` is called once per part with all parts so far.
pub trait Externalizable: Send + Sync {
    /// What follows `parts` in the body of an object of class
    /// `class_name`. An error ends decoding (its offset is set to the
    /// object's position).
    fn next_part(&self, class_name: &str, parts: &Parts<'_>) -> Result<PartKind>;

    /// Whether the body is always exactly one AMF 3 value. serde then
    /// deserialises the object as that value (as the Flex collection
    /// classes are seen by ActionScript code); otherwise as a sequence of
    /// its parts.
    fn single_value(&self) -> bool {
        false
    }
}

/// A body that is one AMF 3 value: Flex's `ArrayCollection`, `ArrayList`
/// and `ObjectProxy` write their source array or object this way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SingleValue;

impl Externalizable for SingleValue {
    fn next_part(&self, _class_name: &str, parts: &Parts<'_>) -> Result<PartKind> {
        Ok(if parts.is_empty() {
            PartKind::Value
        } else {
            PartKind::End
        })
    }

    fn single_value(&self) -> bool {
        true
    }
}

/// Class names of the Flex externalizable classes whose body is one AMF 3
/// value: `flex.messaging.io.ArrayCollection`, `flex.messaging.io.ArrayList`
/// and `flex.messaging.io.ObjectProxy`.
pub const FLEX_EXTERNALIZABLE_CLASSES: &[&str] = &[
    "flex.messaging.io.ArrayCollection",
    "flex.messaging.io.ArrayList",
    "flex.messaging.io.ObjectProxy",
];

const FLEX: &[(&str, &dyn Externalizable)] = &[
    (FLEX_EXTERNALIZABLE_CLASSES[0], &SingleValue),
    (FLEX_EXTERNALIZABLE_CLASSES[1], &SingleValue),
    (FLEX_EXTERNALIZABLE_CLASSES[2], &SingleValue),
];

/// A handler, borrowed from a static table or shared.
#[derive(Clone)]
pub(crate) enum Handler {
    Static(&'static dyn Externalizable),
    Shared(Arc<dyn Externalizable>),
}

impl core::ops::Deref for Handler {
    type Target = dyn Externalizable;

    fn deref(&self) -> &Self::Target {
        match self {
            Handler::Static(h) => *h,
            Handler::Shared(h) => &**h,
        }
    }
}

/// Externalizable classes the decoders can read, by class name.
///
/// ```
/// use utilify_amf::{ExternalizableRegistry, SingleValue};
///
/// let registry = ExternalizableRegistry::FLEX.with("com.example.Wrapper", SingleValue);
/// assert!(registry.get("flex.messaging.io.ArrayCollection").is_some());
/// assert!(registry.get("com.example.Wrapper").is_some());
/// assert!(registry.get("com.example.Other").is_none());
/// ```
#[derive(Clone)]
pub struct ExternalizableRegistry {
    inner: Registry,
    /// Length of the longest registered class name: a longer name cannot
    /// match, so it is rejected before it is hashed or compared.
    longest: usize,
}

#[derive(Clone)]
enum Registry {
    Static(&'static [(&'static str, &'static dyn Externalizable)]),
    Shared(Arc<Map<String, Handler>>),
}

impl ExternalizableRegistry {
    /// No classes: every externalizable object is an
    /// [`ErrorKind::Externalizable`](crate::ErrorKind::Externalizable) error.
    pub const EMPTY: ExternalizableRegistry = ExternalizableRegistry::from_static(&[]);

    /// The Flex classes of [`FLEX_EXTERNALIZABLE_CLASSES`], as
    /// [`SingleValue`].
    pub const FLEX: ExternalizableRegistry = ExternalizableRegistry::from_static(FLEX);

    /// An empty registry.
    #[must_use]
    pub const fn new() -> Self {
        ExternalizableRegistry::EMPTY
    }

    /// A registry over a static table (usable in `const`s). Lookups scan
    /// the table, once per distinct class-name string of a message.
    #[must_use]
    pub const fn from_static(
        classes: &'static [(&'static str, &'static dyn Externalizable)],
    ) -> Self {
        let mut longest = 0;
        let mut i = 0;
        while i < classes.len() {
            if classes[i].0.len() > longest {
                longest = classes[i].0.len();
            }
            i += 1;
        }
        ExternalizableRegistry {
            inner: Registry::Static(classes),
            longest,
        }
    }

    fn shared_map(&mut self) -> &mut Map<String, Handler> {
        if let Registry::Static(list) = self.inner {
            let map = list
                .iter()
                .map(|&(name, h)| (String::from(name), Handler::Static(h)))
                .collect();
            self.inner = Registry::Shared(Arc::new(map));
        }
        match &mut self.inner {
            Registry::Shared(map) => Arc::make_mut(map),
            Registry::Static(_) => unreachable!(),
        }
    }

    /// Registers (or replaces) the handler of `class_name`.
    pub fn insert(
        &mut self,
        class_name: impl Into<String>,
        handler: impl Externalizable + 'static,
    ) -> &mut Self {
        let handler: Arc<dyn Externalizable> = Arc::new(handler);
        let class_name: String = class_name.into();
        self.longest = self.longest.max(class_name.len());
        self.shared_map()
            .insert(class_name, Handler::Shared(handler));
        self
    }

    /// [`insert`](Self::insert), by value.
    #[must_use]
    pub fn with(
        mut self,
        class_name: impl Into<String>,
        handler: impl Externalizable + 'static,
    ) -> Self {
        self.insert(class_name, handler);
        self
    }

    /// The handler of `class_name`. A name longer than every registered
    /// one is unknown at once (a length check, before any hashing or
    /// comparing), so a long attacker-chosen class name costs nothing.
    #[must_use]
    pub fn get(&self, class_name: &str) -> Option<&dyn Externalizable> {
        if class_name.len() > self.longest {
            return None;
        }
        match &self.inner {
            Registry::Static(list) => list.iter().find(|(n, _)| *n == class_name).map(|&(_, h)| h),
            Registry::Shared(map) => map.get(class_name).map(|h| &**h),
        }
    }

    /// Length of the longest registered class name.
    pub(crate) fn longest(&self) -> usize {
        self.longest
    }

    pub(crate) fn handler(&self, class_name: &str) -> Option<Handler> {
        // Constant work for a name no registered class can match.
        if class_name.len() > self.longest {
            return None;
        }
        match &self.inner {
            Registry::Static(list) => list
                .iter()
                .find(|(n, _)| *n == class_name)
                .map(|&(_, h)| Handler::Static(h)),
            Registry::Shared(map) => map.get(class_name).cloned(),
        }
    }

    /// The registered class names (in no particular order).
    pub fn class_names(&self) -> impl Iterator<Item = &str> {
        let (list, map) = match &self.inner {
            Registry::Static(list) => (Some(list.iter().map(|(n, _)| *n)), None),
            Registry::Shared(map) => (None, Some(map.keys().map(String::as_str))),
        };
        list.into_iter().flatten().chain(map.into_iter().flatten())
    }

    /// Whether no class is registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        match &self.inner {
            Registry::Static(list) => list.is_empty(),
            Registry::Shared(map) => map.is_empty(),
        }
    }
}

impl Default for ExternalizableRegistry {
    fn default() -> Self {
        ExternalizableRegistry::EMPTY
    }
}

impl fmt::Debug for ExternalizableRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<&str> = self.class_names().collect();
        names.sort_unstable();
        f.debug_tuple("ExternalizableRegistry")
            .field(&names)
            .finish()
    }
}
