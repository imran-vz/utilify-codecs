//! Reading the JSON encoding (Avro 1.12 specification, "JSON Encoding"):
//! JSON text to [`Datum`]s of a schema.
//!
//! The text is parsed by the crate's strict JSON reader (exact number
//! tokens: `long`s keep 64 bits), then converted against the schema with an
//! explicit stack.

use crate::datum::Datum;
use crate::decode::DEFAULT_MAX_DEPTH;
use crate::error::Error;
use crate::jsontext::{JObject, JStr, Json, Member};
use crate::number::exact_integer;
use crate::prelude::*;
use crate::schema::{DefaultError, Schema, Type, TypeId};

/// The default limit on JSON text read from a stream
/// ([`JsonReadOptions::max_input_len`]): 64 MiB.
pub const DEFAULT_MAX_INPUT_LEN: usize = 64 << 20;

/// Options for reading the JSON encoding. [`JsonReadOptions::SPEC`] (the
/// default) accepts exactly the specification's encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct JsonReadOptions {
    pub(crate) max_depth: usize,
    pub(crate) max_input_len: usize,
    pub(crate) max_zero_size_items: u64,
    pub(crate) missing_fields_use_defaults: bool,
    pub(crate) ignore_unknown_fields: bool,
}

impl Default for JsonReadOptions {
    fn default() -> Self {
        JsonReadOptions::SPEC
    }
}

impl JsonReadOptions {
    /// Every record field present, no other members, the default limits.
    pub const SPEC: JsonReadOptions = JsonReadOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        max_input_len: DEFAULT_MAX_INPUT_LEN,
        max_zero_size_items: 1 << 20,
        missing_fields_use_defaults: false,
        ignore_unknown_fields: false,
    };

    /// Maximum value nesting depth (records, arrays, maps and unions each
    /// count one level; default [`DEFAULT_MAX_DEPTH`]). The JSON text may
    /// nest twice as deep (a union is an object around its value).
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Maximum bytes read by [`from_json_reader`] (default
    /// [`DEFAULT_MAX_INPUT_LEN`]); exceeding it is
    /// [`Error::LimitExceeded`]. (Text given as a `&str` is already in
    /// memory and is not limited.)
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn max_input_len(mut self, bytes: usize) -> Self {
        self.max_input_len = bytes;
        self
    }

    /// Maximum values filled in from record defaults
    /// ([`JsonReadOptions::missing_fields_use_defaults`]), which take no
    /// input (default 2^20).
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn max_zero_size_items(mut self, n: u64) -> Self {
        self.max_zero_size_items = n;
        self
    }

    /// Fill a record field missing from the JSON object with the field's
    /// default (an error without one). The JSON encoding writes every
    /// field; this relaxes that for hand-written input.
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn missing_fields_use_defaults(mut self, yes: bool) -> Self {
        self.missing_fields_use_defaults = yes;
        self
    }

    /// Ignore object members that are not fields of the record (an error
    /// by default).
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn ignore_unknown_fields(mut self, yes: bool) -> Self {
        self.ignore_unknown_fields = yes;
        self
    }
}

/// Reads one value of `schema`'s root type from its JSON encoding
/// (§ JSON Encoding), with [`JsonReadOptions::SPEC`].
///
/// ```
/// use utilify_avro::{from_json, to_json, Datum, Schema};
///
/// let s = Schema::parse(r#"["null","long",{"type":"fixed","name":"F","size":2}]"#)?;
/// assert_eq!(from_json(&s, r#"{"long": 9223372036854775807}"#)?, Datum::Union(1, Box::new(Datum::Long(i64::MAX))));
/// let d = from_json(&s, r#"{"F": "\u0000ÿ"}"#)?;
/// assert_eq!(d, Datum::Union(2, Box::new(Datum::Fixed(vec![0, 255]))));
/// assert_eq!(to_json(&s, &d)?, r#"{"F":"\u0000ÿ"}"#);
/// # Ok::<(), utilify_avro::Error>(())
/// ```
///
/// # Cost
///
/// As [`from_json_with`].
pub fn from_json(schema: &Schema, text: &str) -> Result<Datum, Error> {
    from_json_with(schema, schema.root(), text, &JsonReadOptions::SPEC)
}

/// Reads one value of type `ty` from its JSON encoding. The text must be
/// exactly one JSON value (RFC 8259), with optional whitespace around it.
///
/// What the encoding is (§ JSON Encoding): `null`, booleans, numbers for
/// `int`, `long` (exact, 64 bits), `float` and `double`; strings for
/// `string`, enum symbols, and `bytes` / `fixed` as code points
/// U+0000–U+00FF (one per byte; `fixed` of exactly its size); arrays;
/// objects for maps and records; a union value as `null` for its `null`
/// branch, else an object with one member whose name is the branch's type
/// name (the fullname for named types).
///
/// # Cost
///
/// Time and memory linear in the text (the JSON is parsed into a tree,
/// then converted), plus the defaults filled in with
/// [`JsonReadOptions::missing_fields_use_defaults`] (counted against
/// [`JsonReadOptions::max_zero_size_items`]). Nesting is limited by
/// [`JsonReadOptions::max_depth`]; nothing recurses.
pub fn from_json_with(
    schema: &Schema,
    ty: TypeId,
    text: &str,
    options: &JsonReadOptions,
) -> Result<Datum, Error> {
    let json = crate::jsontext::parse(text, json_depth(options)).map_err(Error::from_syntax)?;
    let mut budget = 0u64;
    Converter {
        schema,
        text,
        options,
        budget: &mut budget,
    }
    .run(ty, &json, 0)
}

/// Converts an already built JSON tree (from another library's value).
#[cfg(feature = "serde_json")]
pub(crate) fn from_json_tree(
    schema: &Schema,
    ty: TypeId,
    json: &Json,
    options: &JsonReadOptions,
) -> Result<Datum, Error> {
    let mut budget = 0u64;
    Converter {
        schema,
        text: "",
        options,
        budget: &mut budget,
    }
    .run(ty, json, 0)
}

/// Reads a JSON-encoded value from bytes (which must be UTF-8).
///
/// # Cost
///
/// UTF-8 validation, then as [`from_json_with`].
pub fn from_json_slice(
    schema: &Schema,
    ty: TypeId,
    input: &[u8],
    options: &JsonReadOptions,
) -> Result<Datum, Error> {
    let text = core::str::from_utf8(input).map_err(|e| Error::Json {
        offset: e.valid_up_to(),
        line: 0,
        column: 0,
        message: "the JSON text is not valid UTF-8".into(),
    })?;
    from_json_with(schema, ty, text, options)
}

/// Reads a JSON-encoded value from a reader, reading at most
/// [`JsonReadOptions::max_input_len`] bytes.
///
/// # Cost
///
/// Memory: the text (at most the limit) and its tree; then as
/// [`from_json_with`].
#[cfg(feature = "std")]
pub fn from_json_reader<R: std::io::Read>(
    schema: &Schema,
    ty: TypeId,
    reader: R,
    options: &JsonReadOptions,
) -> Result<Datum, Error> {
    use std::io::Read;
    let mut buf = Vec::new();
    reader
        .take((options.max_input_len as u64).saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() > options.max_input_len {
        return Err(Error::LimitExceeded {
            offset: options.max_input_len,
            block: None,
            message: format!(
                "the JSON text is longer than {} bytes",
                options.max_input_len
            ),
        });
    }
    from_json_slice(schema, ty, &buf, options)
}

/// Reads consecutive JSON-encoded values of `schema`'s root type separated
/// by whitespace (JSON Lines, or concatenated JSON), one at a time.
///
/// ```
/// use utilify_avro::{json_values, Datum, JsonReadOptions, Schema};
///
/// let s = Schema::parse(r#""int""#)?;
/// let v: Result<Vec<Datum>, _> = json_values(&s, "1\n2\n 3", &JsonReadOptions::SPEC).collect();
/// assert_eq!(v?, [Datum::Int(1), Datum::Int(2), Datum::Int(3)]);
/// # Ok::<(), utilify_avro::Error>(())
/// ```
///
/// # Cost
///
/// Each value as [`from_json_with`]; memory one value at a time. The
/// zero-size budget is shared by all values.
pub fn json_values<'a>(
    schema: &'a Schema,
    text: &'a str,
    options: &'a JsonReadOptions,
) -> JsonValues<'a> {
    JsonValues {
        schema,
        text,
        options,
        at: 0,
        budget: 0,
        done: false,
    }
}

/// The iterator of [`json_values`].
#[derive(Debug)]
pub struct JsonValues<'a> {
    schema: &'a Schema,
    text: &'a str,
    options: &'a JsonReadOptions,
    at: usize,
    budget: u64,
    done: bool,
}

impl Iterator for JsonValues<'_> {
    type Item = Result<Datum, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let r = match crate::jsontext::parse_next(self.text, self.at, json_depth(self.options)) {
            Err(e) => Err(Error::from_syntax(e)),
            Ok(None) => {
                self.done = true;
                return None;
            }
            Ok(Some((json, next))) => {
                let start = self.at;
                self.at = next;
                Converter {
                    schema: self.schema,
                    text: self.text,
                    options: self.options,
                    budget: &mut self.budget,
                }
                .run(self.schema.root(), &json, start)
            }
        };
        if r.is_err() {
            self.done = true;
        }
        Some(r)
    }
}

fn json_depth(o: &JsonReadOptions) -> usize {
    o.max_depth.saturating_mul(2).saturating_add(1)
}

struct Converter<'a, 'b> {
    schema: &'a Schema,
    text: &'a str,
    options: &'a JsonReadOptions,
    budget: &'b mut u64,
}

enum Frame<'j> {
    Array(TypeId, core::slice::Iter<'j, Json>, Vec<Datum>, usize),
    Map(
        TypeId,
        core::slice::Iter<'j, Member>,
        Vec<(String, Datum)>,
        String,
    ),
    Record {
        ty: TypeId,
        o: &'j JObject,
        next: usize,
        out: Vec<Datum>,
        at: usize,
    },
    Union(u32),
}

/// Code points U+0000–U+00FF as bytes.
fn code_point_bytes(s: &JStr) -> Option<Vec<u8>> {
    if s.lossy {
        return None;
    }
    s.s.chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect()
}

impl Converter<'_, '_> {
    fn err(&self, at: usize, m: impl Into<String>) -> Error {
        Error::json(self.text, at, m)
    }

    /// The branch of union `branches` that a JSON union value names.
    fn branch(&self, branches: &[TypeId], key: &str) -> Option<usize> {
        branches.iter().position(|&b| {
            let t = self.schema.get(b);
            match t.name() {
                Some(n) => {
                    n.fullname_len() == key.len()
                        && (n.namespace().is_empty() && n.name() == key
                            || key
                                .strip_prefix(n.namespace())
                                .and_then(|k| k.strip_prefix('.'))
                                == Some(n.name()))
                }
                // The null branch is written as plain `null`, never wrapped.
                None => !matches!(t, Type::Null) && t.type_name() == key,
            }
        })
    }

    fn run(&mut self, root: TypeId, json: &Json, base: usize) -> Result<Datum, Error> {
        let schema = self.schema;
        let mut stack: Vec<Frame<'_>> = Vec::new();
        // The type, the JSON value, and the offset of the nearest enclosing
        // value whose position is known (for messages).
        let mut next: Option<(TypeId, &Json, usize)> = Some((root, json, base));
        loop {
            let mut done: Option<Datum> = None;
            if let Some((ty, v, at)) = next.take() {
                let t = schema.get(ty);
                let expected = |c: &Self| {
                    c.err(
                        at,
                        format!(
                            "expected the JSON encoding of {}, found {}",
                            t.type_name(),
                            v.kind_name()
                        ),
                    )
                };
                let frame = match (t, v) {
                    (Type::Null, Json::Null) => {
                        done = Some(Datum::Null);
                        None
                    }
                    (Type::Boolean, Json::Bool(b)) => {
                        done = Some(Datum::Boolean(*b));
                        None
                    }
                    (Type::Int, Json::Number(n)) => {
                        let x = exact_integer(n, i32::MIN.into(), i32::MAX.into())
                            .ok_or_else(|| self.err(at, "not an int (32-bit integer)"))?;
                        done = Some(Datum::Int(x as i32));
                        None
                    }
                    (Type::Long, Json::Number(n)) => {
                        let x = exact_integer(n, i64::MIN, i64::MAX)
                            .ok_or_else(|| self.err(at, "not a long (64-bit integer)"))?;
                        done = Some(Datum::Long(x));
                        None
                    }
                    (Type::Float, Json::Number(n)) => {
                        done = Some(Datum::Float(
                            n.parse().map_err(|_| self.err(at, "invalid number"))?,
                        ));
                        None
                    }
                    (Type::Double, Json::Number(n)) => {
                        done = Some(Datum::Double(
                            n.parse().map_err(|_| self.err(at, "invalid number"))?,
                        ));
                        None
                    }
                    (Type::Bytes, Json::String(s)) => {
                        let b = code_point_bytes(s).ok_or_else(|| {
                            self.err(at, "bytes must be code points U+0000 to U+00FF")
                        })?;
                        done = Some(Datum::Bytes(b));
                        None
                    }
                    (Type::Fixed(f), Json::String(s)) => {
                        let b = code_point_bytes(s).ok_or_else(|| {
                            self.err(at, "fixed must be code points U+0000 to U+00FF")
                        })?;
                        if b.len() != f.size {
                            return Err(self.err(
                                at,
                                format!("fixed of {} bytes, expected {}", b.len(), f.size),
                            ));
                        }
                        done = Some(Datum::Fixed(b));
                        None
                    }
                    (Type::String, Json::String(s)) => {
                        if s.lossy {
                            return Err(self.err(at, "a string with a lone surrogate escape"));
                        }
                        done = Some(Datum::String(s.s.clone()));
                        None
                    }
                    (Type::Enum(_), Json::String(s)) => {
                        let i = schema.enum_symbol_index(ty, &s.s).ok_or_else(|| {
                            self.err(
                                at,
                                format!(
                                    "{} is not a symbol of the enum",
                                    crate::error::excerpt(&s.s)
                                ),
                            )
                        })?;
                        done = Some(Datum::Enum(i));
                        None
                    }
                    (Type::Array(items), Json::Array(a)) => {
                        Some(Frame::Array(*items, a.iter(), Vec::new(), at))
                    }
                    (Type::Map(values), Json::Object(o)) => {
                        Some(Frame::Map(*values, o.iter(), Vec::new(), String::new()))
                    }
                    (Type::Record(_), Json::Object(o)) => {
                        if !self.options.ignore_unknown_fields {
                            for m in o.iter() {
                                if !record_has_field(schema, ty, &m.key.s) {
                                    return Err(self.err(
                                        m.span.0,
                                        format!(
                                            "{} is not a field of the record",
                                            crate::error::excerpt(&m.key.s)
                                        ),
                                    ));
                                }
                            }
                        }
                        Some(Frame::Record {
                            ty,
                            o,
                            next: 0,
                            out: Vec::new(),
                            at,
                        })
                    }
                    (Type::Union(branches), Json::Null) => {
                        // A union is a nesting level, as in the binary decoder.
                        if stack.len() >= self.options.max_depth {
                            return Err(Error::DepthLimitExceeded {
                                offset: at,
                                block: None,
                            });
                        }
                        let i = branches
                            .iter()
                            .position(|&b| matches!(schema.get(b), Type::Null))
                            .ok_or_else(|| self.err(at, "the union has no null branch"))?;
                        done = Some(Datum::Union(i as u32, Box::new(Datum::Null)));
                        None
                    }
                    (Type::Union(branches), Json::Object(o)) if o.len() == 1 => {
                        let m = &o.members[0];
                        let i = self.branch(branches, &m.key.s).ok_or_else(|| {
                            self.err(
                                at,
                                format!(
                                    "{} is not a branch of the union",
                                    crate::error::excerpt(&m.key.s)
                                ),
                            )
                        })?;
                        next = Some((branches[i], &m.value, m.span.0));
                        Some(Frame::Union(i as u32))
                    }
                    (Type::Union(_), _) => {
                        return Err(self.err(
                            at,
                            "a union value is null or an object with one member naming the branch",
                        ));
                    }
                    _ => return Err(expected(self)),
                };
                if let Some(f) = frame {
                    if stack.len() >= self.options.max_depth {
                        return Err(Error::DepthLimitExceeded {
                            offset: at,
                            block: None,
                        });
                    }
                    stack.push(f);
                }
                if next.is_some() {
                    continue;
                }
            }
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(done.unwrap_or_default());
                };
                if let Some(d) = done.take() {
                    match top {
                        Frame::Array(_, _, out, _) => out.push(d),
                        Frame::Record { out, .. } => out.push(d),
                        Frame::Map(_, _, out, key) => out.push((core::mem::take(key), d)),
                        Frame::Union(i) => {
                            let i = *i;
                            stack.pop();
                            done = Some(Datum::Union(i, Box::new(d)));
                            continue;
                        }
                    }
                }
                match top {
                    Frame::Array(items, it, out, at) => match it.next() {
                        Some(x) => {
                            next = Some((*items, x, *at));
                            break;
                        }
                        None => {
                            done = Some(Datum::Array(core::mem::take(out)));
                            stack.pop();
                        }
                    },
                    Frame::Map(values, it, out, key) => match it.next() {
                        Some(m) => {
                            if m.key.lossy {
                                return Err(
                                    self.err(m.span.0, "a map key with a lone surrogate escape")
                                );
                            }
                            *key = m.key.s.clone();
                            next = Some((*values, &m.value, m.span.0));
                            break;
                        }
                        None => {
                            done = Some(Datum::Map(core::mem::take(out)));
                            stack.pop();
                        }
                    },
                    Frame::Record {
                        ty,
                        o,
                        next: i,
                        out,
                        at,
                    } => {
                        let Type::Record(r) = schema.get(*ty) else {
                            return Err(self.err(*at, "internal JSON reader error"));
                        };
                        match r.fields.get(*i) {
                            Some(f) => {
                                let fi = *i;
                                *i += 1;
                                match o.member(&f.name) {
                                    Some(m) => {
                                        next = Some((f.ty, &m.value, m.span.0));
                                        break;
                                    }
                                    None => {
                                        let rec = *ty;
                                        let at = *at;
                                        let depth = stack.len();
                                        let d = self.missing(rec, fi, &f.name, at, depth)?;
                                        done = Some(d);
                                    }
                                }
                            }
                            None => {
                                done = Some(Datum::Record(core::mem::take(out)));
                                stack.pop();
                            }
                        }
                    }
                    Frame::Union(_) => break,
                }
            }
        }
    }

    /// The value of a record field missing from the JSON object.
    fn missing(
        &mut self,
        rec: TypeId,
        field: usize,
        name: &str,
        at: usize,
        depth: usize,
    ) -> Result<Datum, Error> {
        let none = || {
            self.err(
                at,
                format!(
                    "the record's field {} is missing",
                    crate::error::excerpt(name)
                ),
            )
        };
        if !self.options.missing_fields_use_defaults {
            return Err(none());
        }
        // The default's values are charged as they are built, and it may
        // nest only as deep as the levels left below the record.
        let left = self
            .options
            .max_zero_size_items
            .saturating_sub(*self.budget);
        let room = self.options.max_depth.saturating_sub(depth);
        let r = match self.schema.field_default_bounded(rec, field, left, room) {
            Some(r) => r,
            None => return Err(none()),
        };
        match r {
            Ok((d, used)) => {
                *self.budget = self.budget.saturating_add(used);
                Ok(d)
            }
            Err(DefaultError::TooManyValues) => Err(Error::LimitExceeded {
                offset: at,
                block: None,
                message: "too many values from record defaults".into(),
            }),
            Err(DefaultError::TooDeep) => Err(Error::DepthLimitExceeded {
                offset: at,
                block: None,
            }),
            Err(DefaultError::Schema(e)) => Err(Error::Schema(e)),
        }
    }
}

fn record_has_field(schema: &Schema, rec: TypeId, name: &str) -> bool {
    schema.field_index(rec, name).is_some()
}
