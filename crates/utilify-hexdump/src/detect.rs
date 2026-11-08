//! Format detection.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::error::{Error, ErrorKind};
use crate::layout::{CharColumn, Charset, Layout, LineEnding, OffsetFormat, Radix};
use crate::parse::{ParseOptions, Parsed, Reading};

/// Width of the hex area of a full `xxd -c cols -g group` line.
fn xxd_width(cols: usize, group: usize) -> usize {
    2 * cols + (cols - 1).checked_div(group).unwrap_or(0)
}

/// The number of columns, at least `min`, whose hex area with `group`
/// is `w` wide. The width grows strictly with the columns, so there is at
/// most one; for a group `g > 0` it is within 2 of `w * g / (2g + 1)`.
fn xxd_cols(w: usize, group: usize, min: usize) -> Option<usize> {
    let min = min.max(1);
    if group == 0 {
        return (w % 2 == 0 && w / 2 >= min).then_some(w / 2);
    }
    let est = (w as u128 * group as u128 / (2 * group as u128 + 1)) as usize;
    (est.saturating_sub(2)..=est.saturating_add(2)).find(|&c| c >= min && xxd_width(c, group) == w)
}

/// The `(cols, group)` of a short `xxd` line holding `n >= 1` bytes in a
/// hex area padded to width `w`, whose visible groups hold `shown` bytes
/// (0 when no separator shows). Every layout reading the line the same is
/// represented by one result:
/// - a separator shows: the group is `shown`, and the columns follow;
/// - none shows: the group is 0 or at least `n`. Group 0 and groups of at
///   least the columns give width `2 * cols`; a group `g` with
///   `n <= g < cols` gives a wider area. The first that fits is taken
///   (group 0, else the smallest `g`); the others render the line the same.
///
/// Work is linear in `w` (the line length), and there is one result.
fn xxd_shape(w: usize, n: usize, shown: usize) -> Option<(usize, usize)> {
    if shown > 0 {
        return xxd_cols(w, shown, n).map(|c| (c, shown));
    }
    if let Some(c) = xxd_cols(w, 0, n) {
        return Some((c, 0));
    }
    (n.max(1)..w / 2).find_map(|g| xxd_cols(w, g, n.max(g + 1)).map(|c| (c, g)))
}

/// Dump formats tried by [`detect`], in order of preference.
fn candidates(text: &str) -> Vec<Layout> {
    let mut v = vec![Layout::hexdump_canonical()];
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let data_lines = text
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.is_empty() && t != "*" && t.contains(char::is_whitespace)
        })
        .count();
    // xxd letter case: from the hex area (between `: ` and the two spaces
    // before the character column) of the first line that has a hex
    // letter. The character column says nothing about it, and a dump with
    // no hex letters reads the same in either case.
    let upper = text
        .lines()
        .find_map(|l| {
            let (_, rest) = l.split_once(": ")?;
            let hex = rest.split("  ").next().unwrap_or("");
            hex.chars()
                .find(|c| matches!(c, 'a'..='f' | 'A'..='F'))
                .map(|c| c.is_ascii_uppercase())
        })
        .unwrap_or(false);

    // xxd: infer columns and grouping from the first line.
    if let Some((offset, rest)) = first.split_once(": ") {
        let hex = rest.split("  ").next().unwrap_or("");
        let groups: Vec<&str> = hex.split(' ').filter(|g| !g.is_empty()).collect();
        if !groups.is_empty()
            && groups
                .iter()
                .all(|g| g.len() % 2 == 0 && g.chars().all(|c| c.is_ascii_hexdigit()))
        {
            let n: usize = groups.iter().map(|g| g.len() / 2).sum();
            let single = data_lines <= 1;
            // The group size where a separator shows. With none showing
            // (0), the line reads the same for every group size of at
            // least `n` at the same width, so one of them stands for all.
            let shown = if groups.len() > 1 {
                groups[0].len() / 2
            } else {
                0
            };
            // A full first line: `n` columns. Over several lines the first
            // line is full, so this is the layout.
            let mut pairs: Vec<(usize, usize)> = vec![(n, shown)];
            if single {
                // A lone line may be short, padded to the full width: its
                // length is prefix + width(cols, group) + 2 + n (one
                // character per byte), the prefix being the offset (eight
                // digits or more) and ": ". The hex width is measured on
                // the line as it is (whitespace kept, as strict parsing
                // needs), and with trailing whitespace left out (which
                // default parsing ignores): the trailing spaces of the
                // character column (bytes 0x20) and any after it. When the
                // column is all spaces, trimming leaves just the hex, which
                // the `(n, shown)` layout reads. Each width gives at most
                // one layout (see `xxd_shape`), so there are at most three.
                let spaces = groups
                    .iter()
                    .rev()
                    .flat_map(|g| g.as_bytes().rchunks(2))
                    .take_while(|d| d == b"20")
                    .count();
                let raw = first.trim_end_matches('\r').chars().count();
                let trimmed = first.trim_end_matches([' ', '\t', '\r']).chars().count();
                let fixed = offset.chars().count() + 2 + 2 + n;
                let mut widths = vec![raw.checked_sub(fixed)];
                if spaces < n {
                    widths.push((trimmed + spaces).checked_sub(fixed));
                }
                for w in widths.into_iter().flatten() {
                    if let Some(p) = xxd_shape(w, n, shown) {
                        if !pairs.contains(&p) {
                            pairs.push(p);
                        }
                    }
                }
            }
            // No layout is wider than the formatter's limit.
            pairs.retain(|&(c, _)| c <= Layout::MAX_BYTES_PER_LINE);
            for &(c, g) in &pairs {
                v.push(Layout::xxd_with(c, g, upper));
            }
            // xxd -d: decimal offsets. Over several lines the offsets tell
            // the radix; a lone line at a non-zero start (with
            // `any_start_offset`) reads in either.
            let dec = OffsetFormat::new(Radix::Decimal, 8).with_suffix(":");
            let dec_pairs = if single {
                &pairs[..]
            } else {
                &pairs[..pairs.len().min(1)]
            };
            for &(c, g) in dec_pairs {
                v.push(Layout::xxd_with(c, g, upper).with_offset(Some(dec.clone())));
            }
        }
    }

    v.push(Layout::od(Some(Radix::Hex)));
    v.push(Layout::od(Some(Radix::Octal)));
    v.push(Layout::od(Some(Radix::Decimal)));
    // After the tools above, so a text they read keeps their layout.
    spaced_candidates(text, &mut v);
    // A dump whose first line ends in `\r\n` is read with CRLF line ends,
    // so it parses under strict options and the layout round-trips.
    if text.split('\n').next().is_some_and(|l| l.ends_with('\r')) && text.contains('\n') {
        for l in &mut v {
            l.line_ending = LineEnding::CrLf;
        }
    }
    v
}

/// Detects which dump format `text` is in and returns its layout, trying
/// `hexdump -C`, `xxd` (columns and grouping inferred from the first line,
/// hex or decimal offsets), and BSD `od -t x1` with hex, octal or decimal
/// offsets, then offset-prefixed dumps with single-spaced bytes: Wireshark's
/// "Copy Bytes as Hex + ASCII Dump" and "…as Hex Dump", `text2pcap(1)`
/// input ([`Layout::text2pcap`]) and 010 Editor hex text
/// ([`Layout::editor_010`]), their spacing worked out from the text (see the
/// README, "Detection"). A text whose first line ends in `\r\n` is read
/// with [`LineEnding::CrLf`].
///
/// A format is accepted when the whole text parses in it with the default
/// [`ParseOptions`] to at least one byte (a lone offset line such as
/// `00000000` is not taken for an empty dump). When several formats parse
/// with different results (different bytes, or different start offsets
/// under [`any_start_offset`](ParseOptions::any_start_offset)) the text is
/// ambiguous and [`ErrorKind::AmbiguousFormat`] is returned; when none does,
/// [`ErrorKind::UnrecognizedFormat`]. See [`detect_with`] to set the options.
///
/// ```
/// use utilify_hexdump::{Layout, detect};
/// let text = Layout::xxd().format(b"two lines of xxd output").unwrap();
/// assert_eq!(detect(&text).unwrap(), Layout::xxd());
///
/// // Wireshark, Copy Bytes as Hex + ASCII Dump.
/// let ws = "0000   48 69 21                                          Hi!\n";
/// assert_eq!(utilify_hexdump::parse_auto(ws).unwrap(), b"Hi!");
/// ```
pub fn detect(text: &str) -> Result<Layout, Error> {
    detect_with(text, &ParseOptions::default())
}

/// [`detect`] with the given parse options, applied to every candidate
/// format.
///
/// Detection expands nothing, so the output limit
/// ([`max_len`](ParseOptions::max_len)) does not decide between formats: a
/// reading longer than the limit is still a reading, and the layout of an
/// unambiguous dump is returned even when parsing it would be
/// [`ErrorKind::TooLarge`].
pub fn detect_with(text: &str, opts: &ParseOptions) -> Result<Layout, Error> {
    detect_read(text, opts).map(|(l, _)| l)
}

/// Detects the format like [`detect`] and parses the text.
///
/// ```
/// let text = "00000000  48 69 0a                                          |Hi.|\n00000003\n";
/// assert_eq!(utilify_hexdump::parse_auto(text).unwrap(), b"Hi\n");
/// ```
pub fn parse_auto(text: &str) -> Result<Vec<u8>, Error> {
    parse_auto_with(text, &ParseOptions::default()).map(|p| p.data)
}

/// [`parse_auto`] with the given parse options, applied to every candidate
/// format. The format is chosen first, from every reading whatever its
/// length; the limit then applies to the chosen one.
///
/// ```
/// use utilify_hexdump::{ErrorKind, ParseOptions, parse_auto_with};
/// let text = "00000000  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00  |................|\n*\n00001000\n";
/// assert_eq!(parse_auto_with(text, &ParseOptions::new()).unwrap().data.len(), 4096);
/// let small = ParseOptions::new().max_len(1024);
/// let err = parse_auto_with(text, &small).unwrap_err();
/// assert_eq!((err.kind(), err.line()), (ErrorKind::TooLarge, Some(3)));
/// ```
pub fn parse_auto_with(text: &str, opts: &ParseOptions) -> Result<Parsed, Error> {
    detect_read(text, opts)?.1.expand()
}

/// Detects the format and validates the text in it, without expanding.
pub(crate) fn detect_read(text: &str, opts: &ParseOptions) -> Result<(Layout, Reading), Error> {
    if text.trim().is_empty() {
        return Err(Error::new(ErrorKind::UnrecognizedFormat, None));
    }
    let mut found: Option<(Layout, Reading)> = None;
    for layout in candidates(text) {
        let Ok(r) = layout.read(text, opts) else {
            continue;
        };
        if r.len() == 0 {
            continue;
        }
        match &found {
            None => found = Some((layout, r)),
            Some((_, q)) if q.start() == r.start() && q.same_bytes(&r) == Some(true) => {}
            Some(_) => return Err(Error::new(ErrorKind::AmbiguousFormat, None)),
        }
    }
    found.ok_or(Error::new(ErrorKind::UnrecognizedFormat, None))
}

/// The two families of offset-prefixed dumps with single-spaced bytes
/// whose spacing [`spaced_candidates`] works out from the text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    /// A bare hex offset of 3 to 8 digits, then spaces or tabs: Wireshark's
    /// "Copy Bytes as Hex (+ ASCII) Dump" and `text2pcap(1)` input.
    Plain,
    /// A hex address of 4 to 16 digits with an `h` suffix and an optional
    /// colon: the 010 Editor hex editor.
    Editor010,
}

/// The offset at the start of a dump line of `family`.
struct Head<'a> {
    digits: usize,
    value: u64,
    /// The case of the first hex letter in the digits, if any.
    upper: Option<bool>,
    suffix: &'static str,
    separator: &'a str,
    /// Where the bytes start.
    body: usize,
}

fn letter_case(c: u8) -> Option<bool> {
    match c {
        b'a'..=b'f' => Some(false),
        b'A'..=b'F' => Some(true),
        _ => None,
    }
}

fn head(line: &str, family: Family) -> Option<Head<'_>> {
    let s = line.as_bytes();
    let digits = s.iter().take_while(|c| c.is_ascii_hexdigit()).count();
    let range = match family {
        Family::Plain => 3..=8,
        Family::Editor010 => 4..=16,
    };
    if !range.contains(&digits) {
        return None;
    }
    let value = u64::from_str_radix(&line[..digits], 16).ok()?;
    let upper = s[..digits].iter().find_map(|&c| letter_case(c));
    let mut i = digits;
    let suffix = match family {
        Family::Plain => "",
        Family::Editor010 => {
            if s.get(i) != Some(&b'h') {
                return None;
            }
            i += 1;
            if s.get(i) == Some(&b':') {
                i += 1;
                "h:"
            } else {
                "h"
            }
        }
    };
    let ws = s[i..]
        .iter()
        .take_while(|&&c| c == b' ' || c == b'\t')
        .count();
    if ws == 0 {
        return None;
    }
    Some(Head {
        digits,
        value,
        upper,
        suffix,
        separator: &line[i..i + ws],
        body: i + ws,
    })
}

/// The byte written as two hex digits at `s[i..]`, followed by the end of
/// the line or a space or tab.
fn pair_at(s: &[u8], i: usize) -> Option<u8> {
    let hi = char::from(*s.get(i)?).to_digit(16)?;
    let lo = char::from(*s.get(i + 1)?).to_digit(16)?;
    match s.get(i + 2) {
        None | Some(b' ' | b'\t') => Some((hi * 16 + lo) as u8),
        Some(_) => None,
    }
}

/// The bytes of a line from `start`: pairs separated by one space, with
/// an extra space after the eighth (Wireshark's packet bytes pane) when
/// the line shows one, at most `max` of them.
struct ByteScan {
    bytes: Vec<u8>,
    gap: bool,
    upper: Option<bool>,
    end: usize,
}

fn scan_bytes(s: &[u8], start: usize, max: Option<usize>) -> ByteScan {
    let mut out = ByteScan {
        bytes: Vec::new(),
        gap: false,
        upper: None,
        end: start,
    };
    let mut i = start;
    while let Some(b) = pair_at(s, i) {
        out.bytes.push(b);
        if out.upper.is_none() {
            out.upper = letter_case(s[i]).or_else(|| letter_case(s[i + 1]));
        }
        i += 2;
        out.end = i;
        let n = out.bytes.len();
        if max == Some(n) {
            break;
        }
        if s.get(i) == Some(&b' ') && pair_at(s, i + 1).is_some() {
            i += 1;
        } else if n == 8
            && max.is_none_or(|m| m > 8)
            && s.get(i..i + 2) == Some(b"  ")
            && pair_at(s, i + 2).is_some()
        {
            out.gap = true;
            i += 2;
        } else {
            break;
        }
    }
    out
}

/// Layouts for the offset-prefixed dumps of Wireshark, `text2pcap(1)` and
/// 010 Editor, worked out from the text: the offset width and case and the
/// spacing after it from the first line; the bytes per line from the
/// second line's offset (or the first line's bytes when there is one
/// line); an extra space after the eighth byte where the first line shows
/// it; and the separator of a character column from where the first
/// line's characters (the bytes as printable ASCII, `.` for others)
/// begin. For each family up to three layouts are tried: no text after the
/// bytes, a character column, and (for [`Family::Plain`] with offsets of
/// at most 6 digits) ignored text after the bytes, as `text2pcap` reads
/// it. The last is left out when the text after the bytes of the last
/// data line (the one line whose length no later offset fixes) starts
/// with two hex digits, which could be more bytes; 7- and 8-digit offsets
/// are left to `od` and `hexdump -C`, whose texts it would also read.
fn spaced_candidates(text: &str, v: &mut Vec<Layout>) {
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    let Some(&first) = lines.first() else {
        return;
    };
    for family in [Family::Plain, Family::Editor010] {
        let Some(h) = head(first, family) else {
            continue;
        };
        // Bytes per line from the next offset, if there is a next line.
        let next = match lines.get(1) {
            None => None,
            Some(l) => {
                let digits = l.bytes().take_while(u8::is_ascii_hexdigit).count();
                let Some(value) = u64::from_str_radix(&l[..digits], 16).ok() else {
                    continue;
                };
                match value.checked_sub(h.value) {
                    Some(n) if n >= 1 && n <= Layout::MAX_BYTES_PER_LINE as u64 => {
                        Some((n as usize, letter_case_of(&l.as_bytes()[..digits])))
                    }
                    _ => continue,
                }
            }
        };
        let max = next.map(|(n, _)| n);
        let scan = scan_bytes(first.as_bytes(), h.body, max);
        let n = scan.bytes.len();
        if n == 0 || max.is_some_and(|m| m != n) {
            continue;
        }
        let editor = family == Family::Editor010;
        // Letter case: from the first offset, and the first bytes, with a
        // hex letter.
        let (mut offset_upper, mut upper) = (h.upper, scan.upper);
        for l in &lines[1..] {
            if offset_upper.is_some() && upper.is_some() {
                break;
            }
            let digits = l.bytes().take_while(u8::is_ascii_hexdigit).count();
            offset_upper = offset_upper.or_else(|| letter_case_of(&l.as_bytes()[..digits]));
            if let Some(hl) = head(l, family) {
                upper = upper.or(scan_bytes(l.as_bytes(), hl.body, Some(n)).upper);
            }
        }
        let upper = upper.or(offset_upper).unwrap_or(editor);
        let offset_upper = offset_upper.unwrap_or(upper);
        let base = if editor {
            Layout::editor_010()
        } else {
            // A final length line, if the text ends with one.
            let last = lines[lines.len() - 1].trim_end_matches([' ', '\t']);
            let is_final = lines.len() > 1 && last.bytes().all(|c| c.is_ascii_hexdigit());
            let final_upper = letter_case_of(last.as_bytes()).unwrap_or(offset_upper);
            Layout::text2pcap().with_final_offset(is_final.then_some(final_upper))
        };
        let (every, gap) = if scan.gap { (8, " ") } else { (0, "") };
        let base = base
            .with_offset(Some(
                OffsetFormat::hex(h.digits)
                    .with_uppercase(offset_upper)
                    .with_suffix(h.suffix),
            ))
            .with_offset_separator(String::from(h.separator))
            .with_bytes_per_line(n)
            .with_uppercase(upper)
            .with_gap(every, gap)
            .with_chars(None)
            .with_trailing_text(false)
            .with_padding(false);

        // A character column: what is between the bytes and their
        // characters (spaces and tabs, and at most one `;`).
        let rest = &first[scan.end..];
        if !rest.trim_start_matches([' ', '\t']).is_empty() {
            for col in char_columns(rest, &scan.bytes, !text.is_ascii()) {
                v.push(base.clone().with_padding(true).with_chars(Some(col)));
            }
        }

        // No character column. For text2pcap, any text after the bytes is
        // ignored, which reads every text the layout without it reads, the
        // same.
        if !editor && h.digits <= 6 && !last_line_continues(&lines, family) {
            v.push(base.with_trailing_text(true));
        } else {
            v.push(base);
        }
    }
}

/// The character columns that `rest`, the text after the first line's
/// `bytes`, ends with: the bytes shown in a charset (ASCII; with
/// `non_ascii`, also Latin-1 and Windows-1252), with or without one extra
/// space after the eighth character, preceded by a separator of spaces and
/// tabs with at most one `;`. Trailing spaces and tabs may have been
/// removed or added (default parsing ignores them): the column is matched
/// as it is, then with the trailing spaces of its characters (bytes 0x20)
/// removed, then with the line's trailing whitespace removed too. Each
/// distinct column is returned once, in that order (ASCII first).
fn char_columns(rest: &str, bytes: &[u8], non_ascii: bool) -> Vec<CharColumn> {
    let mut out: Vec<CharColumn> = Vec::new();
    let charsets: &[Charset] = if non_ascii {
        &[Charset::Ascii, Charset::Latin1, Charset::Windows1252]
    } else {
        &[Charset::Ascii]
    };
    let gaps: &[usize] = if bytes.len() > 8 { &[0, 8] } else { &[0] };
    let stripped = rest.trim_end_matches([' ', '\t']);
    for &charset in charsets {
        for &every in gaps {
            let col = CharColumn::new("", "", "")
                .with_charset(charset)
                .with_gap(every, if every > 0 { " " } else { "" });
            let mut shown = String::new();
            for (i, &b) in bytes.iter().enumerate() {
                if i > 0 && every > 0 && i % every == 0 {
                    shown.push(' ');
                }
                shown.push(charset.show(b).unwrap_or('.'));
            }
            let trimmed = shown.trim_end_matches(' ');
            let seps = [
                rest.strip_suffix(shown.as_str()),
                rest.strip_suffix(trimmed),
                stripped.strip_suffix(trimmed),
            ];
            for sep in seps.into_iter().flatten() {
                let ok = !sep.is_empty()
                    && sep.chars().all(|c| matches!(c, ' ' | '\t' | ';'))
                    && sep.matches(';').count() <= 1;
                if !ok {
                    continue;
                }
                let mut c = col.clone();
                c.separator = String::from(sep).into();
                if !out.contains(&c) {
                    out.push(c);
                }
                break;
            }
        }
    }
    out
}

fn letter_case_of(digits: &[u8]) -> Option<bool> {
    digits.iter().find_map(|&c| letter_case(c))
}

/// Whether the text after the bytes of the last data line starts with
/// two hex digits (and so might be more bytes).
fn last_line_continues(lines: &[&str], family: Family) -> bool {
    let Some((line, h)) = lines.iter().rev().find_map(|l| {
        let h = head(l, family)?;
        (h.body < l.len()).then_some((l, h))
    }) else {
        return false;
    };
    let s = line.as_bytes();
    let scan = scan_bytes(s, h.body, None);
    let rest = &line[scan.end..];
    pair_at(rest.trim_start_matches([' ', '\t']).as_bytes(), 0).is_some()
}
