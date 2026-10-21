//! RFC 3986 `URI` syntax (§3, Appendix A), for verbatim tags (YAML 1.2.2
//! §6.8.1: a verbatim tag that is not a local tag must be a valid URI).
//!
//! ```text
//! URI          = scheme ":" hier-part [ "?" query ] [ "#" fragment ]
//! hier-part    = "//" authority path-abempty / path-absolute
//!              / path-rootless / path-empty
//! authority    = [ userinfo "@" ] host [ ":" port ]
//! host         = IP-literal / IPv4address / reg-name
//! IP-literal   = "[" ( IPv6address / IPvFuture ) "]"
//! ```

fn unreserved(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~')
}

fn sub_delim(c: u8) -> bool {
    matches!(
        c,
        b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
    )
}

/// Whether every byte of `s` is `unreserved / pct-encoded / sub-delims` or
/// one of `extra`.
fn chars_ok(s: &[u8], extra: &[u8]) -> bool {
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'%' {
            let hex = |j: usize| s.get(j).is_some_and(u8::is_ascii_hexdigit);
            if !(hex(i + 1) && hex(i + 2)) {
                return false;
            }
            i += 3;
            continue;
        }
        if !(unreserved(c) || sub_delim(c) || extra.contains(&c)) {
            return false;
        }
        i += 1;
    }
    true
}

/// `pchar = unreserved / pct-encoded / sub-delims / ":" / "@"`; paths are
/// pchars and `/`.
fn path_ok(s: &[u8]) -> bool {
    chars_ok(s, b":@/")
}

/// `h16 = 1*4HEXDIG`
fn h16(s: &[u8]) -> bool {
    (1..=4).contains(&s.len()) && s.iter().all(u8::is_ascii_hexdigit)
}

/// `dec-octet "." dec-octet "." dec-octet "." dec-octet`
fn ipv4(s: &[u8]) -> bool {
    let parts: alloc::vec::Vec<&[u8]> = s.split(|&c| c == b'.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.iter().all(u8::is_ascii_digit)
                && (p.len() == 1 || p[0] != b'0')
                && p.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0')) <= 255
        })
}

/// RFC 3986 `IPv6address` (RFC 4291 §2.2 text forms).
fn ipv6(s: &[u8]) -> bool {
    // Groups of `h16`, the last two possibly an IPv4 address, with at most
    // one `::` standing for one or more zero groups.
    let groups = |part: &[u8], last: bool| -> Option<usize> {
        if part.is_empty() {
            return Some(0);
        }
        let fields: alloc::vec::Vec<&[u8]> = part.split(|&c| c == b':').collect();
        let mut n = 0;
        for (i, f) in fields.iter().enumerate() {
            if last && i == fields.len() - 1 && f.contains(&b'.') {
                if !ipv4(f) {
                    return None;
                }
                n += 2;
            } else if h16(f) {
                n += 1;
            } else {
                return None;
            }
        }
        Some(n)
    };
    let mut halves = s.windows(2).enumerate().filter(|(_, w)| w == b"::");
    match (halves.next(), halves.next()) {
        (None, _) => groups(s, true) == Some(8),
        (Some((i, _)), None) => {
            let (a, b) = (&s[..i], &s[i + 2..]);
            match (groups(a, false), groups(b, true)) {
                (Some(x), Some(y)) => x + y <= 7,
                _ => false,
            }
        }
        _ => false,
    }
}

/// `IPvFuture = "v" 1*HEXDIG "." 1*( unreserved / sub-delims / ":" )`
fn ipvfuture(s: &[u8]) -> bool {
    let Some(rest) = s.strip_prefix(b"v").or_else(|| s.strip_prefix(b"V")) else {
        return false;
    };
    let Some(dot) = rest.iter().position(|&c| c == b'.') else {
        return false;
    };
    let (hex, tail) = (&rest[..dot], &rest[dot + 1..]);
    !hex.is_empty()
        && hex.iter().all(u8::is_ascii_hexdigit)
        && !tail.is_empty()
        && tail
            .iter()
            .all(|&c| unreserved(c) || sub_delim(c) || c == b':')
}

/// `authority = [ userinfo "@" ] host [ ":" port ]`
fn authority(s: &[u8]) -> bool {
    let (userinfo, hostport) = match s.iter().position(|&c| c == b'@') {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (&s[..0], s),
    };
    if !chars_ok(userinfo, b":") {
        return false;
    }
    let (host_ok, port) = if hostport.first() == Some(&b'[') {
        let Some(end) = hostport.iter().position(|&c| c == b']') else {
            return false;
        };
        let inner = &hostport[1..end];
        (ipv6(inner) || ipvfuture(inner), &hostport[end + 1..])
    } else {
        let end = hostport
            .iter()
            .position(|&c| c == b':')
            .unwrap_or(hostport.len());
        (chars_ok(&hostport[..end], b""), &hostport[end..])
    };
    let port_ok = match port.split_first() {
        None => true,
        Some((b':', digits)) => digits.iter().all(u8::is_ascii_digit),
        Some(_) => false,
    };
    host_ok && port_ok
}

/// Whether `s` matches RFC 3986 `URI`.
pub(crate) fn is_uri(s: &[u8]) -> bool {
    let Some(colon) = s.iter().position(|&c| c == b':') else {
        return false;
    };
    let scheme = &s[..colon];
    let scheme_ok = scheme.first().is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'));
    if !scheme_ok {
        return false;
    }
    let rest = &s[colon + 1..];
    let (rest, fragment) = match rest.iter().position(|&c| c == b'#') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let (hier, query) = match rest.iter().position(|&c| c == b'?') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let tail_ok = |t: Option<&[u8]>| t.is_none_or(|t| chars_ok(t, b":@/?"));
    if !(tail_ok(query) && tail_ok(fragment)) {
        return false;
    }
    match hier.strip_prefix(b"//") {
        Some(after) => {
            let end = after.iter().position(|&c| c == b'/').unwrap_or(after.len());
            authority(&after[..end]) && path_ok(&after[end..])
        }
        // path-absolute / path-rootless / path-empty
        None => path_ok(hier),
    }
}

#[cfg(test)]
mod tests {
    use super::is_uri;

    #[test]
    fn rfc3986_examples() {
        // RFC 3986 §1.1.2 examples and other valid forms.
        for s in [
            "ftp://ftp.is.co.za/rfc/rfc1808.txt",
            "http://www.ietf.org/rfc/rfc2396.txt",
            "ldap://[2001:db8::7]/c=GB?objectClass?one",
            "mailto:John.Doe@example.com",
            "news:comp.infosystems.www.servers.unix",
            "tel:+1-816-555-1212",
            "telnet://192.0.2.16:80/",
            "urn:oasis:names:specification:docbook:dtd:xml:4.1.2",
            "tag:yaml.org,2002:str",
            "tag:example.com,2000:app/foo",
            "x:",
            "a+b.c-d:/p%20q",
            "http://u:p@h:8080/a?b#c",
            "http://[::]/",
            "http://[::ffff:192.0.2.1]/",
            "http://[1:2:3:4:5:6:7:8]/",
            "http://[v7.x:y]/",
            "http://h:/",
        ] {
            assert!(is_uri(s.as_bytes()), "{s}");
        }
        for s in [
            "",
            "!",
            "$:?",
            ":x",
            "1a:b",
            "no-scheme",
            "https://[invalid",
            "https://[invalid]/",
            "http://[1:2:3:4:5:6:7:8:9]/",
            "http://[1::2::3]/",
            "http://[::256.0.0.1]/",
            "http://h:8x/",
            "http://a@b@c/",
            "tag:x,2026:[x]",
            "a:b c",
            "a:%zz",
            "a:%4",
            "a:b^c",
        ] {
            assert!(!is_uri(s.as_bytes()), "{s}");
        }
    }
}
