//! AMF 3 encoder (iterative).

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{EncodeOptions, ExternalPart, Traits, Value};
use crate::collections::Map as HashMap;
use crate::write::Out;
use crate::{Error, ErrorKind, Result, TableKind};

/// Largest length, count or index a U29 header can carry next to its flag
/// bit (AMF 3 §1.3.2: 2^28 - 1).
const MAX_U28: usize = (1 << 28) - 1;

/// Longest string the encoder looks up for a reference (and hashes);
/// longer strings are always sent inline.
pub(crate) const MAX_INTERNED: usize = 256;

/// Tasks one resumable [`Encoding::run`] call does at most (each is bounded
/// work: a piece of a payload, one string of at most [`MAX_INTERNED`]
/// bytes hashed, one traits of at most [`MAX_SIG_NAMES`] names).
pub(crate) const TASKS_PER_RUN: usize = 256;

/// Most sealed names of traits the encoder looks up by content for a
/// reference; larger traits are only referenced when the same
/// [`Traits`] value repeats.
const MAX_SIG_NAMES: usize = 256;

/// Encodes an AMF 3 value with [`EncodeOptions::DEFAULT`].
///
/// ```
/// use utilify_amf::amf3::{encode, Value};
///
/// assert_eq!(encode(&Value::Integer(-1))?, b"\x04\xFF\xFF\xFF\xFF");
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn encode(value: &Value) -> Result<Vec<u8>> {
    encode_with(value, &EncodeOptions::DEFAULT)
}

/// Encodes an AMF 3 value.
pub fn encode_with(value: &Value, options: &EncodeOptions) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    encode_into(value, &mut out, options)?;
    Ok(out)
}

/// Encodes an AMF 3 value, appending it to `out`. The value is checked
/// before anything is appended: on error `out` is left as it was, capacity
/// included.
pub fn encode_into(value: &Value, out: &mut Vec<u8>, options: &EncodeOptions) -> Result<()> {
    // Validate (and measure) first, so a failing value leaves `out` alone,
    // capacity included.
    let mut size = crate::write::Count(0);
    Encoder::new(*options).write_value(&mut size, value)?;
    out.try_reserve(size.0)
        .map_err(|_| Error::unencodable("encoding larger than the memory available"))?;
    Encoder::new(*options).write_value(out, value)
}

/// Checks that `value` encodes, returning its size.
#[cfg_attr(not(feature = "std"), allow(dead_code))]
pub(crate) fn check(value: &Value, options: &EncodeOptions) -> Result<usize> {
    let mut size = crate::write::Count(0);
    Encoder::new(*options).write_value(&mut size, value)?;
    Ok(size.0)
}

/// Encodes `value` into `out` (already checked).
#[cfg(feature = "tokio-util")]
pub(crate) fn write_to(out: &mut Vec<u8>, value: &Value, options: &EncodeOptions) -> Result<()> {
    Encoder::new(*options).write_value(out, value)
}

/// Checks that `value` encodes in at most `limit` bytes, returning its
/// size; stops as soon as it passes the limit.
#[cfg(feature = "tokio-util")]
pub(crate) fn check_within(value: &Value, options: &EncodeOptions, limit: usize) -> Result<usize> {
    let mut size = crate::write::CountWithin { n: 0, limit };
    Encoder::new(*options).write_value(&mut size, value)?;
    Ok(size.n)
}

/// A resumable encoding of one AMF 3 value.
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
pub(crate) struct Encoding<'a> {
    encoder: Encoder<'a>,
    tasks: Vec<Task<'a>>,
}

#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
impl<'a> Encoding<'a> {
    pub(crate) fn new(value: &'a Value, options: &EncodeOptions) -> Self {
        Encoding {
            encoder: Encoder::new(*options),
            tasks: vec![Task::Value(value)],
        }
    }

    /// See [`Encoder::run`]; also pauses (returns `false`) after
    /// [`TASKS_PER_RUN`] tasks, so the work of one call is bounded however
    /// little each task writes.
    pub(crate) fn run<O: Out>(&mut self, out: &mut O, full: impl Fn(&O) -> bool) -> Result<bool> {
        let mut n = 0;
        self.encoder.run(out, &mut self.tasks, |o| {
            n += 1;
            n >= TASKS_PER_RUN || full(o)
        })
    }
}

/// The reference tables of one AMF 3 encoding context.
///
/// Strings are interned to small IDs: by the address of their bytes first
/// (values share decoded strings through [`Arc`](alloc::sync::Arc), so most
/// repeats are found without reading their content), then by content, once
/// per distinct address. The string table and the traits table are keyed
/// on those IDs, so no string's content is hashed more than once per
/// allocation however often it is referenced, directly or as a member name
/// of many traits.
pub(crate) struct Encoder<'a> {
    options: EncodeOptions,
    /// Intern IDs by string address and length.
    ids_by_addr: HashMap<StrKey, usize>,
    /// Intern IDs by a hash of string content (short strings only), with
    /// the string to confirm a match; a collision just means no match.
    ids_by_content: HashMap<u64, (usize, &'a str)>,
    /// String-table index of each interned string sent so far.
    strings: HashMap<usize, u32>,
    /// Entries in the decoder's string table so far.
    string_count: u32,
    /// The next intern ID.
    next_id: usize,
    /// Traits-table indices by the address of the traits.
    traits_by_addr: HashMap<usize, u32>,
    /// Traits-table indices by content: the class name's intern ID, the
    /// flags, a hash of the sealed names' intern IDs and their count, to
    /// where those IDs start in `sig_names` (confirmed there).
    traits_by_sig: HashMap<TraitsSig, (usize, u32)>,
    /// Intern IDs of the sealed names of every traits in `traits_by_sig`.
    sig_names: Vec<usize>,
    /// Bytes of string content hashed (test hook: every content hash the
    /// encoder does goes through [`Encoder::intern`]).
    #[cfg(test)]
    pub(super) hashed_bytes: usize,
    traits_count: u32,
    /// Marker of each object-table entry, so references repeat it.
    objects: Vec<u8>,
}

/// Address and length of a string borrowed for the whole encoding: equal
/// keys mean the same bytes.
type StrKey = (usize, usize);

/// The content of a [`Traits`], with strings replaced by intern IDs and
/// the sealed names by a hash and a count (no allocation per entry, so
/// dropping the table is constant work).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct TraitsSig {
    class_name: usize,
    names_hash: u64,
    names_len: usize,
    dynamic: bool,
    externalizable: bool,
}

/// A unit of encoding work.
pub(crate) enum Task<'a> {
    Value(&'a Value),
    /// A `UTF-8-vr` string (member name, key, class name).
    Key(&'a str),
    /// Raw bytes (payloads, externalizable byte parts).
    Raw(&'a [u8]),
    I32(&'a [i32]),
    U32(&'a [u32]),
    F64(&'a [f64]),
    /// The rest of a container's children, one at a time (so opening a
    /// container allocates nothing per child).
    Values(&'a [Value]),
    Members(&'a [(Arc<str>, Value)]),
    Entries(&'a [(Value, Value)]),
    Names(&'a [Arc<str>]),
    Parts(&'a [ExternalPart]),
}

fn unencodable(reason: &'static str) -> Error {
    Error::unencodable(reason)
}

pub(crate) fn len28(len: usize, reason: &'static str) -> Result<u32> {
    if len <= MAX_U28 {
        Ok(len as u32)
    } else {
        Err(unencodable(reason))
    }
}

impl<'a> Encoder<'a> {
    pub(crate) fn new(options: EncodeOptions) -> Self {
        Encoder {
            options,
            ids_by_addr: HashMap::new(),
            ids_by_content: HashMap::new(),
            strings: HashMap::new(),
            string_count: 0,
            next_id: 0,
            traits_by_addr: HashMap::new(),
            traits_by_sig: HashMap::new(),
            sig_names: Vec::new(),
            #[cfg(test)]
            hashed_bytes: 0,
            traits_count: 0,
            objects: Vec::new(),
        }
    }

    /// Whether a lookup table with `len` entries may take another.
    fn has_room(&self, len: usize) -> bool {
        len < self.options.max_reference_entries
    }

    /// The intern ID of `s`: by address, then (for strings of at most
    /// [`MAX_INTERNED`] bytes, so hashing is constant work) by content.
    /// A longer string is only ever found again through its address; past
    /// `max_reference_entries` a new string gets a fresh ID that is not
    /// kept, so it is never matched again.
    fn intern(&mut self, s: &'a str) -> usize {
        let key = (s.as_ptr() as usize, s.len());
        if let Some(&id) = self.ids_by_addr.get(&key) {
            return id;
        }
        let mut id = None;
        let mut hash = None;
        if s.len() <= MAX_INTERNED {
            #[cfg(test)]
            {
                self.hashed_bytes += s.len();
            }
            let h = crate::collections::hash_of(s);
            if let Some(&(found, text)) = self.ids_by_content.get(&h) {
                if text == s {
                    id = Some(found);
                }
            } else {
                hash = Some(h);
            }
        }
        let id = match id {
            Some(id) => id,
            None => {
                let id = self.next_id;
                self.next_id += 1;
                // Nothing is kept past the cap: a string that does not fit
                // is sent inline every time.
                if let Some(h) = hash {
                    if self.has_room(self.ids_by_content.len()) {
                        self.ids_by_content.insert(h, (id, s));
                    }
                }
                id
            }
        };
        if self.has_room(self.ids_by_addr.len()) {
            self.ids_by_addr.insert(key, id);
        }
        id
    }

    /// `UTF-8-vr` (AMF 3 §1.3.2). A long inline string's bytes are
    /// returned for the caller to write as a [`Task::Raw`], so they can be
    /// written in pieces.
    ///
    /// Strings are found again by address (constant work); only those of
    /// at most [`MAX_INTERNED`] bytes are also matched by content, so no
    /// long string is ever hashed. A long string equal to an earlier one
    /// in another allocation goes inline, which AMF 3 §1.3.2 allows
    /// (references are an encoder's option).
    fn write_string(&mut self, out: &mut impl Out, s: &'a str) -> Result<Option<&'a [u8]>> {
        if s.is_empty() {
            out.byte(0x01)?;
            return Ok(None);
        }
        let refs = self.options.string_references;
        let id = if refs {
            let id = self.intern(s);
            if let Some(&index) = self.strings.get(&id) {
                out.u29(index << 1)?;
                return Ok(None);
            }
            Some(id)
        } else {
            None
        };
        let len = len28(s.len(), "string longer than 2^28 - 1 bytes")?;
        out.u29((len << 1) | 1)?;
        if refs && self.string_count < MAX_U28 as u32 {
            if let Some(id) = id {
                if self.has_room(self.strings.len()) {
                    self.strings.insert(id, self.string_count);
                }
            }
            self.string_count += 1;
        }
        payload(out, s.as_bytes())
    }

    /// Registers a complex value in the object table and writes its U29
    /// value header (`count << 1 | 1`).
    fn object_header(
        &mut self,
        out: &mut impl Out,
        marker: u8,
        count: usize,
        reason: &'static str,
    ) -> Result<()> {
        let count = len28(count, reason)?;
        out.byte(marker)?;
        out.u29((count << 1) | 1)?;
        self.objects.push(marker);
        Ok(())
    }

    /// Writes a traits reference, or the inline traits header with its
    /// names as [`Task::Key`]s for the caller to run next.
    fn write_traits(
        &mut self,
        out: &mut impl Out,
        traits: &'a Traits,
        children: &mut Vec<Task<'a>>,
    ) -> Result<()> {
        let mut sig = None;
        if self.options.traits_references {
            let addr = traits as *const Traits as usize;
            let index = match self.traits_by_addr.get(&addr) {
                Some(&index) => Some(index),
                None => {
                    // Looked up by content only when that is bounded work
                    // (at most `MAX_SIG_NAMES` names); otherwise by address
                    // only, and sent inline again, which §3.12 allows.
                    // (Long names are interned by address: constant work.)
                    let small = traits.sealed_names.len() <= MAX_SIG_NAMES;
                    if small {
                        let class_name = self.intern(&traits.class_name);
                        // The names' IDs go on the end of `sig_names`; kept
                        // only if this signature is registered.
                        let start = self.sig_names.len();
                        for n in &traits.sealed_names {
                            let id = self.intern(n);
                            self.sig_names.push(id);
                        }
                        let ids = &self.sig_names[start..];
                        let key = TraitsSig {
                            class_name,
                            names_hash: crate::collections::hash_of(ids),
                            names_len: ids.len(),
                            dynamic: traits.dynamic,
                            externalizable: traits.externalizable,
                        };
                        let index = match self.traits_by_sig.get(&key) {
                            Some(&(at, index))
                                if self.sig_names[at..at + key.names_len] == *ids =>
                            {
                                Some(index)
                            }
                            _ => None,
                        };
                        match index {
                            Some(index) => {
                                self.sig_names.truncate(start);
                                if self.has_room(self.traits_by_addr.len()) {
                                    self.traits_by_addr.insert(addr, index);
                                }
                            }
                            None => {
                                let free = !self.traits_by_sig.contains_key(&key)
                                    && self.has_room(self.traits_by_sig.len());
                                if free {
                                    sig = Some((addr, Some((key, start))));
                                } else {
                                    self.sig_names.truncate(start);
                                    sig = Some((addr, None));
                                }
                            }
                        }
                        index
                    } else {
                        sig = Some((addr, None));
                        None
                    }
                }
            };
            if let Some(index) = index {
                out.u29((index << 2) | 0b01)?;
                return Ok(());
            }
        }
        if traits.externalizable {
            // U29O-traits-ext (§3.12) carries only the class name.
            if !traits.sealed_names.is_empty() {
                return Err(unencodable(
                    "externalizable traits with sealed member names",
                ));
            }
            if traits.dynamic {
                return Err(unencodable("externalizable traits that are dynamic"));
            }
            out.u29(0b111)?;
        } else {
            let count = traits.sealed_names.len();
            if count > (1 << 25) - 1 {
                return Err(unencodable("more than 2^25 - 1 sealed members"));
            }
            out.u29(((count as u32) << 4) | (u32::from(traits.dynamic) << 3) | 0b011)?;
        }
        // The names follow as tasks; no traits entry is registered in
        // between, so registering now keeps the decoder's order.
        children.push(Task::Key(&traits.class_name));
        children.push(Task::Names(&traits.sealed_names));
        if let Some((addr, key)) = sig {
            if self.traits_count < (1 << 27) - 1 {
                if let Some((key, start)) = key {
                    self.traits_by_sig.insert(key, (start, self.traits_count));
                }
                if self.has_room(self.traits_by_addr.len()) {
                    self.traits_by_addr.insert(addr, self.traits_count);
                }
            }
        }
        self.traits_count += 1;
        Ok(())
    }

    /// Encodes `value` completely.
    pub(crate) fn write_value(&mut self, mut out: impl Out, value: &'a Value) -> Result<()> {
        let mut tasks = vec![Task::Value(value)];
        self.run(&mut out, &mut tasks, |_| false).map(|_| ())
    }

    /// Runs tasks until none is left (`true`) or `full(out)` says to stop
    /// (`false`; call again to continue). Each task writes a bounded
    /// amount: long payloads are written in pieces of at most
    /// [`PIECE`] bytes.
    pub(crate) fn run<O: Out>(
        &mut self,
        out: &mut O,
        tasks: &mut Vec<Task<'a>>,
        mut full: impl FnMut(&O) -> bool,
    ) -> Result<bool> {
        let mut children: Vec<Task<'a>> = Vec::new();
        while let Some(task) = tasks.pop() {
            self.step(out, task, &mut children)?;
            tasks.extend(children.drain(..).rev());
            if full(out) {
                return Ok(tasks.is_empty());
            }
        }
        Ok(true)
    }

    /// Runs one task; the tasks it creates go to `children`, in order.
    pub(crate) fn step(
        &mut self,
        out: &mut impl Out,
        task: Task<'a>,
        children: &mut Vec<Task<'a>>,
    ) -> Result<()> {
        let v = match task {
            Task::Key(k) => {
                if let Some(rest) = self.write_string(out, k)? {
                    children.push(Task::Raw(rest));
                }
                return Ok(());
            }
            Task::Raw(b) => {
                if let Some(rest) = payload(out, b)? {
                    children.push(Task::Raw(rest));
                }
                return Ok(());
            }
            Task::I32(items) => {
                let (now, rest) = items.split_at(items.len().min(PIECE / 8));
                for i in now {
                    out.put(&i.to_be_bytes())?;
                }
                if !rest.is_empty() {
                    children.push(Task::I32(rest));
                }
                return Ok(());
            }
            Task::U32(items) => {
                let (now, rest) = items.split_at(items.len().min(PIECE / 8));
                for i in now {
                    out.put(&i.to_be_bytes())?;
                }
                if !rest.is_empty() {
                    children.push(Task::U32(rest));
                }
                return Ok(());
            }
            Task::F64(items) => {
                let (now, rest) = items.split_at(items.len().min(PIECE / 8));
                for d in now {
                    out.put(&d.to_be_bytes())?;
                }
                if !rest.is_empty() {
                    children.push(Task::F64(rest));
                }
                return Ok(());
            }
            Task::Names(names) => {
                if let Some((first, rest)) = names.split_first() {
                    children.push(Task::Key(first));
                    children.push(Task::Names(rest));
                }
                return Ok(());
            }
            Task::Values(values) => {
                if let Some((first, rest)) = values.split_first() {
                    children.push(Task::Value(first));
                    children.push(Task::Values(rest));
                }
                return Ok(());
            }
            Task::Members(members) => {
                if let Some(((k, v), rest)) = members.split_first() {
                    // Checked as each member is reached (the empty name
                    // ends the list on the wire), so a long list is never
                    // scanned ahead of the encoding.
                    if k.is_empty() {
                        return Err(unencodable(
                            "empty member name (dynamic member or associative key)",
                        ));
                    }
                    children.push(Task::Key(k));
                    children.push(Task::Value(v));
                    children.push(Task::Members(rest));
                }
                return Ok(());
            }
            Task::Entries(entries) => {
                if let Some(((k, v), rest)) = entries.split_first() {
                    children.push(Task::Value(k));
                    children.push(Task::Value(v));
                    children.push(Task::Entries(rest));
                }
                return Ok(());
            }
            Task::Parts(parts) => {
                if let Some((first, rest)) = parts.split_first() {
                    children.push(match first {
                        ExternalPart::Bytes(b) => Task::Raw(b),
                        ExternalPart::Value(v) => Task::Value(v),
                    });
                    children.push(Task::Parts(rest));
                }
                return Ok(());
            }
            Task::Value(v) => v,
        };
        match v {
            Value::Undefined => out.byte(0x00)?,
            Value::Null => out.byte(0x01)?,
            Value::Boolean(b) => out.byte(if *b { 0x03 } else { 0x02 })?,
            Value::Integer(i) => {
                if !super::INTEGER_RANGE.contains(i) {
                    return Err(unencodable("AMF 3 integer outside -2^28 ..= 2^28 - 1"));
                }
                out.byte(0x04)?;
                out.u29((*i as u32) & 0x1FFF_FFFF)?;
            }
            Value::Double(d) => {
                out.byte(0x05)?;
                out.put(&d.to_be_bytes())?;
            }
            Value::String(s) => {
                out.byte(0x06)?;
                if let Some(rest) = self.write_string(out, s)? {
                    children.push(Task::Raw(rest));
                }
            }
            Value::XmlDocument(s) | Value::Xml(s) => {
                let marker = if matches!(v, Value::Xml(_)) {
                    0x0B
                } else {
                    0x07
                };
                self.object_header(out, marker, s.len(), "XML longer than 2^28 - 1 bytes")?;
                children.push(Task::Raw(s.as_bytes()));
            }
            Value::Date(ms) => {
                self.object_header(out, 0x08, 0, "")?;
                out.put(&ms.to_be_bytes())?;
            }
            Value::Array(a) => {
                self.object_header(out, 0x09, a.dense.len(), "array longer than 2^28 - 1")?;
                children.push(Task::Members(&a.associative));
                children.push(Task::Key(""));
                children.push(Task::Values(&a.dense));
            }
            Value::Object(o) => {
                let t = &o.traits;
                if o.sealed.len() != t.sealed_names.len() {
                    return Err(unencodable(
                        "number of sealed values differs from sealed member names",
                    ));
                }
                if !t.dynamic && !o.dynamic.is_empty() {
                    return Err(unencodable(
                        "dynamic members on an object whose traits are not dynamic",
                    ));
                }
                if t.externalizable != o.external.is_some() {
                    return Err(unencodable(
                        "an externalizable object needs an external body, and only it can have one",
                    ));
                }
                if t.externalizable && !o.dynamic.is_empty() {
                    // §3.12: an externalizable object is only its body;
                    // there is nowhere to put dynamic members.
                    return Err(unencodable("dynamic members on an externalizable object"));
                }
                out.byte(0x0A)?;
                self.write_traits(out, t, children)?;
                self.objects.push(0x0A);
                children.push(Task::Values(&o.sealed));
                if t.dynamic {
                    children.push(Task::Members(&o.dynamic));
                    children.push(Task::Key(""));
                }
                if let Some(parts) = &o.external {
                    children.push(Task::Parts(parts));
                }
            }
            Value::ByteArray(b) => {
                self.object_header(out, 0x0C, b.len(), "byte array longer than 2^28 - 1")?;
                children.push(Task::Raw(b));
            }
            Value::VectorInt(vec) => {
                self.object_header(out, 0x0D, vec.items.len(), "vector longer than 2^28 - 1")?;
                out.byte(u8::from(vec.fixed))?;
                children.push(Task::I32(&vec.items));
            }
            Value::VectorUint(vec) => {
                self.object_header(out, 0x0E, vec.items.len(), "vector longer than 2^28 - 1")?;
                out.byte(u8::from(vec.fixed))?;
                children.push(Task::U32(&vec.items));
            }
            Value::VectorDouble(vec) => {
                self.object_header(out, 0x0F, vec.items.len(), "vector longer than 2^28 - 1")?;
                out.byte(u8::from(vec.fixed))?;
                children.push(Task::F64(&vec.items));
            }
            Value::VectorObject(vec) => {
                self.object_header(out, 0x10, vec.items.len(), "vector longer than 2^28 - 1")?;
                out.byte(u8::from(vec.fixed))?;
                children.push(Task::Key(&vec.type_name));
                children.push(Task::Values(&vec.items));
            }
            Value::Dictionary(d) => {
                self.object_header(
                    out,
                    0x11,
                    d.entries.len(),
                    "dictionary larger than 2^28 - 1",
                )?;
                out.byte(u8::from(d.weak_keys))?;
                children.push(Task::Entries(&d.entries));
            }
            Value::Reference(index) => {
                let Some(&marker) = self.objects.get(*index as usize) else {
                    return Err(Error::new(ErrorKind::InvalidReference {
                        table: TableKind::Amf3Object,
                        index: *index,
                    }));
                };
                // A reference repeats the marker of the value it refers to.
                out.byte(marker)?;
                out.u29(index << 1)?;
            }
        }
        Ok(())
    }
}

/// Largest piece of a payload one task writes.
pub(crate) const PIECE: usize = 8 * 1024;

/// Writes `bytes` if short, else its first [`PIECE`] bytes, returning the
/// rest.
fn payload<'a>(out: &mut impl Out, bytes: &'a [u8]) -> Result<Option<&'a [u8]>> {
    if bytes.len() <= PIECE {
        out.put(bytes)?;
        return Ok(None);
    }
    let (now, rest) = bytes.split_at(PIECE);
    out.put(now)?;
    Ok(Some(rest))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use alloc::sync::Arc;

    use super::*;
    use crate::amf3::{Array, Object};

    #[test]
    fn shared_string_is_hashed_once() {
        let n = 4096;
        let s: Arc<str> = "x".repeat(n).into();
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: (0..n).map(|_| Value::String(s.clone())).collect(),
        });
        let mut enc = Encoder::new(EncodeOptions::DEFAULT);
        let mut out = Vec::new();
        enc.write_value(&mut out, &v).unwrap();
        // Longer than `MAX_INTERNED`: never hashed; every repeat is found
        // by address.
        assert_eq!(enc.hashed_bytes, 0);
        // One literal and n - 1 references.
        assert!(out.len() < n + 4 * n);
    }

    #[test]
    fn a_resumable_encoding_never_hashes_a_long_string() {
        // What an async writer's first piece does with a 1 MiB string:
        // no content hashing at all, so the work of a piece is bounded.
        let s: Arc<str> = "z".repeat(1 << 20).into();
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![Value::String(s.clone()), Value::String(s)],
        });
        let mut e = Encoding::new(&v, &EncodeOptions::DEFAULT);
        let mut out = Vec::new();
        assert!(!e.run(&mut out, |b| b.len() >= 8192).unwrap());
        assert_eq!(e.encoder.hashed_bytes, 0);
        while !e.run(&mut out, |b| b.len() >= 8192).unwrap() {}
        assert_eq!(e.encoder.hashed_bytes, 0);
        // The repeat still goes by reference.
        assert!(out.len() < (1 << 20) + 16);
    }

    #[test]
    fn large_traits_are_not_looked_up_by_content() {
        // Past `MAX_SIG_NAMES` names no signature is built (constant work
        // per traits); the same `Traits` repeated is still a reference.
        let names: Vec<Arc<str>> = (0..=MAX_SIG_NAMES)
            .map(|i| format!("n{i}").into())
            .collect();
        let traits = Arc::new(Traits {
            class_name: "C".into(),
            sealed_names: names,
            dynamic: false,
            externalizable: false,
        });
        let object = || {
            Value::Object(Object {
                traits: traits.clone(),
                sealed: vec![Value::Null; MAX_SIG_NAMES + 1],
                dynamic: Vec::new(),
                external: None,
            })
        };
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![object(), object()],
        });
        let mut enc = Encoder::new(EncodeOptions::DEFAULT);
        let mut out = Vec::new();
        enc.write_value(&mut out, &v).unwrap();
        assert!(enc.traits_by_sig.is_empty());
        assert_eq!(enc.traits_by_addr.len(), 1);
        assert_eq!(crate::amf3::decode(&out).unwrap(), v);
    }

    #[test]
    fn long_strings_are_never_hashed() {
        // Equal content in two allocations: past `MAX_INTERNED` the second
        // goes inline (no content lookup), the repeat of the first by
        // reference.
        let a: Arc<str> = "y".repeat(MAX_INTERNED + 1).into();
        let b: Arc<str> = "y".repeat(MAX_INTERNED + 1).into();
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![Value::String(a.clone()), Value::String(b), Value::String(a)],
        });
        let mut enc = Encoder::new(EncodeOptions::DEFAULT);
        let mut out = Vec::new();
        enc.write_value(&mut out, &v).unwrap();
        assert_eq!(enc.hashed_bytes, 0);
        assert_eq!(out.len(), 3 + 2 * (3 + MAX_INTERNED + 1) + 2);
        assert_eq!(&out[out.len() - 2..], b"\x06\x00");
        let back = crate::amf3::decode(&out).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn equal_strings_in_separate_allocations_still_dedup() {
        let a: Arc<str> = "abcdef".into();
        let b: Arc<str> = "abcdef".into();
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![Value::String(a.clone()), Value::String(b), Value::String(a)],
        });
        // 09 07 01, literal, ref 0, ref 0.
        assert_eq!(
            encode(&v).unwrap(),
            b"\x09\x07\x01\x06\x0Dabcdef\x06\x00\x06\x00"
        );
    }

    #[test]
    fn shared_traits_are_found_by_address() {
        let n = 2048;
        let traits = Arc::new(Traits {
            class_name: "c".repeat(n).into(),
            sealed_names: Vec::new(),
            dynamic: false,
            externalizable: false,
        });
        let object = || {
            Value::Object(Object {
                traits: traits.clone(),
                sealed: Vec::new(),
                dynamic: Vec::new(),
                external: None,
            })
        };
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: (0..n).map(|_| object()).collect(),
        });
        let mut enc = Encoder::new(EncodeOptions::DEFAULT);
        let mut out = Vec::new();
        enc.write_value(&mut out, &v).unwrap();
        // The long class name is never hashed; the traits are found by
        // address.
        assert_eq!(enc.hashed_bytes, 0);
        assert_eq!(enc.traits_by_addr.len(), 1);
    }

    #[test]
    fn distinct_traits_sharing_a_long_name_hash_it_once() {
        let n = 2048;
        let name: Arc<str> = "x".repeat(n).into();
        let mut class_bytes = 0;
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: (0..n)
                .map(|i| {
                    let class_name: Arc<str> = format!("C{i}").into();
                    class_bytes += class_name.len();
                    Value::Object(Object {
                        traits: Arc::new(Traits {
                            class_name,
                            sealed_names: vec![name.clone()],
                            dynamic: false,
                            externalizable: false,
                        }),
                        sealed: vec![Value::Null],
                        dynamic: Vec::new(),
                        external: None,
                    })
                })
                .collect(),
        });
        let mut enc = Encoder::new(EncodeOptions::DEFAULT);
        let mut out = Vec::new();
        enc.write_value(&mut out, &v).unwrap();
        // Each distinct short allocation is hashed once (every class
        // name); the long shared name never.
        assert_eq!(enc.hashed_bytes, class_bytes);
        // Distinct traits are not merged; the name is sent by reference.
        assert_eq!(enc.traits_by_sig.len(), n);
        assert!(out.len() < n + 16 * n);
    }

    #[test]
    fn equal_traits_in_separate_allocations_still_dedup() {
        let traits = || {
            Arc::new(Traits {
                class_name: "C".into(),
                sealed_names: vec!["a".into()],
                dynamic: false,
                externalizable: false,
            })
        };
        let object = |t| {
            Value::Object(Object {
                traits: t,
                sealed: vec![Value::Null],
                dynamic: Vec::new(),
                external: None,
            })
        };
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![object(traits()), object(traits())],
        });
        // The second object uses traits reference 0 (U29O-traits-ref 0b01).
        assert_eq!(
            encode(&v).unwrap(),
            b"\x09\x05\x01\x0A\x13\x03C\x03a\x01\x0A\x01\x01"
        );
    }
}
