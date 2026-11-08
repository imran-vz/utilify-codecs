//! Implicit tag resolution of plain scalars: would a parser read this plain
//! text as something other than a string?
//!
//! * YAML 1.2.2 §10.2.2 (JSON schema) and §10.3.2 (core schema) tag
//!   resolution tables.
//! * YAML 1.1 type repository (<https://yaml.org/type/>): `bool`, `int`,
//!   `float`, `null`, `timestamp`, `merge`, `value`.
//!
//! All the patterns are ASCII, so matching works on bytes.

use crate::options::Schema;

/// Whether the plain scalar `s` resolves to a non-string type under
/// `schema`, or is a number with a misplaced sign that some parsers read as
/// a number anyway.
///
/// For [`Schema::Yaml11Safe`] this is the union of the yaml.org YAML 1.1
/// patterns, a few looser variants that YAML 1.1 parsers commonly accept
/// (`0_`, `01:20`, `._1`) and every [`number_like`] string, so that quoting
/// errs on the safe side.
pub(crate) fn is_ambiguous(s: &[u8], schema: Schema) -> bool {
    let core = core_null(s) || core_bool(s) || core_number(s) || stray_sign_number(s);
    match schema {
        Schema::Core => core,
        Schema::Yaml11Safe => {
            core || yaml11_non_string(s)
                || yaml11_number_variants(s)
                || number_like(s)
                || double_sign(s).is_some_and(|r| yaml11_int(r) || yaml11_float(r))
        }
    }
}

fn core_number(s: &[u8]) -> bool {
    core_int(s) || core_float(s)
}

/// The rest of `s` after a leading sign, when `s` starts with two signs.
fn double_sign(s: &[u8]) -> Option<&[u8]> {
    match s {
        [b'-' | b'+', rest @ ..] if matches!(rest.first(), Some(b'-' | b'+')) => Some(rest),
        _ => None,
    }
}

/// `+-96`, `++3`, `0x-3`, `0o+7`: not numbers under any schema (one sign at
/// most, before any radix prefix), but some parsers (saphyr 0.2, for one)
/// read them as integers. Quoting them costs nothing and keeps the output
/// portable.
fn stray_sign_number(s: &[u8]) -> bool {
    if double_sign(s).is_some_and(core_number) {
        return true;
    }
    let radix = |r: &[u8], ok: fn(&u8) -> bool| match r {
        [b'-' | b'+', digits @ ..] => !digits.is_empty() && digits.iter().all(ok),
        _ => false,
    };
    if let Some(r) = s.strip_prefix(b"0x") {
        return radix(r, u8::is_ascii_hexdigit);
    }
    if let Some(r) = s.strip_prefix(b"0o") {
        return radix(r, |c| (b'0'..=b'7').contains(c));
    }
    false
}

fn yaml11_non_string(s: &[u8]) -> bool {
    yaml11_null(s)
        || yaml11_bool(s)
        || yaml11_int(s)
        || yaml11_float(s)
        || yaml11_timestamp(s)
        || s == b"<<"
        || s == b"="
}

// ------------------------------------------------------------- values

/// Anything made only of digits, `_`, `.`, signs and `e`/`E` that holds a
/// digit, `_` or `.`. Loaders built on YAML 1.1 rules resolve many such
/// strings with patterns looser than yaml.org's (ruamel.yaml 0.19 reads
/// `1_e3` as 1000.0 and `1_0.5e1` as 105.0, and fails on `._` and `+_`), so
/// the whole class is quoted rather than chasing each loader's pattern.
fn number_like(s: &[u8]) -> bool {
    s.iter()
        .all(|&c| c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'+' | b'-' | b'e' | b'E'))
        && s.iter()
            .any(|&c| c.is_ascii_digit() || matches!(c, b'_' | b'.'))
}

/// Looser YAML 1.1 integers and floats than the yaml.org patterns, as
/// several YAML 1.1 parsers accept them:
///
/// ```text
/// [-+]? ( 0b [01_]+  |  0x [0-9a-fA-F_]+  |  0o [0-7_]+
///       | 0 [0-7_]*  |  [1-9] [0-9_]*
///       | [0-9] [0-9_]* ( : [0-5]? [0-9] )+ ( \. [0-9_]* )?
///       | ( [0-9] [0-9_]* \. [0-9_]*  |  \. [0-9_]* [0-9] [0-9_]* ) ( [eE] [-+] [0-9]+ )? )
/// ```
fn yaml11_number_variants(s: &[u8]) -> bool {
    let body = match s.first() {
        Some(b'-' | b'+') => &s[1..],
        _ => s,
    };
    // A non-empty run of digits and `_`, possibly only `_`: loaders strip
    // the separators before converting, so `0o_` fails in ruamel.yaml 0.19
    // (`int('', 8)`) and `0x_` / `0b_` fail in PyYAML and ruamel.yaml.
    let radix =
        |r: &[u8], ok: fn(u8) -> bool| !r.is_empty() && r.iter().all(|&c| ok(c) || c == b'_');
    if let Some(r) = body.strip_prefix(b"0b") {
        if radix(r, |c| c == b'0' || c == b'1') {
            return true;
        }
    }
    if let Some(r) = body.strip_prefix(b"0x") {
        if radix(r, |c| c.is_ascii_hexdigit()) {
            return true;
        }
    }
    // YAML 1.2-style octal with separators (ruamel.yaml 0.19 reads `0o0_7`
    // as 7 and fails on `0o_`).
    if let Some(r) = body.strip_prefix(b"0o") {
        if radix(r, |c| (b'0'..=b'7').contains(&c)) {
            return true;
        }
    }
    if let Some(r) = body.strip_prefix(b"0") {
        if r.iter().all(|&c| (b'0'..=b'7').contains(&c) || c == b'_') {
            return true;
        }
    }
    if body.first().is_some_and(|c| (b'1'..=b'9').contains(c)) && body.iter().all(|&c| digit_(c)) {
        return true;
    }
    // Sexagesimal, optionally with a fraction.
    {
        let mut c = Cur::new(body);
        if c.eat_if(digit) {
            c.many(digit_);
            if sexagesimal_tail(&mut c) {
                if c.eat(b'.') {
                    c.many(digit_);
                }
                if c.done() {
                    return true;
                }
            }
        }
    }
    // Decimal float with a mandatory dot.
    let mut c = Cur::new(body);
    if c.eat_if(digit) {
        c.many(digit_);
        if !c.eat(b'.') {
            return false;
        }
        c.many(digit_);
    } else {
        if !c.eat(b'.') {
            return false;
        }
        let frac = c.rest();
        let n = c.many(digit_);
        if !frac[..n].iter().any(|&x| digit(x)) {
            return false;
        }
    }
    if (c.eat(b'e') || c.eat(b'E')) && (!(c.eat(b'-') || c.eat(b'+')) || c.many(digit) == 0) {
        return false;
    }
    c.done()
}

// ------------------------------------------------------------- cursor

struct Cur<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Cur<'a> {
    fn new(s: &'a [u8]) -> Self {
        Cur { s, i: 0 }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn eat_if(&mut self, f: impl Fn(u8) -> bool) -> bool {
        match self.peek() {
            Some(c) if f(c) => {
                self.i += 1;
                true
            }
            _ => false,
        }
    }
    /// Consumes as many matching bytes as possible; returns the count.
    fn many(&mut self, f: impl Fn(u8) -> bool) -> usize {
        let start = self.i;
        while self.eat_if(&f) {}
        self.i - start
    }
    fn sign(&mut self) {
        let _ = self.eat(b'-') || self.eat(b'+');
    }
    fn done(&self) -> bool {
        self.i == self.s.len()
    }
    fn rest(&self) -> &'a [u8] {
        &self.s[self.i..]
    }
}

fn digit(c: u8) -> bool {
    c.is_ascii_digit()
}
fn digit_(c: u8) -> bool {
    c.is_ascii_digit() || c == b'_'
}

fn one_of(s: &[u8], words: &[&str]) -> bool {
    words.iter().any(|w| w.as_bytes() == s)
}

// ------------------------------------------------------------- core

fn core_null(s: &[u8]) -> bool {
    one_of(s, &["", "~", "null", "Null", "NULL"])
}

fn core_bool(s: &[u8]) -> bool {
    one_of(s, &["true", "True", "TRUE", "false", "False", "FALSE"])
}

/// `[-+]? [0-9]+ | 0o [0-7]+ | 0x [0-9a-fA-F]+`
fn core_int(s: &[u8]) -> bool {
    if let Some(r) = s.strip_prefix(b"0o") {
        return !r.is_empty() && r.iter().all(|c| (b'0'..=b'7').contains(c));
    }
    if let Some(r) = s.strip_prefix(b"0x") {
        return !r.is_empty() && r.iter().all(u8::is_ascii_hexdigit);
    }
    let mut c = Cur::new(s);
    c.sign();
    c.many(digit) > 0 && c.done()
}

/// `[-+]? ( \. [0-9]+ | [0-9]+ ( \. [0-9]* )? ) ( [eE] [-+]? [0-9]+ )?`,
/// `[-+]? \. ( inf | Inf | INF )`, `\. ( nan | NaN | NAN )`
fn core_float(s: &[u8]) -> bool {
    if one_of(s, &[".nan", ".NaN", ".NAN"]) {
        return true;
    }
    let mut c = Cur::new(s);
    c.sign();
    if one_of(c.rest(), &[".inf", ".Inf", ".INF"]) {
        return true;
    }
    if c.eat(b'.') {
        if c.many(digit) == 0 {
            return false;
        }
    } else {
        if c.many(digit) == 0 {
            return false;
        }
        if c.eat(b'.') {
            c.many(digit);
        }
    }
    if c.eat(b'e') || c.eat(b'E') {
        c.sign();
        if c.many(digit) == 0 {
            return false;
        }
    }
    c.done()
}

// ------------------------------------------------------------- YAML 1.1

fn yaml11_null(s: &[u8]) -> bool {
    core_null(s)
}

/// <https://yaml.org/type/bool.html>
fn yaml11_bool(s: &[u8]) -> bool {
    one_of(
        s,
        &[
            "y", "Y", "yes", "Yes", "YES", "n", "N", "no", "No", "NO", "true", "True", "TRUE",
            "false", "False", "FALSE", "on", "On", "ON", "off", "Off", "OFF",
        ],
    )
}

/// <https://yaml.org/type/int.html>
///
/// ```text
/// [-+]?0b[0-1_]+ | [-+]?0[0-7_]+ | [-+]?(0|[1-9][0-9_]*)
/// | [-+]?0x[0-9a-fA-F_]+ | [-+]?[1-9][0-9_]*(:[0-5]?[0-9])+
/// ```
fn yaml11_int(s: &[u8]) -> bool {
    let mut c = Cur::new(s);
    c.sign();
    let body = c.rest();
    if let Some(r) = body.strip_prefix(b"0b") {
        return !r.is_empty() && r.iter().all(|&x| x == b'0' || x == b'1' || x == b'_');
    }
    if let Some(r) = body.strip_prefix(b"0x") {
        return !r.is_empty() && r.iter().all(|&x| x.is_ascii_hexdigit() || x == b'_');
    }
    if let Some(r) = body.strip_prefix(b"0") {
        return r.iter().all(|&x| (b'0'..=b'7').contains(&x) || x == b'_');
    }
    if !c.eat_if(|x| (b'1'..=b'9').contains(&x)) {
        return false;
    }
    c.many(digit_);
    if c.done() {
        return true;
    }
    sexagesimal_tail(&mut c) && c.done()
}

/// `(:[0-5]?[0-9])+`
fn sexagesimal_tail(c: &mut Cur<'_>) -> bool {
    let mut groups = 0;
    while c.peek() == Some(b':') {
        let save = c.i;
        c.i += 1;
        let a = c.peek();
        let b = c.s.get(c.i + 1).copied();
        match (a, b) {
            (Some(x), Some(y)) if (b'0'..=b'5').contains(&x) && digit(y) => c.i += 2,
            (Some(x), _) if digit(x) => c.i += 1,
            _ => {
                c.i = save;
                break;
            }
        }
        groups += 1;
    }
    groups > 0
}

/// <https://yaml.org/type/float.html>
///
/// ```text
/// [-+]?([0-9][0-9_]*)?\.[0-9.]*([eE][-+][0-9]+)?
/// | [-+]?[0-9][0-9_]*(:[0-5]?[0-9])+\.[0-9_]*
/// | [-+]?\.(inf|Inf|INF) | \.(nan|NaN|NAN)
/// ```
fn yaml11_float(s: &[u8]) -> bool {
    if one_of(s, &[".nan", ".NaN", ".NAN"]) {
        return true;
    }
    let mut c = Cur::new(s);
    c.sign();
    if one_of(c.rest(), &[".inf", ".Inf", ".INF"]) {
        return true;
    }
    let start = c.i;
    // Form 1.
    {
        let mut d = Cur { s, i: start };
        if d.eat_if(digit) {
            d.many(digit_);
        }
        if d.eat(b'.') {
            d.many(|x| digit(x) || x == b'.');
            let save = d.i;
            if d.eat(b'e') || d.eat(b'E') {
                if (d.eat(b'-') || d.eat(b'+')) && d.many(digit) > 0 {
                    // exponent taken
                } else {
                    d.i = save;
                }
            }
            if d.done() {
                return true;
            }
        }
    }
    // Form 2 (sexagesimal).
    let mut d = Cur { s, i: start };
    if !d.eat_if(digit) {
        return false;
    }
    d.many(digit_);
    if !sexagesimal_tail(&mut d) {
        return false;
    }
    if !d.eat(b'.') {
        return false;
    }
    d.many(digit_);
    d.done()
}

/// <https://yaml.org/type/timestamp.html>
///
/// ```text
/// [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]
/// | [0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?
///   ([Tt]|[ \t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9](\.[0-9]*)?
///   (([ \t]*)Z|[-+][0-9][0-9]?(:[0-9][0-9])?)?
/// ```
///
/// White space is also allowed before a numeric time zone, as in the type's
/// own example `2001-12-14 21:59:43.10 -5`. Every match is quoted, whether
/// or not the fields form a real date.
fn yaml11_timestamp(s: &[u8]) -> bool {
    let field = |c: &mut Cur<'_>, min: usize, max: usize| (min..=max).contains(&c.many(digit));
    let mut c = Cur::new(s);
    if !field(&mut c, 4, 4)
        || !c.eat(b'-')
        || !field(&mut c, 1, 2)
        || !c.eat(b'-')
        || !field(&mut c, 1, 2)
    {
        return false;
    }
    let date_only = c.done();
    if date_only {
        // The date-only form needs two-digit month and day.
        if s.len() != 10 {
            return false;
        }
    } else {
        if !(c.eat(b'T') || c.eat(b't')) && c.many(|x| x == b' ' || x == b'\t') == 0 {
            return false;
        }
        if !field(&mut c, 1, 2)
            || !c.eat(b':')
            || !field(&mut c, 2, 2)
            || !c.eat(b':')
            || !field(&mut c, 2, 2)
        {
            return false;
        }
        if c.eat(b'.') {
            c.many(digit);
        }
        if !c.done() {
            // Time zone.
            c.many(|x| x == b' ' || x == b'\t');
            if !c.eat(b'Z') {
                if !(c.eat(b'-') || c.eat(b'+')) || !field(&mut c, 1, 2) {
                    return false;
                }
                if c.eat(b':') && !field(&mut c, 2, 2) {
                    return false;
                }
            }
            if !c.done() {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn core(s: &str) -> bool {
        is_ambiguous(s.as_bytes(), Schema::Core)
    }
    fn y11(s: &str) -> bool {
        is_ambiguous(s.as_bytes(), Schema::Yaml11Safe)
    }

    #[test]
    fn core_schema_table() {
        // YAML 1.2.2 §10.3.2 examples (Example 10.9 "Core Tag Resolution").
        for s in [
            "null", "Null", "NULL", "~", "", "true", "True", "TRUE", "false", "False", "FALSE",
            "0", "-19", "+12", "0o14", "0xC", "0xc", "1.", "0.", "-0.0", "+12e03", "-2E+05", ".5",
            "+.5", "1e3", ".inf", "-.Inf", "+.INF", ".NAN", ".nan", ".NaN",
        ] {
            assert!(core(s), "{s:?}");
        }
        for s in [
            "nULL",
            "tRUE",
            "yes",
            "on",
            "0o8",
            "0x",
            "0b1",
            "1_000",
            "1:20",
            ".",
            "e3",
            "1e",
            "1e+",
            "-.nan",
            "inf",
            ".infx",
            "2001-12-14",
            "<<",
            "=",
        ] {
            assert!(!core(s), "{s:?}");
        }
    }

    #[test]
    fn yaml11_types() {
        for s in [
            "y",
            "Yes",
            "NO",
            "on",
            "Off",
            "0777",
            "0b1010_0111",
            "0x_0A_74_AE",
            "685_230",
            "+685_230",
            "190:20:30",
            "6.8523015e+5",
            "685.230_15e+03",
            "190:20:30.15",
            "-.inf",
            ".NaN",
            "2001-12-14t21:59:43.10-05:00",
            "2001-12-14 21:59:43.10 -5",
            "2001-12-15 2:59:43.10",
            "2002-12-14",
            "2001-12-14T21:59:43.10Z",
            "<<",
            "=",
            ".",
            "1.2.3",
        ] {
            assert!(y11(s), "{s:?}");
        }
        for s in ["yES", "0o", "0b", "1:60x", "2001-12-14T", "a", "1e3x"] {
            assert!(!y11(s), "{s:?}");
        }
    }

    #[test]
    fn yaml11_looser_variants() {
        // Forms outside the yaml.org patterns that YAML 1.1 parsers accept.
        for s in [
            "0_",
            "0_:0",
            "01:20",
            "._1",
            "2._",
            "0.0_",
            "1_.e+5",
            "+0b1",
            "-0x_f",
            "1e308",
            "2001-02-29",
            "2001-13-01",
            "2001-12-14 24:00:00",
            // Regressions: ruamel.yaml 0.19 read these as numbers or failed.
            "1_e3",
            "1_0.5e1",
            "1_000e1",
            "+55_E07",
            "24._E3",
            "-_1",
            "._",
            "+_",
            "_",
            "1e3",
            "1-2",
            "e1.",
            "2001-1-14", // not a yaml.org timestamp, but number-like
            "0o0_7",
            "-0o_7",
            // Underscore-only radix suffixes (regression: `0o_` forms were
            // plain and ruamel.yaml 0.19 raised ValueError).
            "0o_",
            "0o__",
            "+0o_",
            "-0o_",
            "0x_",
            "+0x__",
            "0b_",
            "-0b__",
            "0_",
            "+0_",
        ] {
            assert!(y11(s), "{s:?}");
        }
        // No digit, `_` or `.`: not number-like.
        for s in [
            "e", "E", "ee", "+e", "-E", "--", "+-e", "0o", "0x", "0b", "0O_", "0X_", "0B_", "0o_8",
        ] {
            assert!(!y11(s), "{s:?}");
        }
        // Numbers too large for a double are still numbers to a parser.
        assert!(core(&"9".repeat(400)));
        assert!(core("1e400"));
        assert!(y11(&format!("0x{}", "f".repeat(300))));
    }

    #[test]
    fn stray_signs() {
        // Not numbers under either schema, but quoted for parsers that read
        // them as integers (regressions: saphyr 0.2 read `++3` as 3 and
        // `0x-3` as -3).
        for s in [
            "++3", "+-96", "-+3", "--3", "+-1.5", "++.5", "+-.inf", "0x-3", "0x+F", "0o-7", "0o+0",
            "0x-1e3",
        ] {
            assert!(core(s), "{s:?}");
            assert!(y11(s), "{s:?}");
        }
        assert!(y11("+-1_000") && !core("+-1_000"));
        assert!(y11("+-0x1F") && !core("+-0x1F"));
        for s in [
            "++", "+-", "+-a", "+ -3", "+--3", "+++3", "+-3a", "0x-", "0x--3", "0x-g", "0o-8",
            "0X-3", "0b-1", "0x-1.5",
        ] {
            assert!(!core(s), "{s:?}");
        }
    }
}
