//! Parsing Canonical Form and the 64-bit Rabin fingerprint (Avro 1.12
//! specification, "Parsing Canonical Form for Schemas", "Schema
//! Fingerprints").

use crate::prelude::*;
type HashSet<K> = Set<K>;

use crate::error::SchemaError;
use crate::schema::{Schema, Type, TypeId};

/// `EMPTY` from the specification's `fingerprint64` pseudo-code.
const EMPTY: u64 = 0xc15d_213a_a4d7_a795;

const fn fp_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut i = 0;
    while i < 256 {
        let mut fp = i as u64;
        let mut j = 0;
        while j < 8 {
            fp = (fp >> 1) ^ (EMPTY & (fp & 1).wrapping_neg());
            j += 1;
        }
        table[i] = fp;
        i += 1;
    }
    table
}

static FP_TABLE: [u64; 256] = fp_table();

/// The CRC-64-AVRO (Rabin) fingerprint of `bytes`, as defined by the
/// specification's `fingerprint64`.
///
/// ```
/// // Vector 000 of the Avro project's schema-tests.txt.
/// assert_eq!(utilify_avro::fingerprint64(b"\"null\"") as i64, 7195948357588979594);
/// ```
///
/// # Cost
///
/// Linear in `bytes`; no allocation.
pub fn fingerprint64(bytes: &[u8]) -> u64 {
    fingerprint_update(EMPTY, bytes)
}

fn fingerprint_update(mut fp: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        fp = (fp >> 8) ^ FP_TABLE[((fp ^ u64::from(b)) & 0xff) as usize];
    }
    fp
}

/// Receives canonical-form bytes, within a length limit.
struct Sink<'a> {
    len: usize,
    limit: usize,
    write: &'a mut dyn FnMut(&str),
}

impl Sink<'_> {
    /// Measures `s` against the limit before passing it on.
    fn put(&mut self, s: &str) -> Result<(), SchemaError> {
        match self.len.checked_add(s.len()) {
            Some(n) if n <= self.limit => {
                self.len = n;
                (self.write)(s);
                Ok(())
            }
            _ => Err(SchemaError::OutputLimitExceeded { limit: self.limit }),
        }
    }

    /// A name as a JSON string. Names, namespaces, field names and enum
    /// symbols are validated as `[A-Za-z_][A-Za-z0-9_]*` (dot-separated),
    /// so they need no escaping.
    fn quoted(&mut self, s: &str) -> Result<(), SchemaError> {
        self.put("\"")?;
        self.put(s)?;
        self.put("\"")
    }
}

impl Schema {
    /// The schema's Parsing Canonical Form: `[PRIMITIVES]`, `[FULLNAMES]`,
    /// `[STRIP]`, `[ORDER]`, `[STRINGS]`, `[INTEGERS]` and `[WHITESPACE]`. Named types
    /// are written in full at their first occurrence and by fullname after.
    ///
    /// # Cost
    ///
    /// `[FULLNAMES]` repeats a type's whole fullname at every reference, so
    /// the form can be much larger than the schema (references × fullname
    /// length). Its length is measured first, without building it; beyond
    /// [`SchemaOptions::max_canonical_len`](crate::SchemaOptions::max_canonical_len)
    /// (default 16 MiB) this is [`SchemaError::OutputLimitExceeded`]. Time
    /// is linear in the output, which is at most that limit.
    pub fn canonical_form(&self) -> Result<String, SchemaError> {
        let len = self.emit_canonical(&mut |_| {})?;
        let mut out = String::with_capacity(len);
        self.emit_canonical(&mut |s| out.push_str(s))?;
        Ok(out)
    }

    /// The 64-bit Rabin fingerprint (CRC-64-AVRO) of the Parsing Canonical
    /// Form (§ Schema Fingerprints).
    ///
    /// # Cost
    ///
    /// The canonical form is streamed into the hash, never built, within the
    /// same limit as [`Schema::canonical_form`]. With the `std` feature the
    /// result is computed once per schema and cached, so later calls (and
    /// [`decode_single_object`](crate::decode_single_object)) cost nothing;
    /// without it, each call recomputes it.
    pub fn fingerprint64(&self) -> Result<u64, SchemaError> {
        #[cfg(feature = "std")]
        {
            self.fingerprint
                .get_or_init(|| self.compute_fingerprint64())
                .clone()
        }
        #[cfg(not(feature = "std"))]
        {
            self.compute_fingerprint64()
        }
    }

    fn compute_fingerprint64(&self) -> Result<u64, SchemaError> {
        let mut fp = EMPTY;
        self.emit_canonical(&mut |s| fp = fingerprint_update(fp, s.as_bytes()))?;
        Ok(fp)
    }

    /// The MD5 fingerprint (RFC 1321) of the Parsing Canonical Form
    /// (§ Schema Fingerprints), with the `md5` feature.
    ///
    /// # Cost
    ///
    /// The canonical form is streamed into the hash, never built, within
    /// the limit of [`Schema::canonical_form`]; time linear in the form.
    #[cfg(feature = "md5")]
    #[cfg_attr(docsrs, doc(cfg(feature = "md5")))]
    pub fn fingerprint_md5(&self) -> Result<[u8; 16], SchemaError> {
        use md5::Digest;
        let mut h = md5::Md5::new();
        self.emit_canonical(&mut |s| h.update(s.as_bytes()))?;
        Ok(h.finalize().into())
    }

    /// The SHA-256 fingerprint (FIPS 180-4) of the Parsing Canonical Form
    /// (§ Schema Fingerprints), with the `sha256` feature.
    ///
    /// # Cost
    ///
    /// As [`Schema::fingerprint_md5`].
    #[cfg(feature = "sha256")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sha256")))]
    pub fn fingerprint_sha256(&self) -> Result<[u8; 32], SchemaError> {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        self.emit_canonical(&mut |s| h.update(s.as_bytes()))?;
        Ok(h.finalize().into())
    }

    /// Emits the canonical form piece by piece, returning its length.
    fn emit_canonical(&self, write: &mut dyn FnMut(&str)) -> Result<usize, SchemaError> {
        let mut sink = Sink {
            len: 0,
            limit: self.max_canonical_len,
            write,
        };
        let mut seen = HashSet::new();
        self.write_canonical(self.root, &mut sink, &mut seen)?;
        Ok(sink.len)
    }

    /// Writes a fullname as namespace, `.`, name (never built as one
    /// string).
    fn fullname(out: &mut Sink<'_>, n: &crate::schema::Name) -> Result<(), SchemaError> {
        out.put("\"")?;
        if !n.namespace().is_empty() {
            out.put(n.namespace())?;
            out.put(".")?;
        }
        out.put(n.name())?;
        out.put("\"")
    }

    fn write_name_or_seen(
        &self,
        id: TypeId,
        out: &mut Sink<'_>,
        seen: &mut HashSet<TypeId>,
    ) -> Result<bool, SchemaError> {
        if let Some(n) = self.get(id).name() {
            if seen.contains(&id) {
                Self::fullname(out, n)?;
                return Ok(true);
            }
            out.put("{\"name\":")?;
            Self::fullname(out, n)?;
            out.put(",\"type\":")?;
            // Recorded after its output was accepted: the set stays
            // proportional to the output.
            seen.insert(id);
        } else {
            out.put("{\"type\":")?;
        }
        Ok(false)
    }

    /// Writes the canonical form of `root` with an explicit stack of
    /// frames, each scheduling one child at a time (a schema can nest as
    /// deeply as its depth limit allows, and records and unions can be
    /// wide): memory is proportional to the nesting depth.
    fn write_canonical(
        &self,
        root: TypeId,
        out: &mut Sink<'_>,
        seen: &mut HashSet<TypeId>,
    ) -> Result<(), SchemaError> {
        enum Frame {
            /// Fields of record `.0` from index `.1`.
            Record(TypeId, usize),
            /// Branches of union `.0` from index `.1`.
            Union(TypeId, usize),
            /// Text to write after the current child.
            Close(&'static str),
        }
        let mut stack: Vec<Frame> = Vec::new();
        let mut next = Some(root);
        loop {
            if let Some(id) = next.take() {
                let t = self.get(id);
                match t {
                    Type::Null
                    | Type::Boolean
                    | Type::Int
                    | Type::Long
                    | Type::Float
                    | Type::Double
                    | Type::Bytes
                    | Type::String => out.quoted(t.type_name())?,
                    Type::Array(items) => {
                        out.put("{\"type\":\"array\",\"items\":")?;
                        stack.push(Frame::Close("}"));
                        next = Some(*items);
                        continue;
                    }
                    Type::Map(values) => {
                        out.put("{\"type\":\"map\",\"values\":")?;
                        stack.push(Frame::Close("}"));
                        next = Some(*values);
                        continue;
                    }
                    Type::Union(_) => {
                        out.put("[")?;
                        stack.push(Frame::Union(id, 0));
                    }
                    Type::Record(_) => {
                        if !self.write_name_or_seen(id, out, seen)? {
                            out.put("\"record\",\"fields\":[")?;
                            stack.push(Frame::Record(id, 0));
                        }
                    }
                    Type::Enum(e) => {
                        if !self.write_name_or_seen(id, out, seen)? {
                            out.put("\"enum\",\"symbols\":[")?;
                            for (i, s) in e.symbols.iter().enumerate() {
                                if i > 0 {
                                    out.put(",")?;
                                }
                                out.quoted(s)?;
                            }
                            out.put("]}")?;
                        }
                    }
                    Type::Fixed(f) => {
                        if !self.write_name_or_seen(id, out, seen)? {
                            out.put("\"fixed\",\"size\":")?;
                            out.put(&f.size.to_string())?;
                            out.put("}")?;
                        }
                    }
                }
            }
            // Ask the top frame for its next child.
            let Some(top) = stack.last_mut() else {
                return Ok(());
            };
            match top {
                Frame::Close(text) => {
                    let text = *text;
                    stack.pop();
                    out.put(text)?;
                }
                Frame::Union(id, i) => {
                    let Type::Union(branches) = self.get(*id) else {
                        return Ok(());
                    };
                    match branches.get(*i) {
                        Some(&b) => {
                            if *i > 0 {
                                out.put(",")?;
                            }
                            *i += 1;
                            next = Some(b);
                        }
                        None => {
                            stack.pop();
                            out.put("]")?;
                        }
                    }
                }
                Frame::Record(id, i) => {
                    let Type::Record(r) = self.get(*id) else {
                        return Ok(());
                    };
                    // Close the previous field's object.
                    if *i > 0 {
                        out.put("}")?;
                    }
                    match r.fields.get(*i) {
                        Some(f) => {
                            out.put(if *i > 0 { ",{\"name\":" } else { "{\"name\":" })?;
                            out.quoted(&f.name)?;
                            out.put(",\"type\":")?;
                            *i += 1;
                            next = Some(f.ty);
                        }
                        None => {
                            stack.pop();
                            out.put("]}")?;
                        }
                    }
                }
            }
        }
    }
}
