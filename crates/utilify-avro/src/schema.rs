//! Schema declaration (Avro 1.12 specification, "Schema Declaration",
//! "Primitive Types", "Complex Types", "Names", "Aliases", "Logical Types").
//!
//! A [`Schema`] is a graph of [`Type`] nodes stored in an arena and addressed
//! by [`TypeId`]. Named types are stored once; references to them (including
//! recursive references) point at the same node.

use alloc::sync::Arc;
use core::fmt;

use crate::error::{excerpt, excerpt_chars, truncated};
use crate::prelude::*;

use crate::datum::Datum;
use crate::error::SchemaError;
use crate::jsontext::{JObject, Json, Member};
use crate::number::exact_integer;

type HashMap<K, V> = Map<K, V>;
type HashSet<K> = Set<K>;

/// Work units for entering a record, array, map or union, beyond the one
/// every value costs: building and finishing a composite costs several
/// times a scalar.
pub(crate) const WORK_COMPOSITE: u64 = 3;

/// Work units for a value that allocates (a `string`, `bytes` or `fixed`
/// value, a map key), beyond the one every value costs.
pub(crate) const WORK_ALLOC: u64 = 3;

/// The default limit on the JSON nesting depth of a schema document.
pub const DEFAULT_SCHEMA_MAX_DEPTH: usize = 128;

/// The default limit on the work of validating default values
/// ([`SchemaOptions::max_default_checks`]): 2^19 units.
pub const DEFAULT_MAX_DEFAULT_CHECKS: u64 = 1 << 19;

/// The default limit on the length of a schema's Parsing Canonical Form
/// ([`SchemaOptions::max_canonical_len`]): 16 MiB.
pub const DEFAULT_MAX_CANONICAL_LEN: usize = 16 << 20;

/// Index of a type node inside a [`Schema`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeId(pub(crate) u32);

impl TypeId {
    /// The position of the node in the schema's arena.
    ///
    /// Cost: O(1).
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The fullname of a named type (§ Names): a name and a namespace.
///
/// Namespaces are shared between the names of one schema (inherited
/// namespaces are not copied), and the fullname is never stored as one
/// string: [`Name::fullname`] builds it on request, `Display` writes it in
/// pieces.
#[derive(Clone)]
pub struct Name {
    namespace: Arc<str>,
    /// The namespace's id in its schema's [`Namespaces`].
    ns_id: u32,
    name: String,
}

impl Name {
    fn new(namespace: Arc<str>, ns_id: u32, name: String) -> Name {
        Name {
            namespace,
            ns_id,
            name,
        }
    }

    /// The fullname, e.g. `org.example.Thing` (or `Thing` in the null
    /// namespace).
    ///
    /// # Cost
    ///
    /// Builds a new string each call: O(namespace + name). Use `Display`
    /// (`write!(f, "{name}")`) to write it without building it.
    pub fn fullname(&self) -> String {
        self.to_string()
    }

    /// The fullname's characters, without building it.
    pub(crate) fn chars(&self) -> impl Iterator<Item = char> + Clone + '_ {
        let dot = if self.namespace.is_empty() { "" } else { "." };
        self.namespace
            .chars()
            .chain(dot.chars())
            .chain(self.name.chars())
    }

    /// The fullname's length in bytes. O(1).
    pub fn fullname_len(&self) -> usize {
        let dot = usize::from(!self.namespace.is_empty());
        self.namespace.len() + dot + self.name.len()
    }

    /// A bounded excerpt of the fullname for messages.
    pub(crate) fn excerpt(&self) -> String {
        excerpt_chars(self.chars(), self.fullname_len())
    }

    /// The name part, e.g. `Thing`. O(1).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The namespace, empty for the null namespace. O(1).
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.namespace.is_empty() {
            f.write_str(&self.namespace)?;
            f.write_str(".")?;
        }
        f.write_str(&self.name)
    }
}

impl PartialEq for Name {
    fn eq(&self, other: &Name) -> bool {
        self.name == other.name && self.namespace == other.namespace
    }
}

impl Eq for Name {}

impl core::hash::Hash for Name {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.namespace.hash(state);
        self.name.hash(state);
    }
}

/// Bounded: at most a short excerpt of the fullname.
impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({})", self.excerpt())
    }
}

/// The distinct namespaces of a schema, by id (0 is the null namespace).
#[derive(Debug, Clone)]
struct Namespaces {
    ids: HashMap<Arc<str>, u32>,
    strs: Vec<Arc<str>>,
}

impl Namespaces {
    fn new() -> Namespaces {
        let empty: Arc<str> = Arc::from("");
        Namespaces {
            ids: [(empty.clone(), 0)].into_iter().collect(),
            strs: vec![empty],
        }
    }

    fn intern(&mut self, ns: &str) -> u32 {
        if let Some(&id) = self.ids.get(ns) {
            return id;
        }
        let id = self.strs.len() as u32;
        let a: Arc<str> = Arc::from(ns);
        self.ids.insert(a.clone(), id);
        self.strs.push(a);
        id
    }

    fn id(&self, ns: &str) -> Option<u32> {
        self.ids.get(ns).copied()
    }

    fn get(&self, id: u32) -> Arc<str> {
        self.strs[id as usize].clone()
    }

    /// Splits a fullname into a known namespace's id and the local name.
    fn split<'a>(&self, fullname: &'a str) -> Option<(u32, &'a str)> {
        match fullname.rsplit_once('.') {
            Some(("", _)) => None,
            Some((ns, local)) => Some((self.id(ns)?, local)),
            None => Some((0, fullname)),
        }
    }
}

/// Named types (or aliases) by namespace id and local name: a lookup costs
/// the local name's length, whatever the namespace's.
#[derive(Debug, Clone, Default)]
struct NameTable {
    map: HashMap<u32, HashMap<String, TypeId>>,
}

impl NameTable {
    fn get(&self, ns: u32, local: &str) -> Option<TypeId> {
        self.map.get(&ns)?.get(local).copied()
    }

    fn insert(&mut self, ns: u32, local: &str, id: TypeId) {
        self.map.entry(ns).or_default().insert(local.to_owned(), id);
    }
}

/// Sort order of a record field (§ Records, `order`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// `"ascending"` (the default).
    #[default]
    Ascending,
    /// `"descending"`.
    Descending,
    /// `"ignore"`.
    Ignore,
}

/// A record field.
#[derive(Clone)]
pub struct Field {
    /// Field name.
    pub name: String,
    /// Field type.
    pub ty: TypeId,
    /// The default value's JSON text (validated against `ty`): exactly as
    /// written in the schema text for [`Schema::parse`], re-serialised
    /// compactly for schemas built from a JSON value. As a [`Datum`] of
    /// the field's type: [`Schema::field_default`].
    pub default_json: Option<String>,
    /// Sort order.
    pub order: Order,
    /// Alternate names.
    pub aliases: Vec<String>,
    /// Documentation.
    pub doc: Option<String>,
    /// Attributes the specification does not define for fields (`name`,
    /// `type`, `default`, `order`, `aliases`, `doc`), in document order:
    /// key and JSON text. Applications may use them as metadata.
    pub attributes: Vec<(String, String)>,
    /// The parsed default value.
    pub(crate) default: Option<Arc<Json>>,
}

impl Field {
    /// Whether the field has a default value. O(1).
    pub fn has_default(&self) -> bool {
        self.default.is_some()
    }
}

/// Bounded: the default's text is not printed in full.
impl fmt::Debug for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Field");
        d.field("name", &excerpt(&self.name))
            .field("ty", &self.ty)
            .field("order", &self.order);
        if let Some(j) = &self.default_json {
            d.field("default_json", &excerpt(j));
        }
        d.finish_non_exhaustive()
    }
}

/// A record type.
#[derive(Debug, Clone)]
pub struct Record {
    /// Fullname.
    pub name: Name,
    /// Aliases.
    pub aliases: Vec<Name>,
    /// Documentation.
    pub doc: Option<String>,
    /// Fields in declaration (= encoding) order.
    pub fields: Vec<Field>,
}

/// An enum type.
#[derive(Debug, Clone)]
pub struct Enum {
    /// Fullname.
    pub name: Name,
    /// Aliases.
    pub aliases: Vec<Name>,
    /// Documentation.
    pub doc: Option<String>,
    /// Symbols; the encoding is the index into this list.
    pub symbols: Vec<String>,
    /// Default symbol for schema resolution.
    pub default: Option<String>,
}

/// A fixed type.
#[derive(Debug, Clone)]
pub struct Fixed {
    /// Fullname.
    pub name: Name,
    /// Aliases.
    pub aliases: Vec<Name>,
    /// Documentation.
    pub doc: Option<String>,
    /// Number of bytes per value.
    pub size: usize,
}

/// A type node.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Type {
    /// `null`.
    Null,
    /// `boolean`.
    Boolean,
    /// `int` (32-bit).
    Int,
    /// `long` (64-bit).
    Long,
    /// `float` (IEEE 754 binary32).
    Float,
    /// `double` (IEEE 754 binary64).
    Double,
    /// `bytes`.
    Bytes,
    /// `string`.
    String,
    /// `record`.
    Record(Record),
    /// `enum`.
    Enum(Enum),
    /// `array` with its item type.
    Array(TypeId),
    /// `map` with its value type (keys are strings).
    Map(TypeId),
    /// A union of branch types.
    Union(Vec<TypeId>),
    /// `fixed`.
    Fixed(Fixed),
}

impl Type {
    /// The type name: `"int"`, `"record"`, `"union"`, … (also the union branch
    /// name of unnamed types in the JSON encoding).
    ///
    /// Cost: O(1).
    pub fn type_name(&self) -> &'static str {
        match self {
            Type::Null => "null",
            Type::Boolean => "boolean",
            Type::Int => "int",
            Type::Long => "long",
            Type::Float => "float",
            Type::Double => "double",
            Type::Bytes => "bytes",
            Type::String => "string",
            Type::Record(_) => "record",
            Type::Enum(_) => "enum",
            Type::Array(_) => "array",
            Type::Map(_) => "map",
            Type::Union(_) => "union",
            Type::Fixed(_) => "fixed",
        }
    }

    /// The fullname of a named type.
    ///
    /// Cost: O(1).
    pub fn name(&self) -> Option<&Name> {
        match self {
            Type::Record(r) => Some(&r.name),
            Type::Enum(e) => Some(&e.name),
            Type::Fixed(f) => Some(&f.name),
            _ => None,
        }
    }

    fn is_named_kind(&self) -> bool {
        matches!(self, Type::Record(_) | Type::Enum(_) | Type::Fixed(_))
    }
}

/// A logical type annotation (§ Logical Types). Only valid annotations are
/// recorded: the specification says an invalid one is ignored and the
/// underlying type is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogicalType {
    /// `decimal` on `bytes` or `fixed`.
    Decimal {
        /// Maximum number of digits.
        precision: u32,
        /// Digits after the decimal point.
        scale: u32,
    },
    /// `big-decimal` on `bytes`.
    BigDecimal,
    /// `uuid` on `string` or `fixed` of size 16.
    Uuid,
    /// `date` on `int`.
    Date,
    /// `time-millis` on `int`.
    TimeMillis,
    /// `time-micros` on `long`.
    TimeMicros,
    /// `timestamp-millis` on `long`.
    TimestampMillis,
    /// `timestamp-micros` on `long`.
    TimestampMicros,
    /// `timestamp-nanos` on `long`.
    TimestampNanos,
    /// `local-timestamp-millis` on `long`.
    LocalTimestampMillis,
    /// `local-timestamp-micros` on `long`.
    LocalTimestampMicros,
    /// `local-timestamp-nanos` on `long`.
    LocalTimestampNanos,
    /// `duration` on `fixed` of size 12.
    Duration,
}

/// Schema parsing options. The rules are the specification's; the only
/// setting is a resource limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaOptions {
    pub(crate) max_depth: usize,
    pub(crate) max_default_checks: u64,
    pub(crate) max_canonical_len: usize,
}

impl Default for SchemaOptions {
    fn default() -> Self {
        SchemaOptions::SPEC
    }
}

impl SchemaOptions {
    /// The specification's rules with the default depth limit.
    pub const SPEC: SchemaOptions = SchemaOptions {
        max_depth: DEFAULT_SCHEMA_MAX_DEPTH,
        max_default_checks: DEFAULT_MAX_DEFAULT_CHECKS,
        max_canonical_len: DEFAULT_MAX_CANONICAL_LEN,
    };

    /// Limit on the JSON nesting depth of the schema document (default
    /// [`DEFAULT_SCHEMA_MAX_DEPTH`]). Parsing, default validation and the
    /// canonical form do not recurse on the call stack, so a raised limit
    /// is safe on small stacks.
    ///
    /// Cost: O(1).
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Limit on the work of checking field default values against their
    /// types, for the whole schema (default [`DEFAULT_MAX_DEFAULT_CHECKS`]).
    /// Units, each charged before the work is done:
    ///
    /// - 1 per step: a JSON value checked against a type, a record field
    ///   or object member visited, or a union branch tried;
    /// - 1 per UTF-16 code unit of a `bytes` default scanned, of a `fixed`
    ///   default of the right length scanned, of an `enum` default no
    ///   longer than the enum's longest symbol (converted and looked up;
    ///   longer strings are rejected without work), and of every object
    ///   key or field name looked up;
    /// - 1 per byte of an `int` or `long` default's number text.
    ///
    /// A default that matches only a later union branch is checked once
    /// per branch tried, which nested unions can make exponential; the
    /// budget counts every attempt. Exceeding the limit is
    /// [`SchemaError::LimitExceeded`]. A unit is about 3 ns in an optimised
    /// build, so the default (2^19) bounds validation to about 1.7 ms;
    /// schemas with defaults of more than about 150,000 values need more.
    ///
    /// Cost: O(1).
    pub const fn max_default_checks(mut self, n: u64) -> Self {
        self.max_default_checks = n;
        self
    }

    /// Limit on the length in bytes of the schema's Parsing Canonical Form
    /// (default [`DEFAULT_MAX_CANONICAL_LEN`]), for
    /// [`Schema::canonical_form`] and [`Schema::fingerprint64`]: the form
    /// repeats fullnames at every reference, so it can be far longer than
    /// the schema text. Exceeding it is [`SchemaError::OutputLimitExceeded`].
    ///
    /// Cost: O(1).
    pub const fn max_canonical_len(mut self, bytes: usize) -> Self {
        self.max_canonical_len = bytes;
        self
    }
}

/// A parsed, validated Avro schema.
///
/// ```
/// use utilify_avro::{Schema, Type};
///
/// let schema = Schema::parse(r#"{
///   "type": "record", "name": "LongList", "aliases": ["LinkedLongs"],
///   "fields": [
///     {"name": "value", "type": "long"},
///     {"name": "next", "type": ["null", "LongList"]}
///   ]
/// }"#)?;
/// let Type::Record(r) = schema.get(schema.root()) else { unreachable!() };
/// assert_eq!(r.fields[1].name, "next");
/// assert_eq!(
///     schema.canonical_form()?,
///     r#"{"name":"LongList","type":"record","fields":[{"name":"value","type":"long"},{"name":"next","type":["null","LongList"]}]}"#
/// );
/// # Ok::<(), utilify_avro::SchemaError>(())
/// ```
///
/// `Debug` prints a bounded summary (counts and the root), not the schema.
#[derive(Clone)]
pub struct Schema {
    pub(crate) types: Vec<Type>,
    pub(crate) logical: Vec<Option<LogicalType>>,
    pub(crate) min_size: Vec<u64>,
    /// For records that encode in zero bytes: the number of values one
    /// decodes to (itself and everything inside); 0 for other types.
    zero_size_nodes: Vec<u64>,
    /// For records: the number of values decoded from their zero-size
    /// fields (the fields and everything inside them).
    zero_size_parts: Vec<u64>,
    /// For every zero-size type: the work units of decoding its value.
    zero_size_work: Vec<u64>,
    pub(crate) root: TypeId,
    namespaces: Namespaces,
    names: NameTable,
    /// Enum symbol -> index, per enum type.
    symbols: HashMap<TypeId, HashMap<String, u32>>,
    /// Record field index by name, per record.
    field_names: HashMap<TypeId, HashMap<String, usize>>,
    /// Per node: the `logicalType` string as written (valid or not).
    logical_names: Vec<Option<Box<str>>>,
    /// Per node: attributes the specification does not define for it.
    attributes: Vec<Vec<(String, String)>>,
    /// The schema's JSON text.
    text: Arc<str>,
    pub(crate) max_canonical_len: usize,
    max_default_checks: u64,
    max_depth: usize,
    #[cfg(feature = "std")]
    pub(crate) fingerprint: std::sync::OnceLock<Result<u64, SchemaError>>,
}

impl fmt::Debug for Schema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let root = self.get(self.root);
        let mut d = f.debug_struct("Schema");
        d.field("types", &self.types.len())
            .field("root", &self.root)
            .field("root_type", &root.type_name());
        if let Some(n) = root.name() {
            d.field("root_name", n);
        }
        d.finish_non_exhaustive()
    }
}

impl Schema {
    /// Parses a schema from JSON text with [`SchemaOptions::SPEC`].
    ///
    /// # Cost
    ///
    /// As [`Schema::parse_with`].
    pub fn parse(text: &str) -> Result<Schema, SchemaError> {
        Schema::parse_with(text, &SchemaOptions::SPEC)
    }

    /// Parses a schema from JSON text (RFC 8259; the document is parsed
    /// by the crate's own strict JSON reader, which keeps number tokens
    /// exactly).
    ///
    /// # Cost
    ///
    /// Time and memory linear in the text: names, namespaces and references
    /// are resolved through hash tables at the cost of what is written;
    /// default values are validated within
    /// [`SchemaOptions::max_default_checks`] steps; nesting is limited by
    /// [`SchemaOptions::max_depth`] and handled without recursion. The
    /// canonical form is not built ([`Schema::canonical_form`]).
    pub fn parse_with(text: &str, options: &SchemaOptions) -> Result<Schema, SchemaError> {
        let json = crate::jsontext::parse(text, options.max_depth.saturating_add(1))
            .map_err(SchemaError::from_syntax)?;
        Schema::build(&json, Some(text), options)
    }

    /// Builds a schema from a JSON tree (from a JSON value of another
    /// library); `text` is the source when there is one.
    pub(crate) fn build(
        json: &Json,
        text: Option<&str>,
        options: &SchemaOptions,
    ) -> Result<Schema, SchemaError> {
        let mut p = Parser {
            opts: options,
            types: Vec::new(),
            logical: Vec::new(),
            logical_names: Vec::new(),
            attributes: Vec::new(),
            namespaces: Namespaces::new(),
            names: NameTable::default(),
            alias_owner: NameTable::default(),
            path: String::new(),
            text,
            symbols: HashMap::new(),
        };
        let root = p.parse_type(json)?;
        let text: Arc<str> = match text {
            Some(t) => Arc::from(t),
            None => Arc::from(crate::jsontext::stringify(json)),
        };
        let mut schema = Schema {
            types: p.types,
            logical: p.logical,
            min_size: Vec::new(),
            zero_size_nodes: Vec::new(),
            zero_size_parts: Vec::new(),
            zero_size_work: Vec::new(),
            root,
            namespaces: p.namespaces,
            names: p.names,
            symbols: p.symbols,
            logical_names: p.logical_names,
            attributes: p.attributes,
            field_names: HashMap::new(),
            text,
            max_canonical_len: options.max_canonical_len,
            max_default_checks: options.max_default_checks,
            max_depth: options.max_depth,
            #[cfg(feature = "std")]
            fingerprint: std::sync::OnceLock::new(),
        };
        schema.field_names = schema
            .iter()
            .filter_map(|(id, t)| match t {
                Type::Record(r) => Some((
                    id,
                    r.fields
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (f.name.clone(), i))
                        .collect(),
                )),
                _ => None,
            })
            .collect();
        schema.validate_defaults(options)?;
        schema.compute_min_sizes();
        schema.compute_zero_size_nodes();
        Ok(schema)
    }

    /// The schema's JSON text: the text it was parsed from, or for a schema
    /// built from a JSON value, that value as compact JSON. This is what
    /// container writers store in `avro.schema` (it keeps documentation,
    /// defaults, aliases and attributes, which the canonical form drops).
    /// O(1).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The `logicalType` attribute of a node as written, also when the
    /// specification says to ignore it (unknown names, or invalid for the
    /// underlying type: [`Schema::logical_type`] is then `None`). This is
    /// the extension point for application-defined logical types. O(1).
    pub fn logical_type_name(&self, id: TypeId) -> Option<&str> {
        self.logical_names.get(id.index())?.as_deref()
    }

    /// The attributes of a schema object that the specification does not
    /// define for its type (for example `{"type": "long", "connect.name":
    /// "x"}`), in document order: key and JSON text. Type references and
    /// primitive names written as strings have none.
    /// O(1).
    pub fn attributes(&self, id: TypeId) -> &[(String, String)] {
        self.attributes.get(id.index()).map_or(&[], Vec::as_slice)
    }

    /// One attribute's JSON text (see [`Schema::attributes`]).
    /// O(number of attributes of the node).
    pub fn attribute(&self, id: TypeId, key: &str) -> Option<&str> {
        self.attributes(id)
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The default value of field `field` of record `record`, converted to
    /// the field's type (§ Records: a union default may match any branch;
    /// the first matching branch is used). `None` when the field has no
    /// default (or `record` is not a record).
    ///
    /// # Cost
    ///
    /// The conversion is done on each call, within the schema's
    /// [`SchemaOptions::max_default_checks`] budget and nesting limit
    /// (exceeding them is [`SchemaError::LimitExceeded`] or
    /// [`SchemaError::DepthLimitExceeded`], which a default that refers to
    /// its own record through missing fields can do); the value takes
    /// memory linear in the default's text.
    pub fn field_default(
        &self,
        record: TypeId,
        field: usize,
    ) -> Option<Result<Datum, SchemaError>> {
        let Type::Record(r) = self.types.get(record.index())? else {
            return None;
        };
        let f = r.fields.get(field)?;
        let d = f.default.as_ref()?;
        let path = || {
            format!(
                "/{}/{}/default",
                truncated(r.name.chars()),
                truncated(f.name.chars())
            )
        };
        let mut v = self.default_check(self.max_default_checks, self.max_depth);
        Some(v.convert(f.ty, d, &path))
    }

    /// [`Schema::field_default`] for a value being built inside another:
    /// at most `max_values` values may be created (each charged before it
    /// is built) and the default may nest at most `max_nesting` levels
    /// (records, arrays, maps and unions). Returns the value and the
    /// number of values created.
    pub(crate) fn field_default_bounded(
        &self,
        record: TypeId,
        field: usize,
        max_values: u64,
        max_nesting: usize,
    ) -> Option<Result<(Datum, u64), DefaultError>> {
        let Type::Record(r) = self.types.get(record.index())? else {
            return None;
        };
        let f = r.fields.get(field)?;
        let d = f.default.as_ref()?;
        let path = || {
            format!(
                "/{}/{}/default",
                truncated(r.name.chars()),
                truncated(f.name.chars())
            )
        };
        let mut v = self.default_check(self.max_default_checks, self.max_depth);
        v.values_left = Some(max_values);
        v.frame_limit = max_nesting;
        let r = v.convert(f.ty, d, &path);
        let used = max_values - v.values_left.unwrap_or(0);
        Some(match r {
            Ok(d) => Ok((d, used)),
            Err(_) if v.out_of_values => Err(DefaultError::TooManyValues),
            Err(_) if v.too_deep => Err(DefaultError::TooDeep),
            Err(e) => Err(DefaultError::Schema(e)),
        })
    }

    /// The top-level type. O(1).
    pub fn root(&self) -> TypeId {
        self.root
    }

    /// The node for `id`. O(1).
    ///
    /// # Panics
    ///
    /// When `id` does not belong to this schema.
    pub fn get(&self, id: TypeId) -> &Type {
        &self.types[id.index()]
    }

    /// The index of `symbol` in the enum type `id` (its binary encoding),
    /// found by hash lookup (O(symbol length)); `None` if `id` is not an
    /// enum or has no such symbol.
    pub fn enum_symbol_index(&self, id: TypeId, symbol: &str) -> Option<u32> {
        self.symbols.get(&id)?.get(symbol).copied()
    }

    /// The index of the field `name` of record `record` (by hash lookup,
    /// O(name length)); `None` if `record` is not a record or has no such
    /// field (aliases are not looked up).
    pub fn field_index(&self, record: TypeId, name: &str) -> Option<usize> {
        self.field_names.get(&record)?.get(name).copied()
    }

    /// The (valid) logical type annotation of a node. O(1).
    pub fn logical_type(&self, id: TypeId) -> Option<LogicalType> {
        self.logical.get(id.index()).copied().flatten()
    }

    /// Looks up a named type by fullname: two hash lookups, O(length of
    /// `fullname`).
    pub fn named(&self, fullname: &str) -> Option<TypeId> {
        let (ns, local) = self.namespaces.split(fullname)?;
        self.names.get(ns, local)
    }

    /// All type nodes with their ids, in creation order. O(1) per item.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (TypeId, &Type)> {
        self.types
            .iter()
            .enumerate()
            .map(|(i, t)| (TypeId(i as u32), t))
    }

    /// Number of type nodes. O(1).
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// Always false: a schema has at least its root node. O(1).
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// Minimum encoded size in bytes of a value of `id`: a lower bound,
    /// which is 0 exactly for types that always encode in zero bytes.
    pub(crate) fn min_size(&self, id: TypeId) -> u64 {
        self.min_size[id.index()]
    }

    /// Which types encode in zero bytes, exactly: `null`, `fixed` of size
    /// 0, and records whose fields all do. Records that contain themselves
    /// through zero-size fields only are included (they have no finite
    /// value). Computed as a greatest fixpoint with a worklist.
    fn zero_size_types(&self) -> Vec<bool> {
        let n = self.types.len();
        let mut zero: Vec<bool> = self
            .types
            .iter()
            .map(|t| match t {
                Type::Null | Type::Record(_) => true,
                Type::Fixed(f) => f.size == 0,
                _ => false,
            })
            .collect();
        let mut parents: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, t) in self.types.iter().enumerate() {
            if let Type::Record(r) = t {
                for f in &r.fields {
                    parents[f.ty.index()].push(i);
                }
            }
        }
        let mut work: Vec<usize> = (0..n).filter(|&i| !zero[i]).collect();
        while let Some(i) = work.pop() {
            for &p in &parents[i] {
                if zero[p] {
                    zero[p] = false;
                    work.push(p);
                }
            }
        }
        zero
    }

    fn compute_min_sizes(&mut self) {
        let n = self.types.len();
        let zero = self.zero_size_types();
        let mut sizes = vec![0u64; n];
        // Children are created after their parents, except for references
        // back to a named type; two reverse passes give a valid lower bound.
        for _ in 0..2 {
            for i in (0..n).rev() {
                let s = match &self.types[i] {
                    Type::Null => 0,
                    Type::Boolean | Type::Int | Type::Long | Type::Bytes | Type::String => 1,
                    Type::Float => 4,
                    Type::Double => 8,
                    Type::Enum(_) | Type::Array(_) | Type::Map(_) => 1,
                    Type::Fixed(f) => f.size as u64,
                    Type::Record(r) => r
                        .fields
                        .iter()
                        .fold(0u64, |a, f| a.saturating_add(sizes[f.ty.index()]))
                        .min(1 << 32),
                    Type::Union(b) => b
                        .iter()
                        .map(|t| sizes[t.index()])
                        .min()
                        .map_or(1, |m| m.saturating_add(1).min(1 << 32)),
                };
                sizes[i] = s;
            }
        }
        // The passes may underestimate (backward references); that only
        // weakens early end-of-input checks, as long as a size of 0 is
        // exact: the decoder charges zero-size values to a budget.
        for (size, &z) in sizes.iter_mut().zip(&zero) {
            if z {
                *size = 0;
            } else if *size == 0 {
                *size = 1;
            }
        }
        self.min_size = sizes;
    }

    /// For a record: the number of values its fields of zero-size types
    /// decode to (the fields and everything inside them, saturating); 0
    /// for other types.
    pub(crate) fn zero_size_part(&self, id: TypeId) -> u64 {
        self.zero_size_parts[id.index()]
    }

    /// For a type that encodes in zero bytes (`null`, `fixed` of size 0,
    /// records of such fields): the work units decoding its value costs
    /// (see [`WORK_COMPOSITE`]); 0 for other types.
    #[cfg_attr(not(feature = "tokio-util"), allow(dead_code))]
    pub(crate) fn zero_size_work(&self, id: TypeId) -> u64 {
        self.zero_size_work.get(id.index()).copied().unwrap_or(0)
    }

    /// Computes the number of values of every zero-size record with
    /// an explicit depth-first search (named types can be shared, so the
    /// counts can grow exponentially with the schema size).
    fn compute_zero_size_nodes(&mut self) {
        const UNSEEN: u8 = 0;
        const ACTIVE: u8 = 1;
        const DONE: u8 = 2;
        let n = self.types.len();
        let mut nodes = vec![0u64; n];
        // The same walk, weighted in work units.
        let mut work = vec![0u64; n];
        let leaf_work = |s: &Schema, i: usize| -> u64 {
            if s.min_size[i] != 0 {
                return 0;
            }
            match &s.types[i] {
                Type::Null => 1,
                Type::Fixed(_) => 1 + WORK_ALLOC,
                Type::Record(_) => 1 + WORK_COMPOSITE,
                _ => 1,
            }
        };
        let mut state = vec![UNSEEN; n];
        let is_zero_record = |s: &Schema, i: usize| {
            s.min_size[i] == 0 && matches!(&s.types[i], Type::Record(r) if !r.fields.is_empty())
        };
        // (record index, next field, running count, running work)
        let mut stack: Vec<(usize, usize, u64, u64)> = Vec::new();
        for start in 0..n {
            if state[start] != UNSEEN || !is_zero_record(self, start) {
                continue;
            }
            state[start] = ACTIVE;
            stack.push((start, 0, 1, 1 + WORK_COMPOSITE));
            while let Some(top) = stack.last_mut() {
                let (i, next, acc, w) = *top;
                let Type::Record(r) = &self.types[i] else {
                    stack.pop();
                    continue;
                };
                let Some(f) = r.fields.get(next) else {
                    nodes[i] = acc;
                    work[i] = w;
                    state[i] = DONE;
                    stack.pop();
                    if let Some(parent) = stack.last_mut() {
                        parent.2 = parent.2.saturating_add(acc);
                        parent.3 = parent.3.saturating_add(w);
                        parent.1 += 1;
                    }
                    continue;
                };
                let c = f.ty.index();
                if !is_zero_record(self, c) {
                    top.2 = acc.saturating_add(1);
                    top.3 = w.saturating_add(leaf_work(self, c));
                    top.1 += 1;
                } else if state[c] == DONE {
                    top.2 = acc.saturating_add(nodes[c]);
                    top.3 = w.saturating_add(work[c]);
                    top.1 += 1;
                } else if state[c] == ACTIVE {
                    // Contains itself: no finite value.
                    top.2 = u64::MAX;
                    top.3 = u64::MAX;
                    top.1 += 1;
                } else {
                    state[c] = ACTIVE;
                    stack.push((c, 0, 1, 1 + WORK_COMPOSITE));
                }
            }
        }
        // Then, for every record, the values of its zero-size fields.
        let parts = self
            .types
            .iter()
            .map(|t| match t {
                Type::Record(r) => r
                    .fields
                    .iter()
                    .filter(|f| self.min_size[f.ty.index()] == 0)
                    .fold(0u64, |a, f| a.saturating_add(nodes[f.ty.index()].max(1))),
                _ => 0,
            })
            .collect();
        for (i, w) in work.iter_mut().enumerate() {
            if *w == 0 {
                *w = leaf_work(self, i);
            }
        }
        self.zero_size_nodes = nodes;
        self.zero_size_parts = parts;
        self.zero_size_work = work;
    }

    fn default_check(&self, budget: u64, max_depth: usize) -> DefaultCheck<'_> {
        DefaultCheck {
            schema: self,
            max_depth,
            budget,
            limit: budget,
            records: Vec::new(),
            enum_max: Vec::new(),
            values_left: None,
            frame_limit: usize::MAX,
            out_of_values: false,
            too_deep: false,
        }
    }

    fn validate_defaults(&self, options: &SchemaOptions) -> Result<(), SchemaError> {
        let mut v = self.default_check(options.max_default_checks, options.max_depth);
        for (_, t) in self.iter() {
            if let Type::Record(r) = t {
                for f in &r.fields {
                    if let Some(d) = &f.default {
                        let path = || {
                            format!(
                                "/{}/{}/default",
                                truncated(r.name.chars()),
                                truncated(f.name.chars())
                            )
                        };
                        if !v.matches(f.ty, d, &path)? {
                            return Err(SchemaError::invalid(
                                &path(),
                                format!(
                                    "default value of field {} does not match its type",
                                    excerpt(&f.name)
                                ),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// For each record: its field indexes by name and its number of fields
    /// without a default.
    fn record_indexes(&self) -> Vec<Option<RecordIndex<'_>>> {
        self.types
            .iter()
            .map(|t| match t {
                Type::Record(r) => Some(RecordIndex {
                    by_name: r
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (f.name.as_str(), i))
                        .collect(),
                    required: r.fields.iter().filter(|f| f.default.is_none()).count(),
                }),
                _ => None,
            })
            .collect()
    }
}

/// Takes `n` units of default-validation work from `budget`, before the
/// work is done.
fn charge(
    budget: &mut u64,
    limit: u64,
    n: u64,
    path: &dyn Fn() -> String,
) -> Result<(), SchemaError> {
    match budget.checked_sub(n) {
        Some(left) => {
            *budget = left;
            Ok(())
        }
        None => Err(SchemaError::LimitExceeded {
            path: path(),
            message: format!("validating default values takes more than {limit} units of work"),
        }),
    }
}

struct RecordIndex<'s> {
    by_name: HashMap<&'s str, usize>,
    required: usize,
}

/// State shared by the checks of all defaults of one schema.
struct DefaultCheck<'s> {
    schema: &'s Schema,
    max_depth: usize,
    /// Work left, for the whole schema.
    budget: u64,
    limit: u64,
    records: Vec<Option<RecordIndex<'s>>>,
    /// For enums: the length of the longest symbol (other types: 0).
    enum_max: Vec<usize>,
    /// Values conversion may still create (`None`: no limit besides the
    /// work budget).
    values_left: Option<u64>,
    /// Nesting levels conversion may open.
    frame_limit: usize,
    out_of_values: bool,
    too_deep: bool,
}

/// Why a bounded default conversion failed.
pub(crate) enum DefaultError {
    Schema(SchemaError),
    TooManyValues,
    TooDeep,
}

/// Code points U+0000–U+00FF only (§ Records: `bytes` and `fixed`
/// defaults are strings whose code points are the byte values).
fn byteish(s: &crate::jsontext::JStr) -> bool {
    !s.lossy && s.s.chars().all(|c| u32::from(c) <= 0xFF)
}

impl<'s> DefaultCheck<'s> {
    fn ensure_indexes(&mut self) {
        if self.records.is_empty() {
            self.records = self.schema.record_indexes();
            self.enum_max = self
                .schema
                .types
                .iter()
                .map(|t| match t {
                    Type::Enum(e) => e.symbols.iter().map(String::len).max().unwrap_or(0),
                    _ => 0,
                })
                .collect();
        }
    }

    fn depth_limit(&self) -> usize {
        // Nesting follows the default value's JSON nesting, plus one union
        // level per JSON level.
        self.max_depth.saturating_mul(2).saturating_add(2)
    }

    /// Whether a JSON default matches a type (§ Records, table "field default
    /// values"; a union default may match any branch, as of Avro 1.12).
    ///
    /// Iterative: the value may be nested deeply (from a JSON value of
    /// another library) and unions are tried branch by branch, so this is a
    /// small search with an explicit stack, a depth limit and the
    /// schema-wide work budget. A record default is checked by walking its
    /// members or the record's fields, whichever is fewer, so `{}` for a
    /// wide record is cheap.
    fn matches(
        &mut self,
        ty: TypeId,
        v: &'s Json,
        path: &dyn Fn() -> String,
    ) -> Result<bool, SchemaError> {
        enum Step<'v> {
            Array(core::slice::Iter<'v, Json>),
            Map(core::slice::Iter<'v, Member>),
            /// Walking the record's fields from the given index.
            Fields(&'v JObject, usize),
            /// Walking the object's members, counting required fields seen.
            Members(core::slice::Iter<'v, Member>, usize),
            Union(usize),
        }
        struct Task<'v> {
            ty: TypeId,
            v: &'v Json,
            step: Step<'v>,
        }
        enum Next<'v> {
            Check(TypeId, &'v Json),
            Done(bool),
        }
        self.ensure_indexes();
        let schema = self.schema;
        let depth_limit = self.depth_limit();
        let mut stack: Vec<Task<'s>> = Vec::new();
        let mut pending = Some((ty, v));
        // The result of the last finished check (`None`: a task was just
        // started).
        let mut child: Option<bool> = None;
        loop {
            charge(&mut self.budget, self.limit, 1, path)?;
            if let Some((ty, v)) = pending.take() {
                // Work on strings and number tokens is charged per byte
                // before it is done.
                let step = match (schema.get(ty), v) {
                    (Type::Null, Json::Null) | (Type::Boolean, Json::Bool(_)) => Err(true),
                    (Type::Int | Type::Long, Json::Number(n)) => {
                        let (min, max) = if matches!(schema.get(ty), Type::Int) {
                            (i64::from(i32::MIN), i64::from(i32::MAX))
                        } else {
                            (i64::MIN, i64::MAX)
                        };
                        charge(&mut self.budget, self.limit, n.len() as u64, path)?;
                        Err(exact_integer(n, min, max).is_some())
                    }
                    (Type::Float | Type::Double, Json::Number(_)) => Err(true),
                    (Type::Bytes, Json::String(s)) => {
                        charge(&mut self.budget, self.limit, s.s.len() as u64, path)?;
                        Err(byteish(s))
                    }
                    (Type::String, Json::String(s)) => Err(!s.lossy),
                    // The length first: only a string that can have the
                    // right number of code points is scanned.
                    (Type::Fixed(f), Json::String(s)) => {
                        let n = s.s.len();
                        if n >= f.size && n <= f.size.saturating_mul(2) {
                            charge(&mut self.budget, self.limit, n as u64, path)?;
                            Err(byteish(s) && s.s.chars().count() == f.size)
                        } else {
                            Err(false)
                        }
                    }
                    // Only a string no longer than the enum's longest
                    // symbol is hashed.
                    (Type::Enum(_), Json::String(s)) => {
                        if s.s.len() > self.enum_max.get(ty.index()).copied().unwrap_or(0) {
                            Err(false)
                        } else {
                            charge(&mut self.budget, self.limit, s.s.len() as u64, path)?;
                            Err(!s.lossy && schema.enum_symbol_index(ty, &s.s).is_some())
                        }
                    }
                    (Type::Array(_), Json::Array(a)) => Ok(Step::Array(a.iter())),
                    (Type::Map(_), Json::Object(o)) => Ok(Step::Map(o.iter())),
                    (Type::Record(r), Json::Object(o)) => Ok(if o.len() < r.fields.len() {
                        Step::Members(o.iter(), 0)
                    } else {
                        Step::Fields(o, 0)
                    }),
                    (Type::Union(_), _) => Ok(Step::Union(0)),
                    _ => Err(false),
                };
                match step {
                    Err(b) => child = Some(b),
                    Ok(step) => {
                        if stack.len() >= depth_limit {
                            return Err(SchemaError::DepthLimitExceeded { path: path() });
                        }
                        stack.push(Task { ty, v, step });
                        child = None;
                        continue;
                    }
                }
            }
            let Some(top) = stack.last_mut() else {
                return Ok(child.unwrap_or(false));
            };
            let next = match (&mut top.step, schema.get(top.ty)) {
                (Step::Array(it), Type::Array(items)) => match (child, it.next()) {
                    (Some(false), _) => Next::Done(false),
                    (_, None) => Next::Done(true),
                    (_, Some(x)) => Next::Check(*items, x),
                },
                (Step::Map(it), Type::Map(values)) => match child {
                    Some(false) => Next::Done(false),
                    _ => match it.next() {
                        None => Next::Done(true),
                        Some(m) => {
                            charge(&mut self.budget, self.limit, m.key.s.len() as u64, path)?;
                            if m.key.lossy {
                                Next::Done(false)
                            } else {
                                Next::Check(*values, &m.value)
                            }
                        }
                    },
                },
                // One field per round, so each costs a unit of budget.
                (Step::Fields(o, i), Type::Record(r)) => match (child, r.fields.get(*i)) {
                    (Some(false), _) => Next::Done(false),
                    (_, None) => Next::Done(true),
                    (_, Some(f)) => {
                        *i += 1;
                        charge(&mut self.budget, self.limit, f.name.len() as u64, path)?;
                        match o.get(f.name.as_str()) {
                            Some(x) => Next::Check(f.ty, x),
                            None if f.default.is_none() => Next::Done(false),
                            None => {
                                child = None;
                                continue;
                            }
                        }
                    }
                },
                (Step::Members(it, required_seen), Type::Record(r)) => {
                    let Some(Some(index)) = self.records.get(top.ty.index()) else {
                        return Err(SchemaError::invalid(&path(), "internal validator error"));
                    };
                    match (child, it.next()) {
                        (Some(false), _) => Next::Done(false),
                        (_, None) => Next::Done(*required_seen == index.required),
                        (_, Some(m)) => {
                            charge(&mut self.budget, self.limit, m.key.s.len() as u64, path)?;
                            match index.by_name.get(m.key.s.as_str()).copied() {
                                Some(fi) => {
                                    let f = &r.fields[fi];
                                    if f.default.is_none() {
                                        *required_seen += 1;
                                    }
                                    Next::Check(f.ty, &m.value)
                                }
                                // Not a field: ignored, as in the field walk.
                                None => {
                                    child = None;
                                    continue;
                                }
                            }
                        }
                    }
                }
                (Step::Union(i), Type::Union(branches)) => match (child, branches.get(*i)) {
                    (Some(true), _) => Next::Done(true),
                    (_, None) => Next::Done(false),
                    (_, Some(&b)) => {
                        *i += 1;
                        Next::Check(b, top.v)
                    }
                },
                _ => Next::Done(false),
            };
            match next {
                Next::Check(ty, v) => pending = Some((ty, v)),
                Next::Done(b) => {
                    stack.pop();
                    child = Some(b);
                }
            }
        }
    }

    /// Converts a default (validated by [`DefaultCheck::matches`]) to a
    /// [`Datum`] of `ty`. A union takes its first matching branch; a record
    /// field missing from the default takes the field's own default. Each
    /// value built costs a unit of the budget (missing fields can expand
    /// through shared types), strings and numbers their length.
    fn convert(
        &mut self,
        ty: TypeId,
        v: &'s Json,
        path: &dyn Fn() -> String,
    ) -> Result<Datum, SchemaError> {
        enum Build<'v> {
            Array(TypeId, core::slice::Iter<'v, Json>, Vec<Datum>),
            Map(
                TypeId,
                core::slice::Iter<'v, Member>,
                Vec<(String, Datum)>,
                String,
            ),
            Record(TypeId, &'v JObject, usize, Vec<Datum>),
            Union(u32),
        }
        let schema = self.schema;
        let depth_limit = self.depth_limit();
        let mismatch = || SchemaError::invalid(&path(), "default value does not match its type");
        let mut stack: Vec<Build<'s>> = Vec::new();
        let mut pending: Option<(TypeId, &'s Json)> = Some((ty, v));
        loop {
            let mut done: Option<Datum> = None;
            if let Some((ty, v)) = pending.take() {
                charge(&mut self.budget, self.limit, 1, path)?;
                if let Some(left) = &mut self.values_left {
                    if *left == 0 {
                        self.out_of_values = true;
                        return Err(SchemaError::LimitExceeded {
                            path: path(),
                            message: "too many values".into(),
                        });
                    }
                    *left -= 1;
                }
                let t = schema.get(ty);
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
                        charge(&mut self.budget, self.limit, n.len() as u64, path)?;
                        let x = exact_integer(n, i32::MIN.into(), i32::MAX.into())
                            .ok_or_else(mismatch)?;
                        done = Some(Datum::Int(x as i32));
                        None
                    }
                    (Type::Long, Json::Number(n)) => {
                        charge(&mut self.budget, self.limit, n.len() as u64, path)?;
                        let x = exact_integer(n, i64::MIN, i64::MAX).ok_or_else(mismatch)?;
                        done = Some(Datum::Long(x));
                        None
                    }
                    (Type::Float, Json::Number(n)) => {
                        charge(&mut self.budget, self.limit, n.len() as u64, path)?;
                        done = Some(Datum::Float(n.parse().map_err(|_| mismatch())?));
                        None
                    }
                    (Type::Double, Json::Number(n)) => {
                        charge(&mut self.budget, self.limit, n.len() as u64, path)?;
                        done = Some(Datum::Double(n.parse().map_err(|_| mismatch())?));
                        None
                    }
                    (Type::Bytes | Type::Fixed(_), Json::String(s)) => {
                        charge(&mut self.budget, self.limit, s.s.len() as u64, path)?;
                        if !byteish(s) {
                            return Err(mismatch());
                        }
                        let b: Vec<u8> = s.s.chars().map(|c| c as u32 as u8).collect();
                        done = Some(match t {
                            Type::Fixed(f) if b.len() == f.size => Datum::Fixed(b),
                            Type::Fixed(_) => return Err(mismatch()),
                            _ => Datum::Bytes(b),
                        });
                        None
                    }
                    (Type::String, Json::String(s)) if !s.lossy => {
                        charge(&mut self.budget, self.limit, s.s.len() as u64, path)?;
                        done = Some(Datum::String(s.s.clone()));
                        None
                    }
                    (Type::Enum(_), Json::String(s)) => {
                        charge(&mut self.budget, self.limit, s.s.len() as u64, path)?;
                        let i = schema.enum_symbol_index(ty, &s.s).ok_or_else(mismatch)?;
                        done = Some(Datum::Enum(i));
                        None
                    }
                    (Type::Array(items), Json::Array(a)) => {
                        Some(Build::Array(*items, a.iter(), Vec::new()))
                    }
                    (Type::Map(values), Json::Object(o)) => {
                        Some(Build::Map(*values, o.iter(), Vec::new(), String::new()))
                    }
                    (Type::Record(_), Json::Object(o)) => Some(Build::Record(ty, o, 0, Vec::new())),
                    (Type::Union(branches), _) => {
                        let mut chosen = None;
                        for (i, &b) in branches.iter().enumerate() {
                            if self.matches(b, v, path)? {
                                chosen = Some((i, b));
                                break;
                            }
                        }
                        let (i, b) = chosen.ok_or_else(mismatch)?;
                        pending = Some((b, v));
                        Some(Build::Union(i as u32))
                    }
                    _ => return Err(mismatch()),
                };
                if let Some(frame) = frame {
                    if stack.len() >= self.frame_limit {
                        self.too_deep = true;
                        return Err(SchemaError::DepthLimitExceeded { path: path() });
                    }
                    if stack.len() >= depth_limit {
                        return Err(SchemaError::DepthLimitExceeded { path: path() });
                    }
                    stack.push(frame);
                    if pending.is_some() {
                        continue;
                    }
                }
            }
            // Deliver `done`, then ask the top frame for its next child.
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(done.unwrap_or_default());
                };
                if let Some(d) = done.take() {
                    match top {
                        Build::Array(_, _, out) | Build::Record(_, _, _, out) => out.push(d),
                        Build::Map(_, _, out, key) => out.push((core::mem::take(key), d)),
                        Build::Union(i) => {
                            let i = *i;
                            stack.pop();
                            done = Some(Datum::Union(i, Box::new(d)));
                            continue;
                        }
                    }
                }
                match top {
                    Build::Array(items, it, out) => match it.next() {
                        Some(x) => {
                            pending = Some((*items, x));
                            break;
                        }
                        None => {
                            done = Some(Datum::Array(core::mem::take(out)));
                            stack.pop();
                        }
                    },
                    Build::Map(values, it, out, key) => match it.next() {
                        Some(m) => {
                            charge(&mut self.budget, self.limit, m.key.s.len() as u64, path)?;
                            if m.key.lossy {
                                return Err(mismatch());
                            }
                            *key = m.key.s.clone();
                            pending = Some((*values, &m.value));
                            break;
                        }
                        None => {
                            done = Some(Datum::Map(core::mem::take(out)));
                            stack.pop();
                        }
                    },
                    Build::Record(rid, o, next, out) => {
                        let Type::Record(r) = schema.get(*rid) else {
                            return Err(mismatch());
                        };
                        match r.fields.get(*next) {
                            Some(f) => {
                                *next += 1;
                                charge(&mut self.budget, self.limit, f.name.len() as u64, path)?;
                                let x = match o.get(f.name.as_str()) {
                                    Some(x) => x,
                                    None => f.default.as_deref().ok_or_else(mismatch)?,
                                };
                                pending = Some((f.ty, x));
                                break;
                            }
                            None => {
                                done = Some(Datum::Record(core::mem::take(out)));
                                stack.pop();
                            }
                        }
                    }
                    // Its child is pending.
                    Build::Union(_) => break,
                }
            }
        }
    }
}

const PRIMITIVES: [&str; 8] = [
    "null", "boolean", "int", "long", "float", "double", "bytes", "string",
];

/// `[A-Za-z_][A-Za-z0-9_]*` (§ Names).
pub(crate) fn is_valid_name(s: &str) -> bool {
    let mut b = s.bytes();
    match b.next() {
        Some(c) if c.is_ascii_alphabetic() || c == b'_' => {}
        _ => return false,
    }
    b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn is_valid_namespace(s: &str) -> bool {
    s.is_empty() || s.split('.').all(is_valid_name)
}

/// A schema still to parse, with its enclosing namespace and JSON depth.
struct Child<'v> {
    v: &'v Json,
    /// The enclosing namespace's id.
    ns: u32,
    depth: usize,
}

enum Begin<'v> {
    Done(TypeId),
    Push(Box<Frame<'v>>, Child<'v>),
}

/// A schema whose nested schemas are being parsed. `path_len` is the length
/// of the error path at the frame's own location.
enum Frame<'v> {
    Union {
        branches: &'v [Json],
        ns: u32,
        depth: usize,
        ids: Vec<TypeId>,
        kinds: HashSet<&'static str>,
        /// Named branches (fullnames are unique, so by type).
        named: HashSet<TypeId>,
        path_len: usize,
    },
    Container {
        o: &'v JObject,
        is_array: bool,
        inner: TypeId,
        path_len: usize,
    },
    Record {
        id: TypeId,
        o: &'v JObject,
        fields_json: &'v [Json],
        ns: u32,
        depth: usize,
        fields: Vec<Field>,
        names: HashSet<String>,
        path_len: usize,
    },
}

struct Parser<'o, 't> {
    opts: &'o SchemaOptions,
    types: Vec<Type>,
    logical: Vec<Option<LogicalType>>,
    logical_names: Vec<Option<Box<str>>>,
    attributes: Vec<Vec<(String, String)>>,
    namespaces: Namespaces,
    names: NameTable,
    /// Alias -> the type that declared it.
    alias_owner: NameTable,
    path: String,
    /// The schema text, when parsing from text (for default values' text).
    text: Option<&'t str>,
    /// Enum symbol -> index, per enum.
    symbols: HashMap<TypeId, HashMap<String, u32>>,
}

fn to_string(v: &Json) -> Option<String> {
    v.as_str().map(str::to_owned)
}

/// The attributes the specification defines for some schema object.
const RESERVED: [&str; 12] = [
    "type",
    "name",
    "namespace",
    "aliases",
    "doc",
    "fields",
    "symbols",
    "default",
    "size",
    "items",
    "values",
    "logicalType",
];

/// The attributes the specification defines for a record field.
const FIELD_RESERVED: [&str; 6] = ["name", "type", "default", "order", "aliases", "doc"];

/// The JSON text of a member value: the source text when there is one.
fn member_text(text: Option<&str>, m: &Member) -> String {
    match text.and_then(|t| t.get(m.span.0..m.span.1)) {
        Some(t) if m.span.1 > m.span.0 => t.to_owned(),
        _ => crate::jsontext::stringify(&m.value),
    }
}

fn custom_attributes(text: Option<&str>, o: &JObject, reserved: &[&str]) -> Vec<(String, String)> {
    o.iter()
        .filter(|m| !reserved.contains(&m.key.s.as_str()))
        .map(|m| (m.key.s.clone(), member_text(text, m)))
        .collect()
}

impl Parser<'_, '_> {
    fn err(&self, message: impl Into<String>) -> SchemaError {
        SchemaError::invalid(&self.path, message)
    }

    fn push(&mut self, t: Type) -> Result<TypeId, SchemaError> {
        let id = u32::try_from(self.types.len()).map_err(|_| self.err("too many types"))?;
        self.types.push(t);
        self.logical.push(None);
        self.logical_names.push(None);
        self.attributes.push(Vec::new());
        Ok(TypeId(id))
    }

    fn primitive(name: &str) -> Option<Type> {
        Some(match name {
            "null" => Type::Null,
            "boolean" => Type::Boolean,
            "int" => Type::Int,
            "long" => Type::Long,
            "float" => Type::Float,
            "double" => Type::Double,
            "bytes" => Type::Bytes,
            "string" => Type::String,
            _ => return None,
        })
    }

    /// Resolves a type reference (§ Names): a dotted name is a fullname,
    /// any other is relative to the enclosing namespace. Costs the length
    /// of `name`, not of the namespace.
    fn resolve_ref(&self, name: &str, ns: u32) -> Result<TypeId, SchemaError> {
        let found = if name.contains('.') {
            self.namespaces
                .split(name)
                .and_then(|(ns, local)| self.names.get(ns, local))
        } else {
            self.names.get(ns, name)
        };
        found.ok_or_else(|| {
            let full = if name.contains('.') || ns == 0 {
                excerpt(name)
            } else {
                let space = self.namespaces.get(ns);
                let chars = space.chars().chain(".".chars()).chain(name.chars());
                excerpt_chars(chars, space.len() + 1 + name.len())
            };
            self.err(format!(
                "unknown type {} (resolved as {full})",
                excerpt(name)
            ))
        })
    }

    /// Parses a schema without recursing on the call stack: nested schemas
    /// are handled with an explicit stack of frames.
    fn parse_type<'v>(&mut self, root: &'v Json) -> Result<TypeId, SchemaError> {
        let mut stack: Vec<Frame<'v>> = Vec::new();
        let mut child = Some(Child {
            v: root,
            ns: 0,
            depth: 0,
        });
        let mut result = TypeId(0);
        loop {
            if let Some(c) = child.take() {
                match self.begin(c)? {
                    Begin::Done(id) => result = id,
                    Begin::Push(frame, next) => {
                        stack.push(*frame);
                        child = Some(next);
                        continue;
                    }
                }
            }
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(result);
                };
                match self.resume(top, result)? {
                    Some(next) => {
                        child = Some(next);
                        break;
                    }
                    None => {
                        let frame = stack
                            .pop()
                            .ok_or_else(|| self.err("internal parser error"))?;
                        result = self.finish(frame)?;
                    }
                }
            }
        }
    }

    /// Starts parsing `c`: either finished at once, or a frame waiting for
    /// its first child.
    fn begin<'v>(&mut self, c: Child<'v>) -> Result<Begin<'v>, SchemaError> {
        if c.depth > self.opts.max_depth {
            return Err(SchemaError::DepthLimitExceeded {
                path: if self.path.is_empty() {
                    "/".into()
                } else {
                    self.path.clone()
                },
            });
        }
        let path_len = self.path.len();
        match c.v {
            Json::String(s) => {
                if s.lossy {
                    return Err(self.err("type name is not valid Unicode"));
                }
                let s = s.s.as_str();
                Ok(Begin::Done(match Self::primitive(s) {
                    Some(t) => self.push(t)?,
                    None => self.resolve_ref(s, c.ns)?,
                }))
            }
            Json::Array(branches) => {
                if branches.is_empty() {
                    return Ok(Begin::Done(self.push(Type::Union(Vec::new()))?));
                }
                self.path.push_str("/0");
                let first = Child {
                    v: &branches[0],
                    ns: c.ns,
                    depth: c.depth + 1,
                };
                Ok(Begin::Push(
                    Box::new(Frame::Union {
                        branches,
                        ns: c.ns,
                        depth: c.depth,
                        ids: Vec::with_capacity(branches.len()),
                        kinds: HashSet::new(),
                        named: HashSet::new(),
                        path_len,
                    }),
                    first,
                ))
            }
            Json::Object(o) => self.begin_object(o, c.ns, c.depth, path_len),
            _ => Err(self.err("a schema must be a string, an object or an array")),
        }
    }

    fn begin_object<'v>(
        &mut self,
        o: &'v JObject,
        ns: u32,
        depth: usize,
        path_len: usize,
    ) -> Result<Begin<'v>, SchemaError> {
        let ty = match o.get("type") {
            Some(Json::String(s)) if s.lossy => {
                return Err(self.err("\"type\" is not valid Unicode"));
            }
            Some(Json::String(s)) => s.s.clone(),
            Some(_) => return Err(self.err("\"type\" must be a string")),
            None => return Err(self.err("schema object is missing \"type\"")),
        };
        let id = match ty.as_str() {
            "record" => return self.begin_record(o, ns, depth, path_len),
            "enum" => self.parse_enum(o, ns)?,
            "fixed" => self.parse_fixed(o, ns)?,
            "array" | "map" => {
                let is_array = ty == "array";
                let key = if is_array { "items" } else { "values" };
                let inner = o
                    .get(key)
                    .ok_or_else(|| self.err(format!("{ty} is missing \"{key}\"")))?;
                self.path.push('/');
                self.path.push_str(key);
                return Ok(Begin::Push(
                    Box::new(Frame::Container {
                        o,
                        is_array,
                        inner: TypeId(0),
                        path_len,
                    }),
                    Child {
                        v: inner,
                        ns,
                        depth: depth + 1,
                    },
                ));
            }
            other => match Self::primitive(other) {
                Some(t) => self.push(t)?,
                // {"type": "SomeName"} refers to a defined type; it cannot carry
                // a logical type of its own.
                None => return Ok(Begin::Done(self.resolve_ref(other, ns)?)),
            },
        };
        self.apply_logical(id, o);
        Ok(Begin::Done(id))
    }

    /// Records the logical type annotation and the custom attributes of a
    /// new node.
    fn apply_logical(&mut self, id: TypeId, o: &JObject) {
        if let Some(lt) = o.get("logicalType") {
            let l = self.logical_type(id, lt, o);
            self.logical[id.index()] = l;
            self.logical_names[id.index()] = lt.as_str().map(Box::from);
        }
        self.attributes[id.index()] = custom_attributes(self.text, o, &RESERVED);
    }

    fn begin_record<'v>(
        &mut self,
        o: &'v JObject,
        ns: u32,
        depth: usize,
        path_len: usize,
    ) -> Result<Begin<'v>, SchemaError> {
        let name = self.def_name(o, ns)?;
        let inner_ns = name.ns_id;
        let aliases = self.aliases(o, inner_ns)?;
        let doc = self.doc(o)?;
        let Some(Json::Array(fields_json)) = o.get("fields") else {
            return Err(self.err("record \"fields\" must be an array"));
        };
        let id = self.push(Type::Record(Record {
            name: name.clone(),
            aliases: aliases.clone(),
            doc,
            fields: Vec::new(),
        }))?;
        self.register(&name, &aliases, id)?;
        let mut frame = Frame::Record {
            id,
            o,
            fields_json,
            ns: inner_ns,
            depth,
            fields: Vec::with_capacity(fields_json.len()),
            names: HashSet::new(),
            path_len,
        };
        match self.next_field(&mut frame)? {
            Some(c) => Ok(Begin::Push(Box::new(frame), c)),
            None => Ok(Begin::Done(self.finish(frame)?)),
        }
    }

    /// Validates the next field of a record frame (except its type) and
    /// returns its type as the next child, or `None` after the last field.
    fn next_field<'v>(&mut self, frame: &mut Frame<'v>) -> Result<Option<Child<'v>>, SchemaError> {
        let Frame::Record {
            fields_json,
            ns,
            depth,
            fields,
            path_len,
            ..
        } = frame
        else {
            return Ok(None);
        };
        let i = fields.len();
        let Some(fj) = fields_json.get(i) else {
            return Ok(None);
        };
        self.path.truncate(*path_len);
        self.path.push_str(&format!("/fields/{i}"));
        let Json::Object(fo) = fj else {
            return Err(self.err("a field must be an object"));
        };
        let fname = fo
            .get("name")
            .and_then(to_string)
            .ok_or_else(|| self.err("field \"name\" must be a string"))?;
        if !is_valid_name(&fname) {
            return Err(self.err(format!("invalid field name {}", excerpt(&fname))));
        }
        let tj = fo
            .get("type")
            .ok_or_else(|| self.err("field is missing \"type\""))?;
        self.path.push_str("/type");
        Ok(Some(Child {
            v: tj,
            ns: *ns,
            depth: *depth + 2,
        }))
    }

    /// A child finished with `id`: returns the frame's next child, or `None`
    /// when the frame is complete.
    fn resume<'v>(
        &mut self,
        frame: &mut Frame<'v>,
        id: TypeId,
    ) -> Result<Option<Child<'v>>, SchemaError> {
        match frame {
            Frame::Union {
                branches,
                ns,
                depth,
                ids,
                kinds,
                named,
                path_len,
            } => {
                let t = &self.types[id.index()];
                let dup = match t {
                    Type::Union(_) => {
                        return Err(self.err("unions may not immediately contain other unions"));
                    }
                    _ if t.is_named_kind() => match t.name() {
                        Some(_) => !named.insert(id),
                        // Anonymous named types use their type name as branch name.
                        None => !kinds.insert(t.type_name()),
                    },
                    _ => !kinds.insert(t.type_name()),
                };
                if dup {
                    let what = t
                        .name()
                        .map_or_else(|| t.type_name().to_owned(), Name::excerpt);
                    return Err(self.err(format!("union contains more than one {what} schema")));
                }
                self.path.truncate(*path_len);
                ids.push(id);
                if ids.len() == branches.len() {
                    return Ok(None);
                }
                self.path.push_str(&format!("/{}", ids.len()));
                Ok(Some(Child {
                    v: &branches[ids.len()],
                    ns: *ns,
                    depth: *depth + 1,
                }))
            }
            Frame::Container {
                inner, path_len, ..
            } => {
                self.path.truncate(*path_len);
                *inner = id;
                Ok(None)
            }
            Frame::Record {
                fields_json,
                fields,
                names,
                ..
            } => {
                let i = fields.len();
                let Some(Json::Object(fo)) = fields_json.get(i) else {
                    return Err(self.err("internal parser error"));
                };
                // Back at /fields/i for errors about this field.
                if let Some(cut) = self.path.rfind("/type") {
                    self.path.truncate(cut);
                }
                let fname = fo.get("name").and_then(to_string).unwrap_or_default();
                let order = match fo.get("order") {
                    None => Order::Ascending,
                    Some(v) => match to_string(v).as_deref() {
                        Some("ascending") => Order::Ascending,
                        Some("descending") => Order::Descending,
                        Some("ignore") => Order::Ignore,
                        _ => {
                            return Err(self.err(
                                "field \"order\" must be \"ascending\", \"descending\" or \"ignore\"",
                            ));
                        }
                    },
                };
                let aliases = match fo.get("aliases") {
                    None => Vec::new(),
                    Some(Json::Array(a)) => a
                        .iter()
                        .map(|x| {
                            to_string(x).ok_or_else(|| {
                                self.err("field \"aliases\" must be an array of strings")
                            })
                        })
                        .collect::<Result<_, _>>()?,
                    Some(_) => {
                        return Err(self.err("field \"aliases\" must be an array of strings"));
                    }
                };
                let doc = self.doc(fo)?;
                if !names.insert(fname.clone()) {
                    return Err(self.err(format!("duplicate field name {}", excerpt(&fname))));
                }
                let default = fo.member("default");
                let default_json = default.map(|m| member_text(self.text, m));
                // The tree of the default is kept (copied out of the
                // document; the copy is linear in its size).
                let default = default.map(|m| Arc::new(copy_json(&m.value)));
                fields.push(Field {
                    name: fname,
                    ty: id,
                    default_json,
                    order,
                    aliases,
                    doc,
                    attributes: custom_attributes(self.text, fo, &FIELD_RESERVED),
                    default,
                });
                self.next_field(frame)
            }
        }
    }

    /// Builds the type of a completed frame.
    fn finish(&mut self, frame: Frame<'_>) -> Result<TypeId, SchemaError> {
        match frame {
            Frame::Union { ids, path_len, .. } => {
                self.path.truncate(path_len);
                self.push(Type::Union(ids))
            }
            Frame::Container {
                o,
                is_array,
                inner,
                path_len,
            } => {
                self.path.truncate(path_len);
                let id = self.push(if is_array {
                    Type::Array(inner)
                } else {
                    Type::Map(inner)
                })?;
                self.apply_logical(id, o);
                Ok(id)
            }
            Frame::Record {
                id,
                o,
                fields,
                names,
                path_len,
                ..
            } => {
                self.path.truncate(path_len);
                // Field aliases share the field-name scope.
                let mut seen: HashSet<&str> = HashSet::new();
                for f in &fields {
                    for a in &f.aliases {
                        if (names.contains(a) && *a != f.name) || !seen.insert(a) {
                            return Err(self.err(format!(
                                "field alias {} clashes with another field",
                                excerpt(a)
                            )));
                        }
                    }
                }
                if let Type::Record(r) = &mut self.types[id.index()] {
                    r.fields = fields;
                }
                self.apply_logical(id, o);
                Ok(id)
            }
        }
    }
    fn doc(&self, o: &JObject) -> Result<Option<String>, SchemaError> {
        match o.get("doc") {
            None => Ok(None),
            Some(Json::String(s)) => Ok(Some(s.s.clone())),
            Some(_) => Err(self.err("\"doc\" must be a string")),
        }
    }

    /// Determines the fullname of a named type definition (§ Names). A
    /// namespace written in the schema is validated and interned once; an
    /// inherited one is shared, so this costs the length of what is written
    /// here, not of the enclosing namespace.
    fn def_name(&mut self, o: &JObject, ns: u32) -> Result<Name, SchemaError> {
        let name = match o.get("name") {
            None => return Err(self.err("named type is missing \"name\"")),
            Some(v) => to_string(v).ok_or_else(|| self.err("\"name\" must be a string"))?,
        };
        let (ns_id, simple) = match name.rfind('.') {
            Some(dot) => {
                let (n, s) = (&name[..dot], &name[dot + 1..]);
                if n.is_empty() || !is_valid_namespace(n) {
                    return Err(self.err(format!("invalid name {}", excerpt(&name))));
                }
                // The namespace attribute is ignored, but must still be a string.
                if o.get("namespace").is_some_and(|v| to_string(v).is_none()) {
                    return Err(self.err("\"namespace\" must be a string"));
                }
                (self.namespaces.intern(n), s.to_owned())
            }
            None => {
                let id = match o.get("namespace") {
                    None => ns,
                    Some(v) => {
                        let n = to_string(v)
                            .ok_or_else(|| self.err("\"namespace\" must be a string"))?;
                        if !is_valid_namespace(&n) {
                            return Err(self.err(format!("invalid namespace {}", excerpt(&n))));
                        }
                        self.namespaces.intern(&n)
                    }
                };
                (id, name.clone())
            }
        };
        if !is_valid_name(&simple) {
            return Err(self.err(format!("invalid name {}", excerpt(&name))));
        }
        if PRIMITIVES.contains(&simple.as_str()) {
            return Err(self.err(format!(
                "primitive type name {simple:?} cannot be redefined"
            )));
        }
        Ok(Name::new(self.namespaces.get(ns_id), ns_id, simple))
    }

    /// The aliases of a named type (§ Aliases): a dotted alias is a
    /// fullname, any other is relative to the type's namespace.
    fn aliases(&mut self, o: &JObject, ns: u32) -> Result<Vec<Name>, SchemaError> {
        let Some(v) = o.get("aliases") else {
            return Ok(Vec::new());
        };
        let Json::Array(a) = v else {
            return Err(self.err("\"aliases\" must be an array of strings"));
        };
        let mut out = Vec::with_capacity(a.len());
        for x in a.iter() {
            let s =
                to_string(x).ok_or_else(|| self.err("\"aliases\" must be an array of strings"))?;
            let (id, local) = match s.rsplit_once('.') {
                Some((n, local)) => (self.namespaces.intern(n), local.to_owned()),
                None => (ns, s),
            };
            out.push(Name::new(self.namespaces.get(id), id, local));
        }
        Ok(out)
    }

    fn register(&mut self, name: &Name, aliases: &[Name], id: TypeId) -> Result<(), SchemaError> {
        let (ns, local) = (name.ns_id, name.name());
        if self.names.get(ns, local).is_some() || self.alias_owner.get(ns, local).is_some() {
            return Err(self.err(format!("type {} is defined more than once", name.excerpt())));
        }
        self.names.insert(ns, local, id);
        for a in aliases {
            let (ns, local) = (a.ns_id, a.name());
            let clash_name = self.names.get(ns, local).is_some_and(|o| o != id);
            let clash_alias = self.alias_owner.get(ns, local).is_some_and(|o| o != id);
            if clash_name || clash_alias {
                return Err(self.err(format!(
                    "alias {} is already used by another type",
                    a.excerpt()
                )));
            }
            self.alias_owner.insert(ns, local, id);
        }
        Ok(())
    }

    /// The non-negative integer attribute `key` of the schema object `o`:
    /// `Ok(None)` when absent, `Err` when not an integer in `0..=max`. The
    /// exact number token decides (`16.00000000000000001` is not 16).
    fn int_attr(&self, o: &JObject, key: &str, max: u64) -> Result<Option<u64>, ()> {
        match o.get(key) {
            None => Ok(None),
            Some(Json::Number(t)) => exact_integer(t, 0, max as i64)
                .map(|v| Some(v as u64))
                .ok_or(()),
            Some(_) => Err(()),
        }
    }

    fn logical_type(&self, id: TypeId, lt: &Json, o: &JObject) -> Option<LogicalType> {
        let lt = to_string(lt)?;
        let t = &self.types[id.index()];
        let int_attr = |k: &str| -> Option<Option<u32>> {
            match self.int_attr(o, k, u32::MAX.into()) {
                Ok(n) => Some(n.map(|n| n as u32)),
                Err(()) => None,
            }
        };
        Some(match (lt.as_str(), t) {
            ("decimal", Type::Bytes | Type::Fixed(_)) => {
                let precision = int_attr("precision")??;
                let scale = int_attr("scale")?.unwrap_or(0);
                if precision == 0 || scale > precision {
                    return None;
                }
                if let Type::Fixed(f) = t {
                    // At most floor(log10(2^(8n-1) - 1)) digits fit in n bytes;
                    // 2^(8n-1) is never a power of ten, so this is
                    // floor((8n-1) log10 2).
                    if f.size == 0 || u64::from(precision) > max_decimal_digits(f.size as u64) {
                        return None;
                    }
                }
                LogicalType::Decimal { precision, scale }
            }
            ("big-decimal", Type::Bytes) => LogicalType::BigDecimal,
            ("uuid", Type::String) => LogicalType::Uuid,
            ("uuid", Type::Fixed(f)) if f.size == 16 => LogicalType::Uuid,
            ("date", Type::Int) => LogicalType::Date,
            ("time-millis", Type::Int) => LogicalType::TimeMillis,
            ("time-micros", Type::Long) => LogicalType::TimeMicros,
            ("timestamp-millis", Type::Long) => LogicalType::TimestampMillis,
            ("timestamp-micros", Type::Long) => LogicalType::TimestampMicros,
            ("timestamp-nanos", Type::Long) => LogicalType::TimestampNanos,
            ("local-timestamp-millis", Type::Long) => LogicalType::LocalTimestampMillis,
            ("local-timestamp-micros", Type::Long) => LogicalType::LocalTimestampMicros,
            ("local-timestamp-nanos", Type::Long) => LogicalType::LocalTimestampNanos,
            ("duration", Type::Fixed(f)) if f.size == 12 => LogicalType::Duration,
            _ => return None,
        })
    }

    fn parse_enum(&mut self, o: &JObject, ns: u32) -> Result<TypeId, SchemaError> {
        let name = self.def_name(o, ns)?;
        let inner_ns = name.ns_id;
        let aliases = self.aliases(o, inner_ns)?;
        let doc = self.doc(o)?;
        let Some(Json::Array(sj)) = o.get("symbols") else {
            return Err(self.err("enum \"symbols\" must be an array"));
        };
        let mut symbols = Vec::with_capacity(sj.len());
        let mut seen: HashMap<String, u32> = HashMap::new();
        for s in sj.iter() {
            let s = to_string(s).ok_or_else(|| self.err("enum symbols must be strings"))?;
            if !is_valid_name(&s) {
                return Err(self.err(format!("invalid enum symbol {}", excerpt(&s))));
            }
            let index =
                u32::try_from(symbols.len()).map_err(|_| self.err("too many enum symbols"))?;
            if seen.insert(s.clone(), index).is_some() {
                return Err(self.err(format!("duplicate enum symbol {}", excerpt(&s))));
            }
            symbols.push(s);
        }
        let default = match o.get("default") {
            None => None,
            Some(v) => {
                let d =
                    to_string(v).ok_or_else(|| self.err("enum \"default\" must be a string"))?;
                if !seen.contains_key(&d) {
                    return Err(self.err(format!("enum default {} is not a symbol", excerpt(&d))));
                }
                Some(d)
            }
        };
        let id = self.push(Type::Enum(Enum {
            name: name.clone(),
            aliases: aliases.clone(),
            doc,
            symbols,
            default,
        }))?;
        self.register(&name, &aliases, id)?;
        self.symbols.insert(id, seen);
        Ok(id)
    }

    fn parse_fixed(&mut self, o: &JObject, ns: u32) -> Result<TypeId, SchemaError> {
        let name = self.def_name(o, ns)?;
        let inner_ns = name.ns_id;
        let aliases = self.aliases(o, inner_ns)?;
        let doc = self.doc(o)?;
        let size = match self.int_attr(o, "size", i32::MAX as u64) {
            Ok(Some(n)) => n as usize,
            _ => return Err(self.err("fixed \"size\" must be a non-negative integer")),
        };
        let id = self.push(Type::Fixed(Fixed {
            name: name.clone(),
            aliases: aliases.clone(),
            doc,
            size,
        }))?;
        self.register(&name, &aliases, id)?;
        Ok(id)
    }
}

/// `floor((8n - 1) · log10 2)`: the most decimal digits a two's-complement
/// number of `n` bytes always holds (§ Logical Types, Decimal: precision
/// for `fixed`). `2^(8n-1)` is never a power of ten, so this is exact with
/// integer arithmetic: log10 2 to 25 digits leaves an error far below the
/// distance of `(8n - 1) · log10 2` to the next integer for any `n` below
/// 2^31.
pub(crate) fn max_decimal_digits(n: u64) -> u64 {
    const LOG10_2: u128 = 3_010_299_956_639_811_952_137_389; // × 10^-25
    const SCALE: u128 = 10_000_000_000_000_000_000_000_000;
    let bits = u128::from(n.saturating_mul(8).saturating_sub(1).min(1 << 40));
    (bits * LOG10_2 / SCALE) as u64
}

/// A copy of a JSON tree (iterative).
pub(crate) fn copy_json(v: &Json) -> Json {
    enum F<'a> {
        Arr(core::slice::Iter<'a, Json>, Vec<Json>),
        Obj(core::slice::Iter<'a, Member>, JObject, Option<&'a Member>),
    }
    let leaf = |v: &Json| match v {
        Json::Null => Some(Json::Null),
        Json::Bool(b) => Some(Json::Bool(*b)),
        Json::Number(n) => Some(Json::Number(n.clone())),
        Json::String(s) => Some(Json::String(s.clone())),
        _ => None,
    };
    let mut stack: Vec<F<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        let mut done = None;
        if let Some(v) = next.take() {
            match v {
                Json::Array(a) => stack.push(F::Arr(a.iter(), Vec::new())),
                Json::Object(o) => stack.push(F::Obj(o.iter(), JObject::default(), None)),
                _ => done = leaf(v),
            }
        }
        loop {
            let Some(top) = stack.last_mut() else {
                return done.unwrap_or_default();
            };
            if let Some(d) = done.take() {
                match top {
                    F::Arr(_, out) => out.push(d),
                    F::Obj(_, out, m) => {
                        if let Some(m) = m.take() {
                            out.insert(m.key.clone(), d, m.span);
                        }
                    }
                }
            }
            match top {
                F::Arr(it, out) => match it.next() {
                    Some(x) => {
                        next = Some(x);
                        break;
                    }
                    None => {
                        done = Some(Json::Array(core::mem::take(out)));
                        stack.pop();
                    }
                },
                F::Obj(it, out, cur) => match it.next() {
                    Some(m) => {
                        *cur = Some(m);
                        next = Some(&m.value);
                        break;
                    }
                    None => {
                        done = Some(Json::Object(core::mem::take(out)));
                        stack.pop();
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_digits_for_fixed_sizes() {
        // floor((8n-1) log10 2) by f64 for small n, where f64 is exact enough.
        for n in 1u64..2000 {
            let f = (((n as f64) * 8.0 - 1.0) * core::f64::consts::LOG10_2).floor() as u64;
            assert_eq!(max_decimal_digits(n), f, "{n}");
        }
        assert_eq!(max_decimal_digits(16), 38);
        assert_eq!(max_decimal_digits(8), 18);
    }
}
