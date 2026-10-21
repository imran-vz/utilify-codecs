//! Format detection.

use alloc::vec;
use alloc::vec::Vec;

use crate::error::{Error, ErrorKind};
use crate::layout::{Layout, LineEnding, OffsetFormat, Radix};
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
/// offsets. A text whose first line ends in `\r\n` is read with
/// [`LineEnding::CrLf`].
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
