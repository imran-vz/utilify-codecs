//! Scalar presentation: choosing a style for a string and writing it.
//!
//! YAML 1.2.2 references:
//! * §5.1–§5.7 character set, indicators, escapes;
//! * §7.3.1 double-quoted, §7.3.2 single-quoted, §7.3.3 plain scalars;
//! * §8.1.1 block scalar headers (indentation and chomping indicators),
//!   §8.1.2 literal style, §8.1.3 folded style;
//! * §6.5 line folding; §9.1.2 document markers (`c-forbidden`).

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::StyleRefusal;
use crate::event::{Chomping, ScalarStyle};
use crate::options::{Options, QuoteStyle};
use crate::resolve::is_ambiguous;

/// Where a scalar is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    /// A node in block context. `content_col` is the column of block scalar
    /// content, `indicator` the indentation indicator a block scalar would
    /// need (content column minus the parent node's indentation).
    Block {
        content_col: usize,
        indicator: usize,
        root: bool,
    },
    /// An implicit or explicit key of a block mapping at column `col`.
    BlockKey { col: usize },
    /// Inside a flow collection (value or key). `root`: the outermost flow
    /// collection is the document root.
    Flow { root: bool },
}

/// The chosen presentation of a string.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Style {
    Plain,
    Single,
    Double,
    Literal,
    Folded,
}

const SPACE: u32 = 0x20;
const LF: u32 = 0x0A;

/// Characters that are written escaped in double quotes: everything outside
/// `c-printable` (§5.1), plus TAB, NEL, NBSP, LS, PS and the BOM, which are
/// printable but invisible or easily mangled.
fn needs_escape(c: u32) -> bool {
    (c < 0x20 && c != LF)
        || (0x7F..=0xA0).contains(&c)
        || c == 0x2028
        || c == 0x2029
        || c == 0xFEFF
        || c == 0xFFFE
        || c == 0xFFFF
        || (0xD800..=0xDFFF).contains(&c)
}

/// White space and line terminators as JavaScript's `\s` matches them
/// (ECMA-262 WhiteSpace and LineTerminator). A string made only of these is
/// double-quoted, so it stays visible.
fn is_js_white_space(c: u32) -> bool {
    matches!(
        c,
        0x09..=0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF
    )
}

/// `c-indicator` (§5.3).
fn is_indicator(c: u32) -> bool {
    matches!(
        char::from_u32(c),
        Some(
            '-' | '?'
                | ':'
                | ','
                | '['
                | ']'
                | '{'
                | '}'
                | '#'
                | '&'
                | '*'
                | '!'
                | '|'
                | '>'
                | '\''
                | '"'
                | '%'
                | '@'
                | '`'
        )
    )
}

/// `c-flow-indicator` (§5.3).
pub(crate) fn is_flow_indicator(c: u32) -> bool {
    matches!(char::from_u32(c), Some(',' | '[' | ']' | '{' | '}'))
}

/// `ns-plain-safe(c)` for a character that is already known to be a
/// non-space printable (`ns-char`).
fn plain_safe(c: u32, flow: bool) -> bool {
    !(flow && is_flow_indicator(c))
}

pub(crate) fn is_ns_char(c: u32) -> bool {
    c != SPACE && c != LF && c != 0x09 && !needs_escape(c)
}

/// The width available for a scalar's content at `content_col`.
pub(crate) fn available_width(opts: &Options, content_col: usize) -> Option<usize> {
    opts.line_width
        .map(|lw| lw.saturating_sub(content_col).max(lw.min(40)).max(1))
}

/// The written form went over its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Overflow;

/// Appends to a `String` within a byte budget: every append is checked
/// before it is made, and capacity never grows past the budget (plus a few
/// bytes), so an over-long scalar is refused before its text is
/// allocated.
pub(crate) struct Out<'a> {
    buf: &'a mut String,
    /// `buf.len()` may not exceed this.
    end: usize,
}

impl<'a> Out<'a> {
    /// A writer that may append at most `budget` bytes to `buf`.
    pub(crate) fn new(buf: &'a mut String, budget: usize) -> Out<'a> {
        let end = buf.len().saturating_add(budget);
        Out { buf, end }
    }

    fn room(&mut self, n: usize) -> Result<(), Overflow> {
        let len = self.buf.len();
        if len.saturating_add(n) > self.end {
            return Err(Overflow);
        }
        if self.buf.capacity() - len < n {
            // Grow geometrically, but never past the budget.
            let want = (self.buf.capacity().saturating_mul(2)).max(len + n).max(64);
            let target = want.min(self.end).max(len + n);
            self.buf.reserve_exact(target - len);
        }
        Ok(())
    }

    pub(crate) fn push(&mut self, c: char) -> Result<(), Overflow> {
        self.room(c.len_utf8())?;
        self.buf.push(c);
        Ok(())
    }

    pub(crate) fn push_str(&mut self, s: &str) -> Result<(), Overflow> {
        self.room(s.len())?;
        self.buf.push_str(s);
        Ok(())
    }

    fn push_code(&mut self, c: u32) -> Result<(), Overflow> {
        match char::from_u32(c) {
            Some(ch) => self.push(ch),
            None => Ok(()),
        }
    }

    fn push_chars(&mut self, s: &[u32]) -> Result<(), Overflow> {
        s.iter().try_for_each(|&c| self.push_code(c))
    }

    pub(crate) fn indent(&mut self, n: usize) -> Result<(), Overflow> {
        self.room(n)?;
        self.buf.extend(core::iter::repeat_n(' ', n));
        Ok(())
    }

    /// The length of the underlying buffer.
    pub(crate) fn len(&self) -> usize {
        self.buf.len()
    }
}

/// Writes a plain scalar.
pub(crate) fn write_plain(out: &mut Out<'_>, s: &[u32]) -> Result<(), Overflow> {
    out.push_chars(s)
}

/// Writes a single-quoted scalar (§7.3.2), single line.
pub(crate) fn write_single(out: &mut Out<'_>, s: &[u32]) -> Result<(), Overflow> {
    out.push('\'')?;
    for &c in s {
        if c == '\'' as u32 {
            out.push_str("''")?;
        } else {
            out.push_code(c)?;
        }
    }
    out.push('\'')
}

/// Writes a double-quoted scalar (§7.3.1) with the escapes of §5.7.
pub(crate) fn write_double(out: &mut Out<'_>, s: &[u32]) -> Result<(), Overflow> {
    out.push('"')?;
    for &c in s {
        match c {
            0x00 => out.push_str("\\0")?,
            0x07 => out.push_str("\\a")?,
            0x08 => out.push_str("\\b")?,
            0x09 => out.push_str("\\t")?,
            0x0A => out.push_str("\\n")?,
            0x0B => out.push_str("\\v")?,
            0x0C => out.push_str("\\f")?,
            0x0D => out.push_str("\\r")?,
            0x1B => out.push_str("\\e")?,
            0x22 => out.push_str("\\\"")?,
            0x5C => out.push_str("\\\\")?,
            0x85 => out.push_str("\\N")?,
            0xA0 => out.push_str("\\_")?,
            0x2028 => out.push_str("\\L")?,
            0x2029 => out.push_str("\\P")?,
            c if needs_escape(c) => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                let (prefix, digits) = if c <= 0xFF { ("\\x", 2) } else { ("\\u", 4) };
                let mut esc = [0u8; 6];
                esc[..2].copy_from_slice(prefix.as_bytes());
                for k in 0..digits {
                    esc[2 + k] = HEX[((c >> (4 * (digits - 1 - k))) & 0xF) as usize];
                }
                out.push_str(core::str::from_utf8(&esc[..2 + digits]).unwrap_or(""))?;
            }
            c => out.push_code(c)?,
        }
    }
    out.push('"')
}

/// Writes a one-line scalar in `style`.
pub(crate) fn write_inline(out: &mut Out<'_>, s: &[u32], style: Style) -> Result<(), Overflow> {
    match style {
        Style::Plain => write_plain(out, s),
        Style::Single => write_single(out, s),
        _ => write_double(out, s),
    }
}

/// The rendered text of a non-block scalar, within `budget` bytes (for
/// keys, whose length decides between implicit and explicit form).
pub(crate) fn render_inline(s: &[u32], style: Style, budget: usize) -> Result<String, Overflow> {
    let mut text = String::new();
    write_inline(&mut Out::new(&mut text, budget), s, style)?;
    Ok(text)
}

// ------------------------------------------------------------ profile

/// Strings up to this many characters keep their bytes for the tag
/// resolution check; longer strings that could only be numbers are quoted
/// (see [`Profile::ambiguous`]).
pub(crate) const AMBIG_MAX: usize = 64 * 1024;

/// Everything the style choice needs to know about a string, gathered in
/// one pass that can be fed in pieces ([`ProfileBuilder`]), so that it can
/// be spread over several polls.
#[derive(Debug, Clone)]
pub(crate) struct Profile {
    len: usize,
    has_escape: bool,
    all_js_ws: bool,
    has_lf: bool,
    all_lf: bool,
    first_non_lf: Option<u32>,
    trailing_lf: usize,
    head: [u32; 4],
    head_len: usize,
    last2: [u32; 2],
    grammar_block: bool,
    grammar_flow: bool,
    has_question: bool,
    first: Option<u32>,
    /// The ASCII text, for strings of at most [`AMBIG_MAX`] characters.
    ascii: Option<Vec<u8>>,
    all_ascii: bool,
    numberish: bool,
    /// Holds a digit, `_` or `.` (every number-like form does).
    numeric_mark: bool,
    /// The longest line that starts with a non-space and has a fold point.
    max_foldable_line: usize,
}

/// Builds a [`Profile`] from pieces of a string (code points).
#[derive(Debug, Clone)]
pub(crate) struct ProfileBuilder {
    p: Profile,
    prev: Option<u32>,
    second_pending: bool,
    second_flow_ok: bool,
    colon_pending: bool,
    line_len: usize,
    line_first: Option<u32>,
    line_break: bool,
}

/// Characters that can appear in a long string a schema could resolve to
/// a number (digits, signs, `.`, `_`, `:`, exponents, radix prefixes, hex
/// digits, timestamp separators).
fn numberish(c: u32) -> bool {
    matches!(
        char::from_u32(c),
        Some(
            '0'..='9'
            | 'a'..='f'
            | 'A'..='F'
            | 'x'
            | 'o'
            | 't'
            | 'T'
            | 'Z'
            | '+'
            | '-'
            | '.'
            | '_'
            | ':'
            | ' ',
        )
    )
}

impl ProfileBuilder {
    pub(crate) fn new() -> ProfileBuilder {
        ProfileBuilder {
            p: Profile {
                len: 0,
                has_escape: false,
                all_js_ws: true,
                has_lf: false,
                all_lf: true,
                first_non_lf: None,
                trailing_lf: 0,
                head: [0; 4],
                head_len: 0,
                last2: [0; 2],
                grammar_block: true,
                grammar_flow: true,
                has_question: false,
                first: None,
                ascii: Some(Vec::new()),
                all_ascii: true,
                numberish: true,
                numeric_mark: false,
                max_foldable_line: 0,
            },
            prev: None,
            second_pending: false,
            second_flow_ok: true,
            colon_pending: false,
            line_len: 0,
            line_first: None,
            line_break: false,
        }
    }

    fn end_line(&mut self) {
        if self.line_break && self.line_first.is_some_and(|c| c != SPACE) {
            self.p.max_foldable_line = self.p.max_foldable_line.max(self.line_len);
        }
        self.line_len = 0;
        self.line_first = None;
        self.line_break = false;
    }

    /// Feeds the next code points.
    pub(crate) fn feed(&mut self, chunk: &[u32]) {
        for &c in chunk {
            self.push(c);
        }
    }

    fn push(&mut self, c: u32) {
        let p = &mut self.p;
        let i = p.len;
        p.len += 1;
        p.has_escape |= needs_escape(c);
        p.all_js_ws &= is_js_white_space(c);
        if c == LF {
            p.has_lf = true;
            p.trailing_lf += 1;
        } else {
            p.all_lf = false;
            p.trailing_lf = 0;
            if p.first_non_lf.is_none() {
                p.first_non_lf = Some(c);
            }
        }
        if p.head_len < 4 {
            p.head[p.head_len] = c;
            p.head_len += 1;
        }
        p.last2 = [p.last2[1], c];
        p.has_question |= c == '?' as u32;
        if c > 0x7F {
            p.all_ascii = false;
            p.ascii = None;
        } else if let Some(a) = &mut p.ascii {
            if a.len() < AMBIG_MAX {
                a.push(c as u8);
            } else {
                p.ascii = None;
            }
        }
        p.numberish &= numberish(c);
        p.numeric_mark |= matches!(char::from_u32(c), Some('0'..='9' | '_' | '.'));
        // §7.3.3 `ns-plain-one-line`, for block (`b`) and flow (`f`).
        let ns = is_ns_char(c);
        if !(ns || c == SPACE) {
            p.grammar_block = false;
            p.grammar_flow = false;
        }
        if i == 0 {
            p.first = Some(c);
            if c == SPACE {
                p.grammar_block = false;
                p.grammar_flow = false;
            }
            if is_indicator(c) {
                if matches!(char::from_u32(c), Some('?' | ':' | '-')) {
                    self.second_pending = true;
                } else {
                    p.grammar_block = false;
                    p.grammar_flow = false;
                }
            }
        } else if i == 1 && self.second_pending {
            self.second_pending = false;
            if !ns {
                p.grammar_block = false;
            }
            if !(ns && plain_safe(c, true)) {
                p.grammar_flow = false;
            }
        }
        if self.colon_pending {
            self.colon_pending = false;
            if !ns {
                p.grammar_block = false;
            }
            if !(ns && plain_safe(c, true)) {
                p.grammar_flow = false;
            }
        }
        if is_flow_indicator(c) {
            p.grammar_flow = false;
        }
        if c == ':' as u32 {
            self.colon_pending = true;
        }
        if c == '#' as u32 && i > 0 && self.prev == Some(SPACE) {
            p.grammar_block = false;
            p.grammar_flow = false;
        }
        // Lines and fold points (a space after the first character,
        // followed by a non-space).
        if c == LF {
            self.end_line();
        } else {
            if self.line_len == 0 {
                self.line_first = Some(c);
            }
            if c != SPACE && self.line_len >= 2 && self.prev == Some(SPACE) {
                self.line_break = true;
            }
            self.line_len += 1;
        }
        self.prev = Some(c);
        let _ = self.second_flow_ok;
    }

    pub(crate) fn finish(mut self) -> Profile {
        self.end_line();
        let mut p = self.p;
        if p.len == 0 || self.colon_pending || self.second_pending || self.prev == Some(SPACE) {
            p.grammar_block = false;
            p.grammar_flow = false;
        }
        p
    }
}

/// The profile of a whole string.
#[cfg(test)]
pub(crate) fn profile_of(s: &[u32]) -> Profile {
    let mut b = ProfileBuilder::new();
    b.feed(s);
    b.finish()
}

impl Profile {
    /// `c-forbidden` (§9.1.2): `---` or `...` at the start, then white
    /// space, a line break or the end.
    fn is_document_marker(&self) -> bool {
        if self.len < 3 {
            return false;
        }
        let h = &self.head;
        let dashes = h[..3].iter().all(|&c| c == '-' as u32);
        let dots = h[..3].iter().all(|&c| c == '.' as u32);
        (dashes || dots) && (self.len == 3 || matches!(h[3], SPACE | 0x09 | LF | 0x0D))
    }

    /// Whether the schema could read the plain text as something other
    /// than a string. Strings longer than [`AMBIG_MAX`] characters are only
    /// checked for being made of characters that numbers use and holding a
    /// digit, `_` or `.`; if so they count as ambiguous (and get quoted),
    /// which is always safe.
    pub(crate) fn ambiguous(&self, opts: &Options) -> bool {
        if !self.all_ascii {
            return false;
        }
        match &self.ascii {
            Some(bytes) => is_ambiguous(bytes, opts.schema),
            None => self.numberish && self.numeric_mark,
        }
    }

    fn block_fit(&self, place: Place, opts: &Options) -> Option<bool> {
        self.block_refusal(place, opts).ok()
    }

    /// Whether a block scalar can hold the text at `place`: `Ok(foldable)`
    /// (whether folding would shorten a line), or why not.
    fn block_refusal(&self, place: Place, opts: &Options) -> Result<bool, StyleRefusal> {
        let Place::Block {
            content_col,
            indicator,
            root,
        } = place
        else {
            return Err(StyleRefusal::BlockContext);
        };
        // Only line breaks: clip chomping (§8.1.1.2) would drop the single
        // break of "\n", as there is no content line to end. An empty
        // block scalar at the root is followed by column-0 lines, which
        // some parsers (saphyr 0.2) then take as its content.
        if self.all_lf {
            return Err(StyleRefusal::Empty);
        }
        let needs_indicator = self.first_non_lf == Some(SPACE);
        if needs_indicator {
            // At the document root, the grammar (§9.1.3, parent
            // indentation -1) and common parsers (libyaml, saphyr: relative
            // to 0) disagree about what an indentation indicator means, so
            // it is avoided there.
            if root {
                return Err(StyleRefusal::RootIndentationIndicator);
            }
            if !(1..=9).contains(&indicator) {
                return Err(StyleRefusal::IndentationIndicatorRange);
            }
        }
        let limit = available_width(opts, content_col);
        Ok(limit.is_some_and(|l| self.max_foldable_line > l))
    }

    fn plain_ok(&self, place: Place, opts: &Options) -> bool {
        self.plain_refusal(place, opts, true).is_none()
    }

    /// Why the text cannot be plain at `place`, if it cannot; the schema
    /// is consulted only when `check_schema`.
    fn plain_refusal(
        &self,
        place: Place,
        opts: &Options,
        check_schema: bool,
    ) -> Option<StyleRefusal> {
        if self.has_escape {
            return Some(StyleRefusal::NeedsEscape);
        }
        if self.has_lf {
            return Some(StyleRefusal::LineBreak);
        }
        let flow = matches!(place, Place::Flow { .. });
        // Where `---` / `...` could be read as a document marker. Inside a
        // flow collection that is the document root nothing starts a line,
        // but a line break may be inserted there by other tools, so they
        // are quoted too (it is harmless).
        let at_line_start = match place {
            Place::Block { root, .. } | Place::Flow { root } => root,
            Place::BlockKey { col } => col == 0,
        };
        // Some parsers (saphyr 0.2) reject a plain scalar in a flow
        // collection that ends in ` -` or ` ?` (`[a -]`), although the
        // grammar allows it; those are quoted for portability.
        let flow_tail = flow
            && self.len >= 2
            && self.last2[0] == SPACE
            && matches!(char::from_u32(self.last2[1]), Some('-' | '?'));
        // `?` or `:` at the start of a plain scalar in a flow collection is
        // allowed by the grammar (§7.3.3 `ns-plain-first`), but common YAML
        // 1.1 loaders (PyYAML, ruamel.yaml in 1.1 mode) read `[?a]` as the
        // mapping `{a: null}` and reject `[:a]`; they also end a flow plain
        // scalar at any `?` (`[a?b]` fails). Such scalars are quoted for
        // portability.
        let flow_question = flow && (self.first == Some(':' as u32) || self.has_question);
        let grammar = if flow {
            self.grammar_flow
        } else {
            self.grammar_block
        };
        if flow_tail || flow_question || !grammar || (at_line_start && self.is_document_marker()) {
            return Some(StyleRefusal::PlainSyntax);
        }
        if check_schema && self.ambiguous(opts) {
            return Some(StyleRefusal::Resolves);
        }
        None
    }

    /// The number of line breaks at the end.
    pub(crate) fn trailing_lf(&self) -> usize {
        self.trailing_lf
    }

    /// The first character that is not a line break.
    pub(crate) fn first_non_lf(&self) -> Option<u32> {
        self.first_non_lf
    }

    pub(crate) fn has_lf(&self) -> bool {
        self.has_lf
    }
}

/// Chooses a style for a string with profile `p` at `place`.
pub(crate) fn choose_style(p: &Profile, place: Place, opts: &Options) -> Style {
    if p.has_escape {
        return Style::Double;
    }
    if p.len > 0 && p.all_js_ws {
        return Style::Double;
    }
    if opts.block_scalars {
        if let Some(foldable) = p.block_fit(place, opts) {
            if foldable {
                return Style::Folded;
            }
            if p.has_lf {
                return Style::Literal;
            }
        }
    }
    if p.has_lf {
        return Style::Double;
    }
    if p.plain_ok(place, opts) {
        return Style::Plain;
    }
    match opts.quote_style {
        QuoteStyle::Single => Style::Single,
        QuoteStyle::Double => Style::Double,
    }
}

/// The style for a string given a request: the request when it is lossless
/// there, else the automatic choice.
pub(crate) fn resolve_style(
    p: &Profile,
    place: Place,
    requested: ScalarStyle,
    opts: &Options,
) -> Style {
    match request_style(p, place, requested, true, opts) {
        Ok(Some(style)) => style,
        _ => choose_style(p, place, opts),
    }
}

/// The requested style when it can be written at `place` and read back as
/// the same text (`Ok(None)` for [`ScalarStyle::Any`]), or why it cannot.
/// `check_schema`: refuse plain text that the schema resolves to another
/// type.
pub(crate) fn request_style(
    p: &Profile,
    place: Place,
    requested: ScalarStyle,
    check_schema: bool,
    opts: &Options,
) -> Result<Option<Style>, StyleRefusal> {
    match requested {
        ScalarStyle::Plain => match p.plain_refusal(place, opts, check_schema) {
            None => Ok(Some(Style::Plain)),
            Some(r) => Err(r),
        },
        ScalarStyle::SingleQuoted => {
            if p.has_escape {
                Err(StyleRefusal::NeedsEscape)
            } else if p.has_lf {
                Err(StyleRefusal::LineBreak)
            } else {
                Ok(Some(Style::Single))
            }
        }
        ScalarStyle::DoubleQuoted => Ok(Some(Style::Double)),
        ScalarStyle::Literal | ScalarStyle::Folded => {
            if !matches!(place, Place::Block { .. }) {
                return Err(StyleRefusal::BlockContext);
            }
            if p.has_escape {
                return Err(StyleRefusal::NeedsEscape);
            }
            p.block_refusal(place, opts)?;
            Ok(Some(if requested == ScalarStyle::Literal {
                Style::Literal
            } else {
                Style::Folded
            }))
        }
        _ => Ok(None),
    }
}

/// Whether a block scalar of profile `p` can use `chomping` (§8.1.1.2):
/// `Some(keep)`, where `keep` asks for `+` on text with exactly one
/// trailing line break (otherwise the indicator follows from the text),
/// or `None` when the chomping cannot represent the trailing breaks.
pub(crate) fn chomping_keep(p: &Profile, chomping: Chomping) -> Option<bool> {
    match (chomping, p.trailing_lf) {
        (Chomping::Strip, 0) | (Chomping::Clip, 1) => Some(false),
        (Chomping::Keep, 1) => Some(true),
        (Chomping::Keep, n) if n >= 2 => Some(false),
        (Chomping::Strip | Chomping::Clip | Chomping::Keep, _) => None,
        _ => Some(false),
    }
}

// ------------------------------------------------------------ rendering

fn push_single_char(out: &mut Out<'_>, c: u32) -> Result<(), Overflow> {
    if c == '\'' as u32 {
        out.push_str("''")
    } else {
        out.push_code(c)
    }
}

fn push_double_char(out: &mut Out<'_>, c: u32) -> Result<(), Overflow> {
    match c {
        0x00 => out.push_str("\\0"),
        0x07 => out.push_str("\\a"),
        0x08 => out.push_str("\\b"),
        0x09 => out.push_str("\\t"),
        0x0A => out.push_str("\\n"),
        0x0B => out.push_str("\\v"),
        0x0C => out.push_str("\\f"),
        0x0D => out.push_str("\\r"),
        0x1B => out.push_str("\\e"),
        0x22 => out.push_str("\\\""),
        0x5C => out.push_str("\\\\"),
        0x85 => out.push_str("\\N"),
        0xA0 => out.push_str("\\_"),
        0x2028 => out.push_str("\\L"),
        0x2029 => out.push_str("\\P"),
        c if needs_escape(c) => {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            let (prefix, digits) = if c <= 0xFF { ("\\x", 2) } else { ("\\u", 4) };
            let mut esc = [0u8; 6];
            esc[..2].copy_from_slice(prefix.as_bytes());
            for k in 0..digits {
                esc[2 + k] = HEX[((c >> (4 * (digits - 1 - k))) & 0xF) as usize];
            }
            out.push_str(core::str::from_utf8(&esc[..2 + digits]).unwrap_or(""))
        }
        c => out.push_code(c),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockPhase {
    Header,
    /// At the start of a line beginning at `pos`.
    LineStart,
    /// Looking for the end of the line that starts at `line_start`.
    ScanLine,
    /// Copying `pos..end` of the current line or piece, after its
    /// indentation (`indented`), then a line break.
    Copy,
    /// Choosing the next fold piece of the current line from `pos`.
    FoldScan,
    Trailing,
    Done,
}

/// A scalar being written, a bounded number of characters at a time, so
/// that writing it can be spread over several polls. Output is identical to
/// writing it in one go.
#[derive(Debug)]
pub(crate) struct RenderJob {
    chars: Vec<u32>,
    style: Style,
    /// Output bytes still allowed.
    budget: usize,
    // Inline styles.
    started: bool,
    // Both.
    pos: usize,
    // Block styles.
    phase: BlockPhase,
    body_end: usize,
    trailing: usize,
    content_col: usize,
    indicator: usize,
    fold_limit: Option<usize>,
    needs_indicator: bool,
    /// `+` although the text has only one trailing line break.
    keep_one: bool,
    line_start: usize,
    line_end: usize,
    end: usize,
    indented: bool,
    /// Spaces of the current line's indentation still to write.
    indent_left: usize,
    normal: bool,
    prev_normal: Option<bool>,
    folding: bool,
    // Fold scan state.
    scan_i: usize,
    scan_w: usize,
    scan_best: Option<usize>,
    trailing_left: usize,
    done: bool,
}

impl RenderJob {
    /// A job writing `chars` (with profile `p`) in `style`; block styles use
    /// `content_col`, `indicator` and the folding width from `opts`.
    pub(crate) fn new(
        chars: Vec<u32>,
        p: &Profile,
        style: Style,
        content_col: usize,
        indicator: usize,
        opts: &Options,
        budget: usize,
    ) -> RenderJob {
        let trailing = p.trailing_lf();
        let body_end = chars.len() - trailing;
        RenderJob {
            style,
            budget,
            started: false,
            pos: 0,
            phase: BlockPhase::Header,
            body_end,
            trailing,
            content_col,
            indicator,
            fold_limit: available_width(opts, content_col),
            needs_indicator: p.first_non_lf() == Some(SPACE),
            keep_one: false,
            line_start: 0,
            line_end: 0,
            end: 0,
            indented: false,
            indent_left: 0,
            normal: false,
            prev_normal: None,
            folding: false,
            scan_i: 0,
            scan_w: 0,
            scan_best: None,
            trailing_left: trailing.saturating_sub(1),
            done: false,
            chars,
        }
    }

    /// Writes a block scalar with one trailing line break with keep
    /// chomping (`+`) instead of clip.
    pub(crate) fn keep_chomping(mut self) -> RenderJob {
        self.keep_one = self.trailing == 1;
        self
    }

    /// Whether it is a block scalar (which ends with its own line break).
    pub(crate) fn is_block(&self) -> bool {
        matches!(self.style, Style::Literal | Style::Folded)
    }

    /// Whether keep chomping (`+`) is used.
    pub(crate) fn keep(&self) -> bool {
        matches!(self.style, Style::Literal | Style::Folded)
            && (self.trailing >= 2 || self.keep_one)
    }

    /// Does at most about `work` units (characters scanned or written),
    /// appending to `buf`. Returns whether the scalar is complete.
    pub(crate) fn step(&mut self, buf: &mut String, work: usize) -> Result<bool, Overflow> {
        let before = buf.len();
        let mut out = Out::new(buf, self.budget);
        let r = match self.style {
            Style::Literal | Style::Folded => self.step_block(&mut out, work),
            _ => self.step_inline(&mut out, work),
        };
        let written = out.len() - before;
        self.budget -= written;
        r?;
        Ok(self.done)
    }

    fn step_inline(&mut self, out: &mut Out<'_>, work: usize) -> Result<(), Overflow> {
        let quote = match self.style {
            Style::Single => Some('\''),
            Style::Double => Some('"'),
            _ => None,
        };
        if !self.started {
            if let Some(q) = quote {
                out.push(q)?;
            }
            self.started = true;
        }
        let end = self.chars.len().min(self.pos.saturating_add(work.max(1)));
        while self.pos < end {
            let c = self.chars[self.pos];
            match self.style {
                Style::Single => push_single_char(out, c)?,
                Style::Double => push_double_char(out, c)?,
                _ => out.push_code(c)?,
            }
            self.pos += 1;
        }
        if self.pos == self.chars.len() {
            if let Some(q) = quote {
                out.push(q)?;
            }
            self.done = true;
        }
        Ok(())
    }

    fn step_block(&mut self, out: &mut Out<'_>, work: usize) -> Result<(), Overflow> {
        let folded = self.style == Style::Folded;
        let work = work.max(1);
        let mut spent = 0usize;
        while spent < work && !self.done {
            match self.phase {
                BlockPhase::Header => {
                    out.push(if folded { '>' } else { '|' })?;
                    if self.needs_indicator {
                        out.push(char::from_digit(self.indicator as u32, 10).unwrap_or('9'))?;
                    }
                    match self.trailing {
                        0 => out.push('-')?,
                        1 if !self.keep_one => {}
                        _ => out.push('+')?,
                    }
                    out.push('\n')?;
                    spent += 1;
                    self.pos = 0;
                    self.phase = BlockPhase::LineStart;
                }
                BlockPhase::LineStart => {
                    self.line_start = self.pos;
                    self.phase = BlockPhase::ScanLine;
                }
                BlockPhase::ScanLine => {
                    while self.pos < self.body_end && self.chars[self.pos] != LF {
                        self.pos += 1;
                        spent += 1;
                        if spent >= work {
                            return Ok(());
                        }
                    }
                    self.line_end = self.pos;
                    let (ls, le) = (self.line_start, self.line_end);
                    if ls == le {
                        out.push('\n')?;
                        spent += 1;
                        self.next_line();
                        continue;
                    }
                    self.normal = self.chars[ls] != SPACE;
                    self.pos = ls;
                    self.indented = false;
                    if folded {
                        if self.normal && self.prev_normal == Some(true) {
                            out.push('\n')?;
                        }
                        self.prev_normal = Some(self.normal);
                    }
                    if folded && self.normal && self.fold_limit.is_some() {
                        self.folding = true;
                        self.start_fold_scan();
                    } else {
                        self.folding = false;
                        self.end = le;
                        self.phase = BlockPhase::Copy;
                    }
                }
                BlockPhase::FoldScan => {
                    let l = self.fold_limit.unwrap_or(usize::MAX);
                    let (st, le) = (self.pos, self.line_end);
                    if le - st <= l {
                        self.end = le;
                        self.phase = BlockPhase::Copy;
                        continue;
                    }
                    // The last break point whose piece fits, else the first
                    // one (the whole-line algorithm, resumable).
                    while self.scan_i + 1 < le {
                        if self.scan_w > l && self.scan_best.is_some() {
                            break;
                        }
                        let i = self.scan_i;
                        if self.chars[i] == SPACE && i > st && self.chars[i + 1] != SPACE {
                            self.scan_best = Some(i);
                            if self.scan_w > l {
                                break;
                            }
                        }
                        self.scan_w += 1;
                        self.scan_i += 1;
                        spent += 1;
                        if spent >= work {
                            return Ok(());
                        }
                    }
                    self.end = self.scan_best.unwrap_or(le);
                    self.phase = BlockPhase::Copy;
                }
                BlockPhase::Copy => {
                    if !self.indented {
                        self.indent_left = self.content_col;
                        self.indented = true;
                    }
                    // Indentation is written (and charged) a space at a
                    // time: deep nesting makes it the bulk of the output.
                    while self.indent_left > 0 {
                        let n = self.indent_left.min(work - spent);
                        out.indent(n)?;
                        self.indent_left -= n;
                        spent += n;
                        if spent >= work {
                            return Ok(());
                        }
                    }
                    while self.pos < self.end {
                        out.push_code(self.chars[self.pos])?;
                        self.pos += 1;
                        spent += 1;
                        if spent >= work {
                            return Ok(());
                        }
                    }
                    out.push('\n')?;
                    spent += 1;
                    if self.folding && self.end < self.line_end {
                        // The break replaces the space; the next piece
                        // starts after it.
                        self.pos = self.end + 1;
                        self.start_fold_scan();
                    } else {
                        self.next_line();
                    }
                }
                BlockPhase::Trailing => {
                    while self.trailing_left > 0 {
                        out.push('\n')?;
                        self.trailing_left -= 1;
                        spent += 1;
                        if spent >= work {
                            break;
                        }
                    }
                    if self.trailing_left == 0 {
                        self.phase = BlockPhase::Done;
                        self.done = true;
                    }
                }
                BlockPhase::Done => self.done = true,
            }
        }
        Ok(())
    }

    fn start_fold_scan(&mut self) {
        self.scan_i = self.pos;
        self.scan_w = 0;
        self.scan_best = None;
        self.indented = false;
        self.phase = BlockPhase::FoldScan;
    }

    /// After a line: the next one, or the trailing line breaks.
    fn next_line(&mut self) {
        if self.line_end < self.body_end {
            self.pos = self.line_end + 1;
            self.phase = BlockPhase::LineStart;
        } else if self.trailing_left > 0 {
            self.phase = BlockPhase::Trailing;
        } else {
            self.phase = BlockPhase::Done;
            self.done = true;
        }
    }
}

pub(crate) fn push_indent(out: &mut String, n: usize) {
    out.extend(core::iter::repeat_n(' ', n));
}

/// The previous whole-string implementation of style selection and block
/// writing, kept as a test oracle for the piece-wise one.
#[cfg(test)]
pub(crate) mod oracle {
    #![allow(dead_code)]
    use super::*;
    use crate::scalar::Out;

    /// Whether `s` (single line, no escapes needed) is a valid plain scalar in
    /// the given context (§7.3.3 `ns-plain-one-line`).
    pub(crate) fn plain_grammar_ok(s: &[u32], flow: bool) -> bool {
        let Some(&first) = s.first() else {
            return false;
        };
        if !s.iter().all(|&c| is_ns_char(c) || c == SPACE) {
            return false;
        }
        if s.last() == Some(&SPACE) || first == SPACE {
            return false;
        }
        // ns-plain-first(c)
        if is_indicator(first) {
            let ok = matches!(char::from_u32(first), Some('?' | ':' | '-'))
                && s.get(1)
                    .is_some_and(|&n| is_ns_char(n) && plain_safe(n, flow));
            if !ok {
                return false;
            }
        }
        for (i, &c) in s.iter().enumerate() {
            if flow && is_flow_indicator(c) {
                return false;
            }
            if c == ':' as u32 {
                // ":" must be followed by ns-plain-safe(c).
                match s.get(i + 1) {
                    Some(&n) if is_ns_char(n) && plain_safe(n, flow) => {}
                    _ => return false,
                }
            }
            if c == '#' as u32 && i > 0 && s[i - 1] == SPACE {
                return false;
            }
        }
        true
    }

    /// `c-forbidden` (§9.1.2): `---` or `...` at the start of a line, followed
    /// by white space, a line break or the end.
    pub(crate) fn is_document_marker(s: &[u32]) -> bool {
        if s.len() < 3 {
            return false;
        }
        let dashes = s[..3].iter().all(|&c| c == '-' as u32);
        let dots = s[..3].iter().all(|&c| c == '.' as u32);
        (dashes || dots)
            && s.get(3)
                .is_none_or(|&c| c == SPACE || c == 0x09 || c == LF || c == 0x0D)
    }

    /// Splits a "normal" (not more-indented) line at spaces so that each piece
    /// is at most `limit` characters wide where possible (§6.5, §8.1.3). A break replaces
    /// one space that is followed by a non-space, so the next piece never
    /// starts with a space. Returns the piece boundaries `(start, end)`.
    pub(crate) fn fold_line(line: &[u32], limit: usize) -> FoldLine<'_> {
        FoldLine {
            line,
            limit,
            start: 0,
            done: false,
        }
    }

    /// The pieces of a folded line, produced lazily (no allocation): see
    /// [`fold_line`].
    pub(crate) struct FoldLine<'a> {
        line: &'a [u32],
        limit: usize,
        start: usize,
        done: bool,
    }

    impl Iterator for FoldLine<'_> {
        type Item = (usize, usize);

        fn next(&mut self) -> Option<(usize, usize)> {
            if self.done {
                return None;
            }
            let (line, limit, start) = (self.line, self.limit, self.start);
            if line.len() - start > limit {
                let mut best = None;
                let mut w = 0;
                let mut i = start;
                // The last break point whose piece fits, else the first one.
                while i + 1 < line.len() {
                    if w > limit && best.is_some() {
                        break;
                    }
                    let c = line[i];
                    if c == SPACE && i > start && line[i + 1] != SPACE {
                        best = Some(i);
                        if w > limit {
                            break;
                        }
                    }
                    w += 1;
                    i += 1;
                }
                if let Some(b) = best {
                    self.start = b + 1;
                    return Some((start, b));
                }
            }
            self.done = true;
            Some((start, line.len()))
        }
    }

    /// The lines of `s`, lazily (no per-line allocation).
    pub(crate) fn split_lines(s: &[u32]) -> impl Iterator<Item = &[u32]> {
        s.split(|&c| c == LF)
    }

    /// Whether a line of a folded scalar could be folded to fit `limit`.
    pub(crate) fn line_wants_folding(line: &[u32], limit: usize) -> bool {
        line.first().is_some_and(|&c| c != SPACE)
            && line.len() > limit
            && fold_line(line, limit).nth(1).is_some()
    }

    /// Whether a block scalar can hold `s` at `place` (`None` if not; else
    /// whether folding would shorten a line).
    pub(crate) fn block_fit(s: &[u32], place: Place, opts: &Options) -> Option<bool> {
        let Place::Block {
            content_col,
            indicator,
            root,
        } = place
        else {
            return None;
        };
        // Only line breaks: clip chomping (§8.1.1.2) would drop the single
        // break of "\n", as there is no content line to end. An empty block
        // scalar at the root is followed by column-0 lines, which some parsers
        // (saphyr 0.2) then take as its content.
        if s.iter().all(|&c| c == LF) {
            return None;
        }
        let needs_indicator = s.iter().find(|&&c| c != LF).is_some_and(|&c| c == SPACE);
        // At the document root, the grammar (§9.1.3, parent indentation -1)
        // and common parsers (libyaml, saphyr: relative to 0) disagree about
        // what an indentation indicator means, so it is avoided there.
        let indicator_ok = !needs_indicator || ((1..=9).contains(&indicator) && !root);
        if !indicator_ok {
            return None;
        }
        let limit = available_width(opts, content_col);
        Some(limit.is_some_and(|l| split_lines(s).any(|line| line_wants_folding(line, l))))
    }

    /// Whether `s` can be written plain at `place` and read back as the same
    /// string.
    pub(crate) fn plain_ok(s: &[u32], place: Place, opts: &Options) -> bool {
        let flow = matches!(place, Place::Flow { .. });
        // Where `---` / `...` could be read as a document marker. Inside a flow
        // collection that is the document root nothing starts a line, but a
        // line break may be inserted there by other tools, so they are quoted
        // too (it is harmless).
        let at_line_start = match place {
            Place::Block { root, .. } | Place::Flow { root } => root,
            Place::BlockKey { col } => col == 0,
        };
        // Some parsers (saphyr 0.2) reject a plain scalar in a flow collection
        // that ends in ` -` or ` ?` (`[a -]`), although the grammar allows it;
        // those are quoted for portability.
        let flow_tail = flow
            && s.len() >= 2
            && s[s.len() - 2] == SPACE
            && matches!(char::from_u32(s[s.len() - 1]), Some('-' | '?'));
        // `?` or `:` at the start of a plain scalar in a flow collection is
        // allowed by the grammar (§7.3.3 `ns-plain-first`), but common YAML 1.1
        // loaders (PyYAML, ruamel.yaml in 1.1 mode) read `[?a]` as the mapping
        // `{a: null}` and reject `[:a]`; they also end a flow plain scalar at
        // any `?` (`[a?b]` fails). Such scalars are quoted for portability.
        let flow_question =
            flow && (s.first().is_some_and(|&c| c == ':' as u32) || s.contains(&('?' as u32)));
        !flow_tail
            && !flow_question
            && plain_grammar_ok(s, flow)
            && !(at_line_start && is_document_marker(s))
            && !is_ambiguous_chars(s, opts)
    }

    /// Chooses a style for the string `s` at `place`.
    pub(crate) fn choose_style(s: &[u32], place: Place, opts: &Options) -> Style {
        if s.iter().any(|&c| needs_escape(c)) {
            return Style::Double;
        }
        if !s.is_empty() && s.iter().all(|&c| is_js_white_space(c)) {
            return Style::Double;
        }
        let multiline = s.contains(&LF);
        if opts.block_scalars {
            if let Some(foldable) = block_fit(s, place, opts) {
                if foldable {
                    return Style::Folded;
                }
                if multiline {
                    return Style::Literal;
                }
            }
        }
        if multiline {
            return Style::Double;
        }
        if plain_ok(s, place, opts) {
            return Style::Plain;
        }
        match opts.quote_style {
            QuoteStyle::Single => Style::Single,
            QuoteStyle::Double => Style::Double,
        }
    }

    /// The style for `s` at `place` given a request: the request when it is
    /// lossless there, else the automatic choice.
    pub(crate) fn resolve_style(
        s: &[u32],
        place: Place,
        requested: ScalarStyle,
        opts: &Options,
    ) -> Style {
        let escapes = || s.iter().any(|&c| needs_escape(c));
        let honoured = match requested {
            ScalarStyle::Plain => plain_ok(s, place, opts).then_some(Style::Plain),
            ScalarStyle::SingleQuoted => (!escapes() && !s.contains(&LF)).then_some(Style::Single),
            ScalarStyle::DoubleQuoted => Some(Style::Double),
            ScalarStyle::Literal | ScalarStyle::Folded => {
                if !escapes() && block_fit(s, place, opts).is_some() {
                    Some(if requested == ScalarStyle::Literal {
                        Style::Literal
                    } else {
                        Style::Folded
                    })
                } else {
                    None
                }
            }
            _ => None,
        };
        honoured.unwrap_or_else(|| choose_style(s, place, opts))
    }

    pub(crate) fn is_ambiguous_chars(s: &[u32], opts: &Options) -> bool {
        if s.iter().any(|&c| c > 0x7F) {
            return false;
        }
        let bytes: Vec<u8> = s.iter().map(|&c| c as u8).collect();
        is_ambiguous(&bytes, opts.schema)
    }

    /// Writes a literal or folded block scalar: the header (without the
    /// leading space) and the content lines, each ending in a line break.
    /// Returns `true` when keep chomping (`+`) was used. Every append is within
    /// `out`'s budget (indentation repeats on every line, so a block scalar can
    /// be much longer than its text).
    pub(crate) fn write_block(
        out: &mut Out<'_>,
        s: &[u32],
        folded: bool,
        content_col: usize,
        indicator: usize,
        opts: &Options,
    ) -> Result<bool, Overflow> {
        let trailing = s.iter().rev().take_while(|&&c| c == LF).count();
        let body = &s[..s.len() - trailing];
        out.push(if folded { '>' } else { '|' })?;
        if body.iter().find(|&&c| c != LF).is_some_and(|&c| c == SPACE) {
            out.push(char::from_digit(indicator as u32, 10).unwrap_or('9'))?;
        }
        let keep = trailing >= 2;
        match trailing {
            0 => out.push('-')?,
            1 => {}
            _ => out.push('+')?,
        }
        out.push('\n')?;
        let limit = available_width(opts, content_col);
        let mut prev_normal: Option<bool> = None;
        for line in split_lines(body) {
            if line.is_empty() {
                out.push('\n')?;
                continue;
            }
            let normal = line[0] != SPACE;
            if !folded {
                out.indent(content_col)?;
                out.push_chars(line)?;
                out.push('\n')?;
                continue;
            }
            if normal && prev_normal == Some(true) {
                out.push('\n')?;
            }
            prev_normal = Some(normal);
            match limit {
                Some(l) if normal => {
                    for (a, b) in fold_line(line, l) {
                        out.indent(content_col)?;
                        out.push_chars(&line[a..b])?;
                        out.push('\n')?;
                    }
                }
                _ => {
                    out.indent(content_col)?;
                    out.push_chars(line)?;
                    out.push('\n')?;
                }
            }
        }
        for _ in 1..trailing {
            out.push('\n')?;
        }
        Ok(keep)
    }
}

#[cfg(test)]
mod tests {
    use super::oracle::{fold_line, plain_grammar_ok};
    use super::*;
    use alloc::vec;

    fn chars(s: &str) -> Vec<u32> {
        s.chars().map(|c| c as u32).collect()
    }

    #[test]
    fn plain_grammar() {
        for s in [
            "a", "a:b", "?a", ":a", "-a", "--", "a#b", "a b", "a]", "a, b", "é",
        ] {
            assert!(plain_grammar_ok(&chars(s), false), "{s:?}");
        }
        for s in [
            "", " a", "a ", "-", "- a", "? a", ": a", "a:", "a: b", "a #b", "#a", "[a", "{a", ",a",
            "&a", "*a", "!a", "|", ">", "'", "\"", "%", "@", "`",
        ] {
            assert!(!plain_grammar_ok(&chars(s), false), "{s:?}");
        }
        for s in ["a,b", "a]", "a[", "a:[", "?[", "a}"] {
            assert!(!plain_grammar_ok(&chars(s), true), "{s:?}");
        }
    }

    #[test]
    fn folding() {
        let line = chars("aaa bbb ccc");
        assert_eq!(
            fold_line(&line, 7).collect::<Vec<_>>(),
            vec![(0, 7), (8, 11)]
        );
        assert_eq!(
            fold_line(&line, 3).collect::<Vec<_>>(),
            vec![(0, 3), (4, 7), (8, 11)]
        );
        // A double space keeps the first space at the end of the line.
        let line = chars("aaa  bbb");
        assert_eq!(
            fold_line(&line, 4).collect::<Vec<_>>(),
            vec![(0, 4), (5, 8)]
        );
        // Nothing to break at.
        assert_eq!(
            fold_line(&chars("aaaaaaaa"), 4).collect::<Vec<_>>(),
            vec![(0, 8)]
        );
    }

    #[allow(clippy::unwrap_used)] // test code
    mod equivalence {
        use super::super::oracle;
        use super::super::*;
        use crate::options::Options;
        use proptest::prelude::*;

        const POOL: &[char] = &[
            'a', 'b', 'x', '0', '1', '9', 'e', '.', '_', '+', ' ', ' ', ' ', '\n', '\n', '\t', '-',
            '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
            '`', '~', 'é', '\u{85}', '\u{a0}', '\u{3000}', '\u{1}', '\u{feff}',
        ];

        fn text() -> impl Strategy<Value = Vec<u32>> {
            prop_oneof![
                prop::collection::vec(prop::sample::select(POOL), 0..40),
                prop::collection::vec(
                    prop::sample::select(
                        &["word", " ", "  ", "\n", "aaaaaaaaaaaa", "- ", "\n\n", "1"][..]
                    ),
                    0..30
                )
                .prop_map(|v| v.concat().chars().collect()),
            ]
            .prop_map(|v| v.into_iter().map(|c| c as u32).collect())
        }

        fn place() -> impl Strategy<Value = Place> {
            prop_oneof![
                (0usize..80, 1usize..12, any::<bool>()).prop_map(
                    |(content_col, indicator, root)| Place::Block {
                        content_col,
                        indicator,
                        root
                    }
                ),
                (0usize..20).prop_map(|col| Place::BlockKey { col }),
                any::<bool>().prop_map(|root| Place::Flow { root }),
            ]
        }

        fn options() -> impl Strategy<Value = Options> {
            (
                prop::option::of(0usize..60),
                any::<bool>(),
                any::<bool>(),
                any::<bool>(),
            )
                .prop_map(|(w, y11, dq, block)| {
                    Options::YAML_1_2
                        .line_width(w)
                        .schema(if y11 {
                            crate::Schema::Yaml11Safe
                        } else {
                            crate::Schema::Core
                        })
                        .quote_style(if dq {
                            QuoteStyle::Double
                        } else {
                            QuoteStyle::Single
                        })
                        .block_scalars(block)
                })
        }

        fn requested() -> impl Strategy<Value = ScalarStyle> {
            prop::sample::select(
                &[
                    ScalarStyle::Any,
                    ScalarStyle::Plain,
                    ScalarStyle::SingleQuoted,
                    ScalarStyle::DoubleQuoted,
                    ScalarStyle::Literal,
                    ScalarStyle::Folded,
                ][..],
            )
        }

        proptest! {
            #![proptest_config(ProptestConfig { cases: 20000, ..ProptestConfig::default() })]

            /// The piece-wise profile chooses the same style as the
            /// whole-string implementation, whatever the pieces.
            #[test]
            fn styles_match(s in text(), place in place(), opts in options(), req in requested(), cut in 1usize..8) {
                let mut b = ProfileBuilder::new();
                for piece in s.chunks(cut) {
                    b.feed(piece);
                }
                let p = b.finish();
                prop_assert_eq!(resolve_style(&p, place, req, &opts), oracle::resolve_style(&s, place, req, &opts));
            }

            /// A render job writes exactly what the whole-string writers
            /// write, whatever the work per step.
            #[test]
            fn rendering_matches(s in text(), col in 0usize..12, ind in 1usize..10, opts in options(), work in 1usize..9, style in 0usize..5) {
                let style = [Style::Plain, Style::Single, Style::Double, Style::Literal, Style::Folded][style];
                if matches!(style, Style::Literal | Style::Folded) && s.iter().all(|&c| c == LF) {
                    return Ok(()); // never chosen
                }
                let p = profile_of(&s);
                let mut want = String::new();
                {
                    let mut out = Out::new(&mut want, usize::MAX);
                    match style {
                        Style::Literal | Style::Folded => {
                            oracle::write_block(&mut out, &s, style == Style::Folded, col, ind, &opts).unwrap();
                        }
                        _ => write_inline(&mut out, &s, style).unwrap(),
                    }
                }
                let mut job = RenderJob::new(s.clone(), &p, style, col, ind, &opts, usize::MAX);
                let mut got = String::new();
                let mut steps = 0;
                while !job.step(&mut got, work).unwrap() {
                    steps += 1;
                    prop_assert!(steps < 100_000);
                }
                prop_assert_eq!(got, want);
            }
        }
    }
}
