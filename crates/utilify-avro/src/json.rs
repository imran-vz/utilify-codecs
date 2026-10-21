//! Rendering decoded values per the Avro 1.12 specification's "JSON
//! Encoding".
//!
//! Both renderers walk the value with an explicit stack.

use crate::datum::Datum;
use crate::error::Error;
use crate::jsontext::{escaped_len, write_escaped};
use crate::prelude::*;
use crate::schema::{Name, Schema, Type, TypeId};

type HashMap<K, V> = Map<K, V>;

/// An object key: a field name, map key or type name, or a named type's
/// fullname, which is never built as one string (it is written as
/// namespace, `.`, name).
#[derive(Clone, Copy)]
pub(crate) enum Key<'a> {
    Str(&'a str),
    Name(&'a Name),
}

impl<'a> Key<'a> {
    fn of_branch(t: &'a Type) -> Key<'a> {
        match t.name() {
            Some(n) => Key::Name(n),
            None => Key::Str(t.type_name()),
        }
    }

    pub(crate) fn chars(self) -> impl Iterator<Item = char> + Clone + 'a {
        let (ns, dot, name) = match self {
            Key::Str(s) => ("", "", s),
            Key::Name(n) if n.namespace().is_empty() => ("", "", n.name()),
            Key::Name(n) => (n.namespace(), ".", n.name()),
        };
        ns.chars().chain(dot.chars()).chain(name.chars())
    }
}

/// The shortest decimal that reads back as the same `float`, in ECMAScript
/// number notation; `None` for NaN and infinities.
pub(crate) fn float_shortest(f: f32) -> Option<String> {
    if !f.is_finite() {
        return None;
    }
    let mut b = ryu_js::Buffer::new();
    Some(b.format_finite(f).to_owned())
}

/// The shortest decimal that reads back as the same double, in ECMAScript
/// number notation (`Number.prototype.toString`); `None` for NaN and
/// infinities.
pub(crate) fn double_shortest(f: f64) -> Option<String> {
    if !f.is_finite() {
        return None;
    }
    let mut b = ryu_js::Buffer::new();
    Some(b.format_finite(f).to_owned())
}

/// What a value turns into: a scalar, or a container to walk. Nothing is
/// built here: renderers build containers as their parts are charged; the
/// text writer builds none.
pub(crate) enum Start<'a> {
    /// A scalar, or a datum that does not match its type (rendered `null`).
    Leaf,
    Array {
        items: TypeId,
        iter: core::slice::Iter<'a, Datum>,
    },
    Record {
        iter: core::iter::Zip<
            core::slice::Iter<'a, crate::schema::Field>,
            core::slice::Iter<'a, Datum>,
        >,
    },
    Map {
        values: TypeId,
        entries: &'a [(String, Datum)],
    },
    Wrap {
        key: Key<'a>,
        ty: TypeId,
        inner: &'a Datum,
    },
}

pub(crate) struct Ctx<'a> {
    pub(crate) schema: &'a Schema,
}

impl<'a> Ctx<'a> {
    /// A scalar datum of the scalar type `ty`; `None` when either is not a
    /// scalar or they do not match (then [`Ctx::start`] decides).
    #[cfg(feature = "utilify-js-json")]
    pub(crate) fn scalar(&self, ty: &Type, d: &Datum) -> Option<utilify_js_json::Value> {
        use utilify_js_json::{JsString, Value};
        let bytes_code_points =
            |b: &[u8]| -> JsString { b.iter().map(|&x| u16::from(x)).collect() };
        Some(match (ty, d) {
            (Type::Null, Datum::Null) => Value::Null,
            (Type::Boolean, Datum::Boolean(b)) => Value::Bool(*b),
            (Type::Int, Datum::Int(n)) => Value::Number(f64::from(*n)),
            (Type::Long, Datum::Long(n)) => Value::Number(*n as f64),
            (Type::Float, Datum::Float(f)) => match float_shortest(*f) {
                Some(s) => Value::Number(s.parse().unwrap_or(f64::NAN)),
                None => Value::Number(f64::from(*f)),
            },
            (Type::Double, Datum::Double(f)) => Value::Number(*f),
            (Type::Bytes, Datum::Bytes(b)) => Value::String(bytes_code_points(b)),
            (Type::Fixed(f), Datum::Fixed(b)) if b.len() == f.size => {
                Value::String(bytes_code_points(b))
            }
            (Type::String, Datum::String(s)) => Value::from(s.as_str()),
            (Type::Enum(e), Datum::Enum(i)) => match e.symbols.get(*i as usize) {
                Some(s) => Value::from(s.as_str()),
                None => Value::Null,
            },
            _ => return None,
        })
    }

    /// Classifies `d` as a value of `ty` (scalars are written by the
    /// caller first).
    pub(crate) fn start(&self, ty: TypeId, d: &'a Datum) -> Start<'a> {
        let t = self.schema.get(ty);
        match (t, d) {
            (Type::Array(items), Datum::Array(v)) => Start::Array {
                items: *items,
                iter: v.iter(),
            },
            (Type::Map(values), Datum::Map(v)) => Start::Map {
                values: *values,
                entries: v,
            },
            (Type::Record(rec), Datum::Record(v)) => Start::Record {
                iter: rec.fields.iter().zip(v.iter()),
            },
            (Type::Union(branches), Datum::Union(i, inner)) => {
                let Some(&bt) = branches.get(*i as usize) else {
                    return Start::Leaf;
                };
                let bty = self.schema.get(bt);
                if matches!(bty, Type::Null) {
                    // The null branch is encoded as plain `null`.
                    return Start::Leaf;
                }
                Start::Wrap {
                    key: Key::of_branch(bty),
                    ty: bt,
                    inner,
                }
            }
            _ => Start::Leaf,
        }
    }
}

/// Renders a decoded value as compact JSON text (§ JSON Encoding), with
/// [`JsonOptions::COMPACT`].
///
/// The text is exact: longs keep all 64 bits, `float`s print as the
/// shortest decimal that reads back as the same `float`, `bytes` and `fixed`
/// are strings of code points U+0000–U+00FF, a union value is `null` or
/// `{"<branch>": value}`, and object members keep the encoding order (a
/// repeated map key keeps its first position and its last value). JSON has
/// no NaN or infinities, so non-finite floats and doubles print as `null`.
///
/// # Cost
///
/// Output at most [`DEFAULT_MAX_OUTPUT_LEN`] bytes (union keys repeat
/// fullnames and record keys repeat field names, so the text can be far
/// larger than the encoded value); time linear in the output plus the map
/// entries and key bytes traversed; see [`write_json`].
///
/// ```
/// use utilify_avro::{decode_datum, to_json, DecodeOptions, Schema};
///
/// // § JSON Encoding: ["null","string","Foo"] encodes "a" as {"string": "a"}.
/// let schema = Schema::parse(r#"[{"type":"record","name":"Foo","fields":[]}, "null", "string"]"#)?;
/// let (d, _) = decode_datum(&schema, &[0x04, 0x02, b'a'], &DecodeOptions::SPEC)?;
/// assert_eq!(to_json(&schema, &d)?, r#"{"string":"a"}"#);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn to_json(schema: &Schema, datum: &Datum) -> Result<String, Error> {
    let mut out = String::new();
    write_json(
        &mut out,
        schema,
        schema.root(),
        datum,
        &JsonOptions::COMPACT,
    )?;
    Ok(out)
}

/// The default limit on rendered output ([`JsonOptions::max_output_len`]):
/// 64 MiB.
pub const DEFAULT_MAX_OUTPUT_LEN: usize = 64 << 20;

/// Options for [`write_json`] (and `to_value` with the `utilify-js-json`
/// feature).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonOptions {
    pub(crate) indent: usize,
    pub(crate) max_output_len: usize,
}

impl Default for JsonOptions {
    fn default() -> Self {
        JsonOptions::COMPACT
    }
}

impl JsonOptions {
    /// Compact text, at most [`DEFAULT_MAX_OUTPUT_LEN`] bytes.
    pub const COMPACT: JsonOptions = JsonOptions {
        indent: 0,
        max_output_len: DEFAULT_MAX_OUTPUT_LEN,
    };

    /// Spaces per nesting level (0, the default, for compact text). When
    /// indenting, each array item and object member starts a new line and a
    /// space follows each `:`; empty arrays and objects stay `[]` and `{}`.
    ///
    /// Cost: O(1).
    pub const fn indent(mut self, spaces: usize) -> Self {
        self.indent = spaces;
        self
    }

    /// Limit on the output in bytes (default [`DEFAULT_MAX_OUTPUT_LEN`]):
    /// the text written, including keys, escapes and indentation, or for
    /// a rendered JSON value (`to_value`, `datum_to_json_value`) its
    /// estimated storage. Exceeding it is [`Error::OutputLimitExceeded`].
    ///
    /// Cost: O(1).
    pub const fn max_output_len(mut self, bytes: usize) -> Self {
        self.max_output_len = bytes;
        self
    }
}

/// Like [`to_json`] for a value of type `ty`, appending to `out`.
///
/// # Cost
///
/// Time linear in the output plus the map entries and key bytes traversed
/// (repeated keys are read but written once, so 100k entries with the same
/// key cost 100k steps for a few bytes of output). Every piece
/// (punctuation, indentation, a key, a number, an escaped string) is
/// measured exactly before it is written, and the call fails with
/// [`Error::OutputLimitExceeded`] instead of writing more than
/// `options.max_output_len` bytes; `out` is then left as it was. No JSON
/// values are built. Besides `out` (which grows by doubling, so at most a
/// few times the charged output is requested in all), memory is a stack of
/// one frame per nesting level and, for each map being written, an index
/// of its distinct keys, each charged as output before it is indexed.
pub fn write_json(
    out: &mut String,
    schema: &Schema,
    ty: TypeId,
    datum: &Datum,
    options: &JsonOptions,
) -> Result<(), Error> {
    let start = out.len();
    let mut w = TextWriter {
        cx: Ctx { schema },
        out,
        indent: options.indent,
        base: 0,
        budget: Budget {
            used: 0,
            limit: options.max_output_len,
        },
    };
    let r = w.run(ty, datum);
    if r.is_err() {
        out.truncate(start);
    }
    r
}

/// Output accounting against a limit.
pub(crate) struct Budget {
    pub(crate) used: usize,
    pub(crate) limit: usize,
}

impl Budget {
    pub(crate) fn take(&mut self, n: usize) -> Result<(), Error> {
        match self.used.checked_add(n) {
            Some(u) if u <= self.limit => {
                self.used = u;
                Ok(())
            }
            _ => Err(Error::OutputLimitExceeded { limit: self.limit }),
        }
    }
}

/// Map key -> (first, last) entry index.
type MapIndex<'a> = HashMap<&'a str, (usize, usize)>;

pub(crate) struct TextWriter<'a, 'o> {
    pub(crate) cx: Ctx<'a>,
    pub(crate) out: &'o mut String,
    pub(crate) indent: usize,
    /// Extra nesting levels for indentation (records inside a layout).
    pub(crate) base: usize,
    pub(crate) budget: Budget,
}

enum TFrame<'a> {
    Array {
        items: TypeId,
        iter: core::slice::Iter<'a, Datum>,
        first: bool,
    },
    Record {
        iter: core::iter::Zip<
            core::slice::Iter<'a, crate::schema::Field>,
            core::slice::Iter<'a, Datum>,
        >,
        first: bool,
    },
    Map {
        values: TypeId,
        entries: &'a [(String, Datum)],
        /// Next entry to look at.
        pos: usize,
        /// Entries written so far.
        written: usize,
        /// For maps with repeated keys possible: key -> (first, last)
        /// entry index.
        index: Option<MapIndex<'a>>,
    },
    Wrap,
}

impl<'a> TextWriter<'a, '_> {
    pub(crate) fn put(&mut self, s: &str) -> Result<(), Error> {
        self.budget.take(s.len())?;
        self.out.push_str(s);
        Ok(())
    }

    /// A JSON string of `chars`, measured exactly before it is written.
    fn string<I: Iterator<Item = char> + Clone>(&mut self, chars: I) -> Result<(), Error> {
        let len = chars.clone().map(escaped_len).sum::<usize>() + 2;
        self.budget.take(len)?;
        self.out.reserve(len);
        self.out.push('"');
        for c in chars {
            write_escaped(self.out, c);
        }
        self.out.push('"');
        Ok(())
    }

    pub(crate) fn newline(&mut self, depth: usize) -> Result<(), Error> {
        if self.indent > 0 {
            let n = (depth + self.base).saturating_mul(self.indent);
            self.budget.take(n.saturating_add(1))?;
            self.out.push('\n');
            self.out.extend(core::iter::repeat_n(' ', n));
        }
        Ok(())
    }

    fn key<I: Iterator<Item = char> + Clone>(&mut self, k: I) -> Result<(), Error> {
        self.string(k)?;
        self.put(self.separator())
    }

    fn separator(&self) -> &'static str {
        if self.indent > 0 { ": " } else { ":" }
    }

    /// The exact length of `"k":` as written.
    fn key_len(&self, k: &str) -> usize {
        k.chars().map(escaped_len).sum::<usize>() + 2 + self.separator().len()
    }

    /// Writes a key whose length [`TextWriter::map_index`] already charged.
    fn key_precharged(&mut self, k: &str) {
        self.out.push('"');
        for c in k.chars() {
            write_escaped(self.out, c);
        }
        self.out.push('"');
        let sep = self.separator();
        self.out.push_str(sep);
    }

    /// For a map with at least two entries: each distinct key's first and
    /// last entry (a repeated key keeps its first position and last value).
    /// Every distinct key is written exactly once, so its `"key":` is
    /// charged here, before the index grows: the index stays proportional
    /// to charged output.
    fn map_index(&mut self, entries: &'a [(String, Datum)]) -> Result<Option<MapIndex<'a>>, Error> {
        if entries.len() < 2 {
            return Ok(None);
        }
        let mut index: MapIndex<'a> = HashMap::new();
        for (i, (k, _)) in entries.iter().enumerate() {
            match index.get_mut(k.as_str()) {
                Some(e) => e.1 = i,
                None => {
                    self.budget.take(self.key_len(k))?;
                    index.insert(k.as_str(), (i, i));
                }
            }
        }
        Ok(Some(index))
    }

    /// Writes a scalar that matches its type; `false` if `d` is not one.
    fn leaf(&mut self, t: &Type, d: &Datum) -> Result<bool, Error> {
        match (t, d) {
            (Type::Null, Datum::Null) => self.put("null")?,
            (Type::Boolean, Datum::Boolean(b)) => self.put(if *b { "true" } else { "false" })?,
            (Type::Int, Datum::Int(n)) => self.put(&n.to_string())?,
            (Type::Long, Datum::Long(n)) => self.put(&n.to_string())?,
            (Type::Float, Datum::Float(f)) => match float_shortest(*f) {
                Some(s) => self.put(&s)?,
                None => self.put("null")?,
            },
            (Type::Double, Datum::Double(f)) => match double_shortest(*f) {
                Some(s) => self.put(&s)?,
                None => self.put("null")?,
            },
            (Type::Bytes, Datum::Bytes(b)) => self.string(b.iter().map(|&x| char::from(x)))?,
            (Type::Fixed(f), Datum::Fixed(b)) if b.len() == f.size => {
                self.string(b.iter().map(|&x| char::from(x)))?
            }
            (Type::String, Datum::String(s)) => self.string(s.chars())?,
            (Type::Enum(e), Datum::Enum(i)) => match e.symbols.get(*i as usize) {
                Some(s) => self.string(s.chars())?,
                None => self.put("null")?,
            },
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn run(&mut self, ty: TypeId, datum: &'a Datum) -> Result<(), Error> {
        let mut stack: Vec<TFrame<'a>> = Vec::new();
        let mut next: Option<(TypeId, &'a Datum)> = Some((ty, datum));
        loop {
            if let Some((t, d)) = next.take() {
                let tt = self.cx.schema.get(t);
                if !self.leaf(tt, d)? {
                    match self.cx.start(t, d) {
                        // Only a datum that does not match its type (or a
                        // union's null branch) is left here: it renders as
                        // null.
                        Start::Leaf => self.put("null")?,
                        Start::Array { items, iter } => {
                            self.put("[")?;
                            stack.push(TFrame::Array {
                                items,
                                iter,
                                first: true,
                            });
                        }
                        Start::Record { iter } => {
                            self.put("{")?;
                            stack.push(TFrame::Record { iter, first: true });
                        }
                        Start::Map { values, entries } => {
                            self.put("{")?;
                            let index = self.map_index(entries)?;
                            stack.push(TFrame::Map {
                                values,
                                entries,
                                pos: 0,
                                written: 0,
                                index,
                            });
                        }
                        Start::Wrap { key, ty, inner } => {
                            self.put("{")?;
                            let depth = stack.len() + 1;
                            self.newline(depth)?;
                            self.key(key.chars())?;
                            stack.push(TFrame::Wrap);
                            next = Some((ty, inner));
                            continue;
                        }
                    }
                }
            }
            let depth = stack.len();
            let Some(top) = stack.last_mut() else {
                return Ok(());
            };
            match top {
                TFrame::Array { items, iter, first } => match iter.next() {
                    Some(d) => {
                        let was_first = core::mem::replace(first, false);
                        let it = *items;
                        if !was_first {
                            self.put(",")?;
                        }
                        self.newline(depth)?;
                        next = Some((it, d));
                    }
                    None => {
                        let empty = *first;
                        stack.pop();
                        if !empty {
                            self.newline(depth - 1)?;
                        }
                        self.put("]")?;
                    }
                },
                TFrame::Record { iter, first } => match iter.next() {
                    Some((f, d)) => {
                        let was_first = core::mem::replace(first, false);
                        if !was_first {
                            self.put(",")?;
                        }
                        self.newline(depth)?;
                        self.key(f.name.chars())?;
                        next = Some((f.ty, d));
                    }
                    None => {
                        let empty = *first;
                        stack.pop();
                        if !empty {
                            self.newline(depth - 1)?;
                        }
                        self.put("}")?;
                    }
                },
                TFrame::Map {
                    values,
                    entries,
                    pos,
                    written,
                    index,
                } => {
                    // The next entry that is the first occurrence of its key.
                    let vt = *values;
                    let mut found = None;
                    while let Some((k, d)) = entries.get(*pos) {
                        let i = *pos;
                        *pos += 1;
                        match index {
                            None => {
                                found = Some((k.as_str(), d, false));
                                break;
                            }
                            Some(ix) => {
                                if let Some(&(first, last)) = ix.get(k.as_str()) {
                                    if first == i {
                                        found = Some((k.as_str(), &entries[last].1, true));
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    match found {
                        Some((k, d, charged)) => {
                            let not_first = *written > 0;
                            *written += 1;
                            if not_first {
                                self.put(",")?;
                            }
                            self.newline(depth)?;
                            if charged {
                                self.key_precharged(k);
                            } else {
                                self.key(k.chars())?;
                            }
                            next = Some((vt, d));
                        }
                        None => {
                            let empty = *written == 0;
                            stack.pop();
                            if !empty {
                                self.newline(depth - 1)?;
                            }
                            self.put("}")?;
                        }
                    }
                }
                TFrame::Wrap => {
                    stack.pop();
                    self.newline(depth - 1)?;
                    self.put("}")?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_print_as_ecmascript_numbers() {
        for (f, t) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1e21, "1e+21"),
            (1e-7, "1e-7"),
            (123456789012345680000.0, "123456789012345680000"),
            (0.1, "0.1"),
            (-1.5, "-1.5"),
            (5e-324, "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
        ] {
            assert_eq!(double_shortest(f).as_deref(), Some(t), "{f}");
        }
        assert_eq!(double_shortest(f64::NAN), None);
        assert_eq!(float_shortest(0.1f32).as_deref(), Some("0.1"));
    }
}
