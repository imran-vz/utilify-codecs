//! CSV ⇄ JSON conversion, shared by the `serde_json` and `utilify-js-json`
//! backends: options, the walk, the path trie, and the CSV sink.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use std::collections::HashSet;

use crate::error::{Error, ErrorKind, Limit, Result};
use crate::read::ReadOptions;
use crate::record::StringRecord;
use crate::slice::SliceReader;
use crate::stats;
use crate::write::{WriteOptions, out_position};

#[cfg(test)]
#[cfg(feature = "utilify-js-json")]
mod adversarial;
mod columns;
#[cfg(feature = "utilify-js-json")]
pub mod js;
#[cfg(feature = "utilify-js-json")]
mod js_cell;
#[cfg(feature = "serde_json")]
pub mod json;
#[cfg(all(test, feature = "serde_json"))]
mod json_adversarial;
mod tree;
mod walk;

use columns::{Columns, Discover, Fill, Limits};
use tree::{Flat, Kind, Tree};
use walk::walk;

/// The default [`FlattenOptions::max_value_depth`]: 128, the nesting
/// `serde_json` itself parses by default.
pub const DEFAULT_MAX_VALUE_DEPTH: usize = 128;

/// The default [`FlattenOptions::depth_limit`].
pub const DEFAULT_DEPTH_LIMIT: usize = 1024;

/// The JSON shape of a converted CSV table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Shape {
    /// An array of records, each an array of strings (RFC 4180 `header=absent`).
    #[default]
    Arrays,
    /// The first record is the header (RFC 4180 §2 rule 3,
    /// `header=present`); every other record becomes an object keyed by it.
    Objects,
}

/// Options for `csv_to_json` (`json::csv_to_json`,
/// `js::csv_to_json`).
///
/// The reader options' [`has_headers`](ReadOptions::has_headers) is not
/// used: the [`Shape`] decides whether the first record is a header.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CsvToJsonOptions {
    pub(crate) read: ReadOptions,
    pub(crate) shape: Shape,
    pub(crate) duplicate_headers: bool,
    pub(crate) max_text_len: usize,
}

impl Default for CsvToJsonOptions {
    /// `CsvToJsonOptions::new(Shape::Arrays)`.
    fn default() -> Self {
        CsvToJsonOptions::new(Shape::Arrays)
    }
}

impl CsvToJsonOptions {
    /// Strict RFC 4180 reading into the given shape.
    #[must_use]
    pub const fn new(shape: Shape) -> Self {
        CsvToJsonOptions {
            read: ReadOptions::RFC4180,
            shape,
            duplicate_headers: false,
            max_text_len: 64 << 20,
        }
    }

    /// The reader options.
    #[must_use]
    pub fn read(mut self, read: ReadOptions) -> Self {
        self.read = read;
        self
    }

    /// The output shape.
    #[must_use]
    pub const fn shape(mut self, shape: Shape) -> Self {
        self.shape = shape;
        self
    }

    /// With [`Shape::Objects`], allows repeated header names (the last
    /// column wins, at the position of the first). Off by default:
    /// [`ErrorKind::DuplicateHeader`].
    #[must_use]
    pub const fn duplicate_headers(mut self, yes: bool) -> Self {
        self.duplicate_headers = yes;
        self
    }

    /// The most text, in bytes of UTF-8, the result may hold: the length of
    /// every string value plus, with [`Shape::Objects`], the length of the
    /// key each one is stored under (so a header is counted once per
    /// record, and a repeated header once per field). Each record is
    /// checked before its JSON is built; beyond the budget the conversion
    /// fails with [`ErrorKind::LimitExceeded`] and [`Limit::TextLen`].
    /// Default 64 MiB.
    ///
    /// The budget matters for objects: every record repeats the header's
    /// keys, so a long header with many short records makes JSON far
    /// larger than the CSV text (a 64 KiB header and 2 048 empty records,
    /// 70 KB of CSV, would hold 128 MiB of keys).
    #[must_use]
    pub const fn max_text_len(mut self, max: usize) -> Self {
        self.max_text_len = max;
        self
    }
}

/// Options for `json_to_csv` (`json::json_to_csv`,
/// `js::json_to_csv`). The default is
/// [`JsonToCsvOptions::RFC4180`].
///
/// The output of an array of objects has one cell per row and column, so a
/// few distinct keys per object can make it far larger than the input
/// (`n` objects with one distinct key each give `n × n` cells). The limits
/// bound that: the number of columns, of cells (records × columns, header
/// included), the output length in bytes, and the total length of the
/// column names (flattened keys repeat their parents' keys, so they can be
/// far longer than the input); exceeding one is [`ErrorKind::LimitExceeded`].
/// Every limit is checked before the work or memory it bounds. When several
/// limits are exceeded, which one is reported is unspecified.
///
/// | Limit | Default |
/// |---|---|
/// | [`max_columns`](Self::max_columns) | 16 384 |
/// | [`max_cells`](Self::max_cells) | 16 777 216 (2²⁴) |
/// | [`max_output_len`](Self::max_output_len) | 256 MiB |
/// | [`max_header_len`](Self::max_header_len) | 16 MiB |
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JsonToCsvOptions {
    pub(crate) write: WriteOptions,
    pub(crate) flatten: FlattenOptions,
    pub(crate) header: bool,
    pub(crate) max_columns: usize,
    pub(crate) max_cells: usize,
    pub(crate) max_output_len: usize,
    pub(crate) max_header_len: usize,
}

impl Default for JsonToCsvOptions {
    /// [`JsonToCsvOptions::RFC4180`].
    fn default() -> Self {
        JsonToCsvOptions::RFC4180
    }
}

impl JsonToCsvOptions {
    /// RFC 4180 output ([`WriteOptions::RFC4180`]), dotted keys
    /// ([`FlattenOptions::DEFAULT`]), a header record for objects, and the
    /// default limits.
    pub const RFC4180: JsonToCsvOptions = JsonToCsvOptions {
        write: WriteOptions::RFC4180,
        flatten: FlattenOptions::DEFAULT,
        header: true,
        max_columns: 16_384,
        max_cells: 1 << 24,
        max_output_len: 256 << 20,
        max_header_len: 16 << 20,
    };

    /// The writer options. They apply as to any writer: characters, quote
    /// style, [`max_record_len`](WriteOptions::max_record_len),
    /// [`max_fields`](WriteOptions::max_fields), and equal record widths
    /// for an array of arrays unless [`flexible`](WriteOptions::flexible)
    /// (rows of different lengths are [`ErrorKind::FieldCount`] by
    /// default, since the strict reader would refuse them). Their header
    /// setting is not used ([`header`](Self::header) is).
    #[must_use]
    pub const fn write(mut self, write: WriteOptions) -> Self {
        self.write = write;
        self
    }

    /// How nested objects become dotted keys.
    #[must_use]
    pub fn flatten(mut self, flatten: FlattenOptions) -> Self {
        self.flatten = flatten;
        self
    }

    /// Whether to write the header record for objects (default on).
    #[must_use]
    pub const fn header(mut self, yes: bool) -> Self {
        self.header = yes;
        self
    }

    /// The most columns (fields in one record) the output may have.
    #[must_use]
    pub const fn max_columns(mut self, max: usize) -> Self {
        self.max_columns = max;
        self
    }

    /// The most cells (fields in all records, header included) the output
    /// may have.
    #[must_use]
    pub const fn max_cells(mut self, max: usize) -> Self {
        self.max_cells = max;
        self
    }

    /// The longest output, in bytes. It is checked before each piece of
    /// output is built or appended, so a long cell is refused without
    /// being copied.
    #[must_use]
    pub const fn max_output_len(mut self, max: usize) -> Self {
        self.max_output_len = max;
        self
    }

    /// The longest total length, in bytes of UTF-8, of the column names of
    /// an array of objects (the flattened keys), whether or not the header
    /// is written. Flattened keys repeat their parents' keys, so a deep
    /// object with many leaves has column names far longer than its JSON
    /// text. Each path is checked against it before it is extended (a path
    /// longer than the budget is refused before its key is walked), and
    /// each new name before it is stored.
    #[must_use]
    pub const fn max_header_len(mut self, max: usize) -> Self {
        self.max_header_len = max;
        self
    }

    fn limit_error(&self, limit: Limit) -> Error {
        let max = match limit {
            Limit::Columns => self.max_columns,
            Limit::Cells => self.max_cells,
            Limit::OutputLen => self.max_output_len,
            Limit::HeaderLen => self.max_header_len,
            _ => usize::MAX,
        };
        Error::limit(limit, max)
    }
}

/// Options for `flatten` (`json::flatten`,
/// `js::flatten`).
///
/// [`FlattenOptions::DEFAULT`] joins the keys of every level with `"."`,
/// recurses into arrays with index keys, keeps empty objects and arrays as
/// values, and fails beyond 1024 levels of nesting. Keys are ordinary
/// strings: `""`, `"__proto__"` and keys containing the delimiter are
/// joined like any other, and a path that occurs twice (`{"a.b": 1, "a":
/// {"b": 2}}`) gives the later value at the position of the first.
///
/// `flatten` also refuses a result whose keys total more than
/// [`max_keys_len`](Self::max_keys_len) bytes (16 MiB by default):
/// flattened keys repeat their parents' keys, so they can be far longer
/// than the input. `json_to_csv` uses
/// [`JsonToCsvOptions::max_header_len`] for its column names instead.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlattenOptions {
    delimiter: Cow<'static, str>,
    pub(crate) keep_arrays: bool,
    pub(crate) max_levels: usize,
    pub(crate) depth_limit: usize,
    max_keys_len: usize,
    pub(crate) max_value_depth: usize,
}

impl Default for FlattenOptions {
    fn default() -> Self {
        FlattenOptions::DEFAULT
    }
}

impl FlattenOptions {
    /// Dotted keys, every level joined with `"."`.
    pub const DEFAULT: FlattenOptions = FlattenOptions {
        delimiter: Cow::Borrowed("."),
        keep_arrays: false,
        max_levels: 0,
        depth_limit: DEFAULT_DEPTH_LIMIT,
        max_keys_len: 16 << 20,
        max_value_depth: DEFAULT_MAX_VALUE_DEPTH,
    };

    /// The string between the keys of successive levels (may be empty).
    #[must_use]
    pub fn delimiter(mut self, delimiter: impl Into<String>) -> Self {
        self.delimiter = Cow::Owned(delimiter.into());
        self
    }

    /// Keeps arrays whole as values instead of flattening them into index
    /// keys.
    #[must_use]
    pub const fn keep_arrays(mut self, yes: bool) -> Self {
        self.keep_arrays = yes;
        self
    }

    /// Flattens at most this many levels; values below are kept whole
    /// (`1` flattens only the top level). `0`, the default, means no limit.
    #[must_use]
    pub const fn max_levels(mut self, levels: usize) -> Self {
        self.max_levels = levels;
        self
    }

    /// The nesting depth beyond which flattening fails with
    /// [`ErrorKind::DepthLimit`] (default 1024). Flattening never recurses
    /// on the call stack, so this only bounds the work done on hostile
    /// input.
    #[must_use]
    pub const fn depth_limit(mut self, depth: usize) -> Self {
        self.depth_limit = depth;
        self
    }

    /// The longest total length, in bytes of UTF-8 (lone surrogates
    /// counting as U+FFFD), of the distinct keys `flatten` produces;
    /// beyond it `flatten` fails with [`ErrorKind::LimitExceeded`] and
    /// [`Limit::KeysLen`]. Checked before each key is built, and a path
    /// longer than it is refused before it is walked. Default 16 MiB. Not
    /// used by `json_to_csv`.
    #[must_use]
    pub const fn max_keys_len(mut self, max: usize) -> Self {
        self.max_keys_len = max;
        self
    }

    /// The deepest value `json::flatten` keeps whole (with
    /// [`keep_arrays`](Self::keep_arrays) or [`max_levels`](Self::max_levels))
    /// in its result: one nested deeper is [`ErrorKind::DepthLimit`] with
    /// this limit. Default 128 ([`DEFAULT_MAX_VALUE_DEPTH`]), because
    /// `serde_json::Value` drops recursively and a caller dropping the
    /// result on a small stack must not overflow it. Every kept value is
    /// checked before any is copied. Not used by `js::flatten`, whose
    /// values clone and drop without recursion.
    #[must_use]
    pub const fn max_value_depth(mut self, depth: usize) -> Self {
        self.max_value_depth = depth;
        self
    }

    pub(crate) fn delimiter_str(&self) -> &str {
        &self.delimiter
    }
}

/// The distinct flattened keys of `value` with their winning values (see
/// the backends' `flatten`).
pub(crate) fn flatten_tree<'a, T: Tree<'a>>(
    value: T,
    opts: &'a FlattenOptions,
) -> Result<Flat<'a, T>> {
    let mut names = Columns::new(
        opts.delimiter_str(),
        Limits::names_only(opts.max_keys_len, Limit::KeysLen),
    );
    walk(value, opts, &mut Discover(&mut names))?;
    let mut out = Vec::with_capacity(names.len());
    for i in 0..names.len() {
        if let Some(v) = names.value(i) {
            out.push((names.name_units(i), v));
        }
    }
    Ok(out)
}

/// Reads CSV for `csv_to_json`, handing each record to `f` with the text
/// budget enforced: `f(true, …)` gets the header (for [`Shape::Objects`]),
/// `f(false, …)` each record after its cost is charged.
pub(crate) fn csv_records(
    text: &str,
    opts: &CsvToJsonOptions,
    mut f: impl FnMut(bool, &StringRecord) -> Result<()>,
) -> Result<()> {
    let mut reader = SliceReader::from_str(text, &opts.read.clone().has_headers(false))?;
    let mut budget = opts.max_text_len;
    let mut spend = |len: usize| {
        budget = budget
            .checked_sub(len)
            .ok_or_else(|| Error::limit(Limit::TextLen, opts.max_text_len))?;
        Ok::<(), Error>(())
    };
    let mut rec = StringRecord::new();
    let mut names: Option<Vec<usize>> = None;
    while reader.read_record(&mut rec)? {
        match opts.shape {
            Shape::Arrays => {
                spend(rec.as_str().len())?;
                f(false, &rec)?;
            }
            Shape::Objects => {
                let Some(lens) = &names else {
                    if !opts.duplicate_headers {
                        let mut seen = HashSet::new();
                        for (i, name) in rec.iter().enumerate() {
                            if !seen.insert(name) {
                                return Err(Error::new(ErrorKind::DuplicateHeader {
                                    name: name.into(),
                                    column: i,
                                }));
                            }
                        }
                    }
                    names = Some(rec.iter().map(str::len).collect());
                    f(true, &rec)?;
                    continue;
                };
                spend(
                    lens.iter()
                        .zip(rec.iter())
                        .map(|(k, v)| k.saturating_add(v.len()))
                        .fold(0, usize::saturating_add),
                )?;
                f(false, &rec)?;
            }
        }
    }
    Ok(())
}

/// The JSON Pointer of row `i`, for errors.
pub(crate) fn not_tabular(pointer: String, expected: &'static str, found: &'static str) -> Error {
    Error::new(ErrorKind::NotTabular {
        pointer,
        expected,
        found,
    })
}

/// Converts JSON rows to CSV: `rows` is the top-level array's elements (or
/// the one object), `objects` whether they are objects.
pub(crate) fn json_to_csv_rows<'a, V>(
    rows: &'a [V],
    objects: bool,
    opts: &'a JsonToCsvOptions,
) -> Result<String>
where
    &'a V: Tree<'a>,
{
    opts.write.validate()?;
    let mut sink = Sink {
        opts,
        out: Vec::new(),
        cells: 0,
        record_len: 0,
        width: None,
        records: 0,
        lone_empty: false,
    };
    if objects {
        sink.objects(rows)?;
    } else {
        sink.arrays(rows)?;
    }
    Ok(crate::write::into_string(sink.out))
}

/// Produces a field's text in pieces, passing each to the given sink (which
/// returns false to stop early). Called more than once per field.
type Emit<'e> = dyn FnMut(&mut dyn FnMut(&str) -> bool) + 'e;

/// Writes records straight into the output, enforcing the limits before
/// anything is built or appended: besides the output, the memory used is
/// one field's scratch and, for objects, the column trie and one value
/// slot per column.
struct Sink<'o> {
    opts: &'o JsonToCsvOptions,
    out: Vec<u8>,
    cells: usize,
    /// Output bytes of the current record.
    record_len: usize,
    /// The first record's width, for the writer's field-count rule.
    width: Option<usize>,
    records: u64,
    /// The current record is one empty field.
    lone_empty: bool,
}

impl<'o> Sink<'o> {
    fn limit(&self, limit: Limit) -> Error {
        self.opts.limit_error(limit)
    }

    /// Fails unless `len` more bytes fit in the output.
    fn reserve(&self, len: usize) -> Result<()> {
        if len > self.opts.max_output_len.saturating_sub(self.out.len()) {
            return Err(self.limit(Limit::OutputLen));
        }
        Ok(())
    }

    /// Starts a record of `columns` fields. The writer's rules apply: equal
    /// widths unless [`WriteOptions::flexible`] (RFC 4180 §2 rule 4), and
    /// its [`max_fields`](WriteOptions::max_fields), so the output always
    /// reads back with the matching reader options.
    fn begin_record(&mut self, columns: usize) -> Result<()> {
        let w = self.opts.write;
        if columns > self.opts.max_columns {
            return Err(self.limit(Limit::Columns));
        }
        if columns > w.max_fields {
            return Err(Error::limit(Limit::Fields, w.max_fields));
        }
        if !w.flexible {
            match self.width {
                None => self.width = Some(columns),
                Some(width) if width != columns => {
                    return Err(Error::at(
                        ErrorKind::FieldCount {
                            expected: width as u64,
                            found: columns as u64,
                        },
                        out_position(
                            self.out.len() as u64,
                            self.records,
                            width.min(columns) as u64,
                        ),
                    ));
                }
                Some(_) => {}
            }
        }
        self.record_len = 0;
        self.lone_empty = false;
        self.cells = self.cells.saturating_add(columns);
        if self.cells > self.opts.max_cells {
            return Err(self.limit(Limit::Cells));
        }
        Ok(())
    }

    /// Writes the cell text of `value` (empty for `None`) as field `index`.
    fn value_field<'a, T: Tree<'a>>(
        &mut self,
        value: Option<T>,
        record: usize,
        index: usize,
        columns: usize,
    ) -> Result<()> {
        let Some(value) = value else {
            return self.field(
                &mut |f| {
                    f("");
                },
                |_| Some(0),
                record,
                index,
                columns,
            );
        };
        self.field(
            &mut |f| value.emit_cell(f),
            |cap| value.cell_len(cap),
            record,
            index,
            columns,
        )
    }

    /// Writes field `index` of record `record` (of `columns` fields), whose
    /// text `emit` produces in pieces, straight into the output: the text
    /// is never held anywhere else. `len(cap)` is its exact length in
    /// bytes, or `None` beyond `cap`; with it the field is refused before
    /// any work beyond the room left. Then one pass checks the character
    /// rules and measures the quoted field, and a last pass writes it.
    fn field(
        &mut self,
        emit: &mut Emit<'_>,
        len: impl FnOnce(usize) -> Option<usize>,
        record: usize,
        index: usize,
        columns: usize,
    ) -> Result<()> {
        let w = self.opts.write;
        let sep = if index > 0 { w.delimiter_len() } else { 0 };
        let room = self
            .opts
            .max_output_len
            .saturating_sub(self.out.len())
            .checked_sub(sep)
            .ok_or_else(|| self.limit(Limit::OutputLen))?;
        if len(room).is_none() {
            return Err(self.limit(Limit::OutputLen));
        }
        let mut scan = w.scan();
        emit(&mut |piece| {
            scan.feed(piece.as_bytes());
            true
        });
        scan.check(out_position(
            self.out.len() as u64,
            record as u64,
            index as u64,
        ))?;
        let only = columns == 1;
        if scan.field_len(only) > room {
            return Err(self.limit(Limit::OutputLen));
        }
        // The writer's record limit, line ending included.
        let record = self
            .record_len
            .saturating_add(sep)
            .saturating_add(scan.field_len(only))
            .saturating_add(w.line_ending_len());
        if record > w.max_record_len {
            return Err(Error::limit(Limit::RecordLen, w.max_record_len));
        }
        let before = self.out.len();
        self.lone_empty = only && scan.len == 0;
        let quoted = scan.quoted(only);
        if index > 0 {
            w.push_delimiter(&mut self.out);
        }
        if quoted {
            w.push_quote(&mut self.out);
        }
        let out = &mut self.out;
        emit(&mut |piece| {
            w.write_piece(out, piece.as_bytes(), quoted);
            true
        });
        if quoted {
            w.push_quote(&mut self.out);
        }
        self.record_len += self.out.len() - before;
        stats::peak(stats::Kind::Output, self.out.capacity());
        Ok(())
    }

    fn end_record(&mut self, last: bool) -> Result<()> {
        let w = self.opts.write;
        self.records += 1;
        if last
            && self.lone_empty
            && !w.has_final_line_ending()
            && w.quote_style == crate::QuoteStyle::Never
        {
            // Written as nothing, it would vanish.
            return Err(Error::at(
                ErrorKind::NeedsQuotes,
                out_position(self.out.len() as u64, self.records - 1, 0),
            ));
        }
        if self.record_len.saturating_add(w.line_ending_len()) > w.max_record_len {
            return Err(Error::limit(Limit::RecordLen, w.max_record_len));
        }
        if !last || w.has_final_line_ending() {
            self.reserve(w.line_ending_len())?;
            w.push_line_ending(&mut self.out);
        }
        Ok(())
    }

    /// An array of arrays and scalars.
    fn arrays<V>(&mut self, rows: &'o [V]) -> Result<()>
    where
        &'o V: Tree<'o>,
    {
        for (r, row) in rows.iter().enumerate() {
            let n = match row.kind() {
                Kind::Array(n) => n,
                _ => 1,
            };
            self.begin_record(n)?;
            if let Kind::Array(_) = row.kind() {
                for (j, cell) in row.items().enumerate() {
                    self.value_field(Some(cell), r, j, n)?;
                }
            } else {
                self.value_field(Some(row), r, 0, 1)?;
            }
            self.end_record(r + 1 == rows.len())?;
        }
        Ok(())
    }

    /// Objects, flattened: the header is every key in order of first
    /// appearance. Rows are walked twice: once to discover the columns in
    /// a [`Columns`] trie (limits checked as each is found), once to put
    /// each row's leaves in one slot per column and write them.
    fn objects<V>(&mut self, rows: &'o [V]) -> Result<()>
    where
        &'o V: Tree<'o>,
    {
        let opts = self.opts;
        let mut columns = Columns::new(
            opts.flatten.delimiter_str(),
            Limits {
                records: rows.len() + usize::from(opts.header),
                max_columns: opts.max_columns,
                max_cells: opts.max_cells,
                max_names_len: opts.max_header_len,
                names_limit: Limit::HeaderLen,
            },
        );
        for row in rows {
            walk(row, &opts.flatten, &mut Discover(&mut columns))?;
        }
        let n = columns.len();
        let mut record = 0;
        if opts.header {
            self.begin_record(n)?;
            for j in 0..n {
                self.field(
                    &mut |f| columns.emit_name(j, f),
                    |room| Some(columns.name_len(j)).filter(|&len| len <= room),
                    0,
                    j,
                    n,
                )?;
            }
            self.end_record(rows.is_empty())?;
            record = 1;
        }
        // n <= max_columns, and n * records <= max_cells was checked.
        let mut slots: Vec<Option<&'o V>> = alloc::vec![None; n];
        stats::peak(
            stats::Kind::Slots,
            slots.capacity() * core::mem::size_of::<Option<&'o V>>(),
        );
        for (r, row) in rows.iter().enumerate() {
            walk(
                row,
                &opts.flatten,
                &mut Fill {
                    columns: &columns,
                    slots: &mut slots,
                },
            )?;
            self.begin_record(n)?;
            for (j, slot) in slots.iter_mut().enumerate() {
                self.value_field(slot.take(), record, j, n)?;
            }
            self.end_record(r + 1 == rows.len())?;
            record += 1;
        }
        Ok(())
    }
}
