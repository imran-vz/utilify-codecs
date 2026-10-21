//! Values and tables an async reader has finished with, dropped a bounded
//! number of nodes at a time so that freeing a large message never holds
//! one poll.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::{amf0, amf3};

/// Something whose remaining elements can be dropped one at a time.
trait Pile {
    /// Drops one element; `false` when none was left.
    fn drop_one(&mut self) -> bool;
}

impl<I: Iterator> Pile for I {
    fn drop_one(&mut self) -> bool {
        self.next().is_some()
    }
}

/// A decoder's partial state (an open frame) that knows how to hand its
/// parts to the trash.
pub(crate) trait Shed: Send + Sync + 'static {
    /// Moves the parts of `self` to `trash` (constant work).
    fn shed(self, trash: &mut Trash);
}

/// A list of [`Shed`] items, taken apart one per unit.
trait ShedList: Send + Sync {
    /// Sheds one item; `false` when none was left.
    fn shed_one(&mut self, trash: &mut Trash) -> bool;
}

impl<T: Shed> ShedList for Vec<T> {
    fn shed_one(&mut self, trash: &mut Trash) -> bool {
        match self.pop() {
            Some(item) => {
                item.shed(trash);
                true
            }
            None => false,
        }
    }
}

/// Garbage waiting to be freed. Each unit of [`work`](Trash::work) frees
/// one node (its own allocations, not its children's), so the work of
/// freeing a message is spread over polls like the work of reading it.
#[derive(Default)]
pub(crate) struct Trash {
    values3: Vec<Vec<amf3::Value>>,
    members3: Vec<Vec<(Arc<str>, amf3::Value)>>,
    entries3: Vec<Vec<(amf3::Value, amf3::Value)>>,
    parts3: Vec<Vec<amf3::ExternalPart>>,
    traits: Vec<Arc<amf3::Traits>>,
    trait_lists: Vec<Vec<Arc<amf3::Traits>>>,
    values0: Vec<Vec<amf0::Value>>,
    members0: Vec<Vec<(String, amf0::Value)>>,
    piles: Vec<Box<dyn Pile + Send + Sync>>,
    loose3: Vec<amf3::Value>,
    loose0: Vec<amf0::Value>,
    lists: Vec<Box<dyn ShedList>>,
    /// Units of work done (test hook).
    #[cfg(test)]
    pub(crate) freed: usize,
}

impl Trash {
    /// Whether nothing is left to free.
    pub(crate) fn is_empty(&self) -> bool {
        self.values3.is_empty()
            && self.members3.is_empty()
            && self.entries3.is_empty()
            && self.parts3.is_empty()
            && self.traits.is_empty()
            && self.trait_lists.is_empty()
            && self.values0.is_empty()
            && self.members0.is_empty()
            && self.piles.is_empty()
            && self.loose3.is_empty()
            && self.loose0.is_empty()
            && self.lists.is_empty()
    }

    /// Frees up to `units` nodes; `true` when nothing is left.
    pub(crate) fn work(&mut self, mut units: usize) -> bool {
        while units > 0 {
            units -= 1;
            #[cfg(test)]
            {
                self.freed += 1;
            }
            if let Some(mut list) = self.lists.pop() {
                if list.shed_one(self) {
                    self.lists.push(list);
                }
            } else if let Some(v) = self.loose3.pop() {
                self.shed3(v);
            } else if let Some(v) = self.loose0.pop() {
                self.shed0(v);
            } else if let Some(list) = self.values3.last_mut() {
                match list.pop() {
                    Some(v) => self.shed3(v),
                    None => drop(self.values3.pop()),
                }
            } else if let Some(list) = self.members3.last_mut() {
                match list.pop() {
                    Some((_, v)) => self.shed3(v),
                    None => drop(self.members3.pop()),
                }
            } else if let Some(list) = self.entries3.last_mut() {
                match list.pop() {
                    Some((k, v)) => {
                        self.shed3(k);
                        self.shed3(v);
                    }
                    None => drop(self.entries3.pop()),
                }
            } else if let Some(list) = self.parts3.last_mut() {
                match list.pop() {
                    Some(amf3::ExternalPart::Value(v)) => self.shed3(v),
                    Some(amf3::ExternalPart::Bytes(_)) => {}
                    None => drop(self.parts3.pop()),
                }
            } else if let Some(t) = self.traits.pop() {
                self.traits_arc(t);
            } else if let Some(list) = self.trait_lists.last_mut() {
                match list.pop() {
                    Some(t) => self.traits_arc(t),
                    None => drop(self.trait_lists.pop()),
                }
            } else if let Some(list) = self.values0.last_mut() {
                match list.pop() {
                    Some(v) => self.shed0(v),
                    None => drop(self.values0.pop()),
                }
            } else if let Some(list) = self.members0.last_mut() {
                match list.pop() {
                    Some((_, v)) => self.shed0(v),
                    None => drop(self.members0.pop()),
                }
            } else if let Some(pile) = self.piles.last_mut() {
                if !pile.drop_one() {
                    self.piles.pop();
                }
            } else {
                return true;
            }
        }
        self.is_empty()
    }

    /// Queues the elements of `items` (each dropped as one unit).
    pub(crate) fn pile<T: Send + Sync + 'static>(&mut self, items: Vec<T>) {
        if !items.is_empty() {
            self.piles.push(Box::new(items.into_iter()));
        }
    }

    /// Queues the entries of a map (each dropped as one unit).
    pub(crate) fn map<K, V>(&mut self, map: crate::collections::Map<K, V>)
    where
        K: Send + Sync + 'static,
        V: Send + Sync + 'static,
    {
        if !map.is_empty() {
            self.piles.push(Box::new(map.into_iter()));
        }
    }

    /// Queues a decoder's open frames in constant time; they are taken
    /// apart one per unit.
    pub(crate) fn frames<T: Shed>(&mut self, frames: Vec<T>) {
        if !frames.is_empty() {
            self.lists.push(Box::new(frames));
        }
    }

    /// Queues the traits; their member names are freed one by one when
    /// these are the last references.
    pub(crate) fn traits(&mut self, traits: Vec<Arc<amf3::Traits>>) {
        self.trait_lists.push(traits);
    }

    fn traits_arc(&mut self, t: Arc<amf3::Traits>) {
        if let Ok(t) = Arc::try_unwrap(t) {
            self.pile(t.sealed_names);
        }
    }

    /// Queues an AMF 3 value.
    pub(crate) fn value3(&mut self, v: amf3::Value) {
        self.loose3.push(v);
    }

    /// Queues an AMF 0 value.
    pub(crate) fn value0(&mut self, v: amf0::Value) {
        self.loose0.push(v);
    }

    /// Queues the children of an AMF 3 object and drops the rest of it.
    pub(crate) fn object3(&mut self, mut o: amf3::Object) {
        self.values3.push(core::mem::take(&mut o.sealed));
        self.members3.push(core::mem::take(&mut o.dynamic));
        if let Some(parts) = o.external.take() {
            self.parts3.push(parts);
        }
        self.traits.push(o.traits.clone());
        // `o` now holds one of two references to its traits.
    }

    /// Takes a value's children (one unit: the vectors move, not their
    /// elements).
    fn shed3(&mut self, v: amf3::Value) {
        match v {
            amf3::Value::Array(mut a) => {
                self.values3.push(core::mem::take(&mut a.dense));
                self.members3.push(core::mem::take(&mut a.associative));
            }
            amf3::Value::Object(o) => self.object3(o),
            amf3::Value::VectorObject(mut v) => {
                self.values3.push(core::mem::take(&mut v.items));
            }
            amf3::Value::Dictionary(mut d) => {
                self.entries3.push(core::mem::take(&mut d.entries));
            }
            leaf => drop(leaf),
        }
    }

    fn shed0(&mut self, v: amf0::Value) {
        match v {
            amf0::Value::Object(mut o) => {
                self.members0.push(core::mem::take(&mut o.properties));
            }
            amf0::Value::EcmaArray(mut a) => {
                self.members0.push(core::mem::take(&mut a.properties));
            }
            amf0::Value::StrictArray(mut a) => {
                self.values0.push(core::mem::take(&mut a.values));
            }
            amf0::Value::AvmPlus(v) => self.value3(*v),
            leaf => drop(leaf),
        }
    }
}
